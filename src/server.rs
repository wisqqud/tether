// HTTP server: axum, bearer-token auth, /health, /tool/<name>, /batch.
// Batching is the latency killer for tunnel use: one round-trip can carry
// a whole sequence of actions (move+click+screenshot).

use crate::tools::ToolRegistry;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub struct AppState {
    pub registry: ToolRegistry,
    pub token: String,
    pub allow: Option<Vec<String>>,
    pub started_at: std::time::Instant,
}

type SharedState = Arc<AppState>;

pub async fn serve(port: u16, tunnel: bool, allow: Option<Vec<String>>) -> anyhow::Result<()> {
    let token = crate::tunnel::load_or_create_token()?;
    let registry = ToolRegistry::new();
    let state = Arc::new(AppState { registry, token, allow, started_at: std::time::Instant::now() });

    let app = Router::new()
        .route("/health", get(health))
        .route("/tool/{name}", post(call_tool))
        .route("/batch", post(call_batch))
        .with_state(state.clone());

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    println!("[tether] bridge listening on http://{}", addr);
    println!("[tether] token: {}", state.token);
    if tunnel {
        let url = crate::tunnel::start_quick_tunnel(port)?;
        println!("[tether] public URL: {}", url);
        println!("[tether] paste `tether prompt --url {} --token <token>` output into any AI chat", url);
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

fn authed(headers: &HeaderMap, state: &AppState) -> Result<(), Response> {
    let ok = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.strip_prefix("Bearer ").map(|t| constant_time_eq(t, &state.token)).unwrap_or(false))
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "missing or invalid bearer token").into_response())
    }
}

// Comparison resistant to timing attacks.
fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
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
    let args: Value = if body.trim().is_empty() { Value::Null } else { match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => return error_response(&format!("invalid JSON body: {}", e)),
    } };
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
        Err(e) => return error_response(&format!("invalid JSON body: {}", e)),
    };
    let mut results = Vec::with_capacity(calls.len());
    for call in calls {
        let name = call.get("tool").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let args = call.get("args").cloned().unwrap_or(Value::Null);
        let r = dispatch(&state, &name, args).await;
        let (parts, body) = r.into_parts();
        let body_bytes = axum::body::to_bytes(body, 10 * 1024 * 1024)
            .await
            .unwrap_or_default();
        let body_json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
        results.push(json!({ "tool": name, "status": parts.status.as_u16(), "result": body_json }));
    }
    Json(json!({ "results": results })).into_response()
}

async fn dispatch(state: &AppState, name: &str, args: Value) -> Response {
    if let Some(allow) = &state.allow {
        if !allow.iter().any(|n| n == name) {
            return error_response(&format!("tool '{}' is not in the allowlist", name));
        }
    }
    let tool = match state.registry.get(name) {
        Some(t) => t,
        None => return error_response(&format!("unknown tool '{}'", name)),
    };
    // Blocking OS calls (mouse, keyboard, screen) run on the blocking pool so
    // the async runtime never stalls.
    let result = {
        let run = tool.run;
        tokio::task::spawn_blocking(move || run(&args)).await
    };
    match result {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(msg)) => error_response(&msg),
        Err(e) => error_response(&format!("tool task failed: {}", e)),
    }
}

fn error_response(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
}
