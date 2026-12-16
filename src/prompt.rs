// Prompt generator: prints a complete briefing for an AI chat with zero
// context — connection data, protocol, tool catalog, behavior rules.

use anyhow::Result;
use serde_json::Value;

use crate::tools::ToolRegistry;

/// Render the TOOLS section straight from the tool registry: one line per
/// tool, with an argument summary built from its JSON schema. Generating it
/// here instead of hand-maintaining prose makes briefing drift impossible —
/// every tool the binary can serve is listed, exactly as the live catalog
/// serves it.
fn tools_section(registry: &ToolRegistry) -> String {
    let mut out = String::from(
        "TOOLS (\"name?\" marks an optional argument; the live catalog is authoritative)\n",
    );
    let catalog = registry.catalog(None);
    let tools = catalog
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for tool in &tools {
        let name = tool.get("name").and_then(Value::as_str).unwrap_or("?");
        let desc = tool
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let args = tool.get("args");
        let required: Vec<String> = args
            .and_then(|a| a.get("required"))
            .and_then(Value::as_array)
            .map(|r| {
                r.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        let mut parts = Vec::new();
        if let Some(props) = args
            .and_then(|a| a.get("properties"))
            .and_then(Value::as_object)
        {
            for (pname, p) in props {
                let ty = p.get("type").and_then(Value::as_str).unwrap_or("any");
                let optional = if required.iter().any(|r| r == pname) {
                    ""
                } else {
                    "?"
                };
                parts.push(format!("\"{pname}{optional}\": {ty}"));
            }
        }
        let args_str = if parts.is_empty() {
            "{}".to_string()
        } else {
            format!("{{ {} }}", parts.join(", "))
        };
        out.push_str(&format!("- {name} {args_str} — {desc}\n"));
    }
    out
}

pub fn print_prompt(url: Option<String>, token: Option<String>, no_copy: bool) -> Result<()> {
    let url = url
        .or_else(|| std::env::var("TETHER_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:8765".into());
    let token = token
        .or_else(|| std::env::var("TETHER_TOKEN").ok())
        .or_else(|| crate::tunnel::load_or_create_token().ok())
        .unwrap_or_else(|| "<token>".into());
    let url = url.trim_end_matches('/').to_string();

    // Fetch the live catalog when the bridge is reachable; fall back to a
    // static hint otherwise.
    let catalog_note = match crate::client::list(&Some(url.clone()), &Some(token.clone())) {
        Ok(v) => {
            let n = v.get("count").and_then(Value::as_i64).unwrap_or(0);
            format!("The bridge is UP and lists {} tools (GET {}/health returns the full catalog with JSON schemas).", n, url)
        }
        Err(_) => "The bridge may be offline right now; GET {url}/health to check once it is up."
            .replace("{url}", &url),
    };

    let prompt = format!(
        r#"You can control my computer through the Tether bridge over plain HTTP. Use curl (or any HTTP client) for every call.

CONNECTION
- Base URL: {url}
- Every request needs the header: Authorization: Bearer {token}
- Without the token you get 401. The tunnel lives while the terminal on my PC is open; the URL changes on restart (fresh URL+token are printed by `tether serve`).

PROTOCOL
- GET {url}/health — connectivity check; the JSON body lists every tool with its argument schema.
- POST {url}/tool/<name> — call a tool; the request body is a JSON object of arguments.
- POST {url}/batch — run several calls in one round-trip: body is a JSON array of {{"tool": "...", "args": {{...}}}}; the response is {{"results": [...]}} in order. Use this for sequences (move+click+screenshot) to cut tunnel latency.
- Errors come back as {{"error": "..."}} with HTTP 400/401; read them and adapt instead of repeating the same call.

{catalog_note}

{}

RULES
- Verify every action's result before the next step; mouse coordinates are real screen pixels.
- Ask before deleting or overwriting anything important.
- Prefer /batch for multi-step sequences; prefer run_shell for anything a command can do.
- If a call fails, read the error and change the approach; do not repeat it blindly.
"#,
        tools_section(&ToolRegistry::new())
    );

    println!("{}", prompt);
    if !no_copy {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!("Set-Clipboard -Value {}", esc(&prompt)),
                ])
                .output();
            println!("[tether] prompt copied to clipboard");
        }
        #[cfg(not(windows))]
        {
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "printf %s '{}' | xclip -selection clipboard 2>/dev/null || true",
                    prompt.replace('\'', "'\\''")
                ))
                .output();
        }
    }
    Ok(())
}

#[cfg(windows)]
fn esc(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
