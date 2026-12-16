// HTTP server: axum, bearer-token auth, /health, /tool/<name>, /batch.
// Batching is the latency killer for tunnel use: one round-trip can carry
// a whole sequence of actions (move+click+screenshot).

use crate::tools::ToolRegistry;
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// Max incoming request body size (screenshots and file uploads go up as JSON).
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;
/// Max size of an in-memory tool response read back from the response body.
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
/// Per-tool-call timeout, overridable via TETHER_TOOL_TIMEOUT_SECS.
const DEFAULT_TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

pub struct AppState {
    pub registry: ToolRegistry,
    pub token: String,
    pub allow: Option<Vec<String>>,
}

type SharedState = Arc<AppState>;

pub async fn serve(port: u16, tunnel: bool, allow: Option<Vec<String>>) -> anyhow::Result<()> {
    let token = crate::tunnel::load_or_create_token()?;
    let registry = ToolRegistry::new();
    let state = Arc::new(AppState {
        registry,
        token,
        allow,
    });

    let app = Router::new()
        .route("/health", get(health))
        .route("/tool/{name}", post(call_tool))
        .route("/batch", post(call_batch))
        .with_state(state.clone())
        // axum's default is 2 MiB, far below screenshot/file payloads.
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES));

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    println!("[tether] bridge listening on http://{}", addr);
    println!("[tether] token: {}", state.token);
    if tunnel {
        let url = crate::tunnel::start_quick_tunnel(port)?;
        println!("[tether] public URL: {}", url);
        println!(
            "[tether] paste `tether prompt --url {} --token <token>` output into any AI chat",
            url
        );
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let result = axum::serve(listener, app).await;
    // Kill the cloudflared child on any serve exit (error or clean shutdown);
    // the signal hook in tunnel.rs covers Ctrl+C/SIGTERM, this covers the rest.
    crate::tunnel::shutdown_tunnel();
    result?;
    Ok(())
}

fn authed(headers: &HeaderMap, state: &AppState) -> Result<(), Response> {
    let ok = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.strip_prefix("Bearer ")
                .map(|t| constant_time_eq(t, &state.token))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "missing or invalid bearer token").into_response())
    }
}

// Comparison resistant to timing attacks, including the length oracle:
// when the lengths differ, the byte-wise loop runs over the real token's
// bytes against filler that never matches, instead of short-circuiting,
// so timing leaks nothing about the real token's length.
fn constant_time_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    // Length difference is folded into the accumulator: no early return.
    let mut diff = ((a_bytes.len() ^ b_bytes.len()) != 0) as u8;
    // Dummy substitution for wrong-length tokens: every iteration still does
    // one XOR against a reference byte, whichever branch supplies it.
    let dummy = [0u8; 128];
    for (i, y) in b_bytes.iter().enumerate() {
        let x = match a_bytes.get(i) {
            Some(x) => *x,
            None => dummy[i % dummy.len()],
        };
        diff |= x ^ y;
    }
    diff == 0
}

async fn health(State(state): State<SharedState>, headers: HeaderMap) -> Response {
    if let Err(e) = authed(&headers, &state) {
        return e;
    }
    Json(state.registry.catalog(state.allow.as_ref())).into_response()
}

async fn call_tool(
    State(state): State<SharedState>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Err(e) = authed(&headers, &state) {
        return e;
    }
    let args: Value = if body.trim().is_empty() {
        Value::Null
    } else {
        match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    &format!("invalid JSON body: {}", e),
                )
            }
        }
    };
    dispatch(&state, &name, args).await
}

async fn call_batch(
    State(state): State<SharedState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Err(e) = authed(&headers, &state) {
        return e;
    }
    let parsed: Result<Value, _> = serde_json::from_str(&body);
    let calls: Vec<Value> = match parsed {
        Ok(Value::Array(a)) => a,
        Ok(v) => vec![v],
        Err(e) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                &format!("invalid JSON body: {}", e),
            )
        }
    };
    let mut results = Vec::with_capacity(calls.len());
    for call in calls {
        let name = call
            .get("tool")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let args = call.get("args").cloned().unwrap_or(Value::Null);
        let r = dispatch(&state, &name, args).await;
        let (parts, body) = r.into_parts();
        // No silent unwrap: an oversized or unreadable body becomes an explicit
        // error entry instead of a null result that looks like tool output.
        let body_json: Value = match axum::body::to_bytes(body, MAX_RESPONSE_BYTES).await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Err(_) => json!({ "error": "response too large" }),
        };
        results.push(json!({ "tool": name, "status": parts.status.as_u16(), "result": body_json }));
    }
    Json(json!({ "results": results })).into_response()
}

async fn dispatch(state: &AppState, name: &str, args: Value) -> Response {
    if let Some(allow) = &state.allow {
        if !allow.iter().any(|n| n == name) {
            return error_response(
                StatusCode::FORBIDDEN,
                &format!("tool '{}' is not in the allowlist", name),
            );
        }
    }
    let tool = match state.registry.get(name) {
        Some(t) => t,
        None => return error_response(StatusCode::NOT_FOUND, &format!("unknown tool '{}'", name)),
    };
    let timeout = tool_timeout();
    // Blocking OS calls (mouse, keyboard, screen) run on the blocking pool so
    // the async runtime never stalls; the timeout bounds a hung OS call.
    let result = {
        let run = tool.run;
        let run_args = args.clone();
        tokio::time::timeout(timeout, tokio::task::spawn_blocking(move || run(&run_args))).await
    };
    match result {
        Ok(Ok(Ok(v))) => Json(v).into_response(),
        Ok(Ok(Err(msg))) => error_response(StatusCode::BAD_REQUEST, &msg),
        Ok(Err(e)) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("tool task failed: {}", e),
        ),
        Err(_) => error_response(
            StatusCode::GATEWAY_TIMEOUT,
            &format!("tool '{}' timed out after {}s", name, timeout.as_secs()),
        ),
    }
}

fn tool_timeout() -> std::time::Duration {
    std::env::var("TETHER_TOOL_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(std::time::Duration::from_secs)
        .unwrap_or(DEFAULT_TOOL_TIMEOUT)
}

fn error_response(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}
