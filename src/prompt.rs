// Prompt generator: prints a complete briefing for an AI chat with zero
// context — connection data, protocol, tool catalog, behavior rules.

use anyhow::Result;
use serde_json::Value;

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

TOOLS (typical arguments; the live catalog is authoritative)
- run_shell {{"command": "...", "timeout_sec": 60}} — run a shell command (PowerShell on Windows, bash elsewhere); returns exit_code/stdout/stderr.
- read_file {{"path": "...", "start_line": 1, "max_chars": 40000}} — read text in chunks; write_file {{"path": "...", "content": "...", "append": false}}; edit_file {{"path": "...", "old_string": "...", "new_string": "..."}} (old_string must be unique).
- glob_files {{"pattern": "**/*.rs", "root": "."}}; grep_files {{"pattern": "...", "root": ".", "regex": true}}; list_dir {{"path": "."}}.
- screenshot {{}} — full screen as base64 JPEG; screenshot_window {{"title": "..."}}; screen_info {{}} — resolution and monitor layout.
- mouse_move {{"x": 960, "y": 540, "smooth": false}}; mouse_click {{"x": 960, "y": 540, "button": "left", "clicks": 1}}; mouse_drag {{"from_x": 0, "from_y": 0, "to_x": 100, "to_y": 100}}; mouse_scroll {{"clicks": -3, "x": 960, "y": 540}} (negative scrolls down).
- type_text {{"text": "...", "wpm": 0}}; press_key {{"key": "enter", "presses": 1}}; hotkey {{"keys": ["ctrl", "s"]}}; paste_text {{"text": "..."}}; clipboard {{"action": "read"}} or {{"action": "write", "text": "..."}}.
- list_windows {{"filter": ""}}; focus_window {{"title": "..."}}; window_action {{"title": "...", "action": "minimize|maximize|restore|close"}}; launch_app {{"name": "notepad", "args": ["C:\\path\\file.txt"]}}; list_installed_apps {{"query": ""}}.
- wait {{"seconds": 2}}; notify {{"title": "...", "body": "..."}}.

RULES
- Verify every action's result before the next step; mouse coordinates are real screen pixels.
- Ask before deleting or overwriting anything important.
- Prefer /batch for multi-step sequences; prefer run_shell for anything a command can do.
- If a call fails, read the error and change the approach; do not repeat it blindly.
"#
    );

    println!("{}", prompt);
    if !no_copy {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &format!("Set-Clipboard -Value {}", esc(&prompt))])
                .output();
            println!("[tether] prompt copied to clipboard");
        }
        #[cfg(not(windows))]
        {
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s '{}' | xclip -selection clipboard 2>/dev/null || true", prompt.replace('\'', "'\\''")))
                .output();
        }
    }
    Ok(())
}

#[cfg(windows)]
fn esc(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
