// Shell & process tools: run commands, spawn detached processes, list/kill
// processes, launch applications and enumerate installed apps.
// Windows paths go through PowerShell/tasklist/taskkill/reg;
// Unix paths through bash/ps/kill/sh.

use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

use super::{Tool, ToolRegistry};

/// Per-stream output cap; anything beyond sets `truncated: true`.
const OUTPUT_CAP: usize = 200 * 1024;

pub fn register(r: &mut ToolRegistry) {
    r.insert(Tool {
        name: "run_shell",
        description: "Run a shell command and wait for it (PowerShell on Windows, bash elsewhere). Returns exit_code, stdout, stderr, duration_ms; output capped at 200KB per stream. On timeout the child is killed and partial output is returned with timed_out: true.",
        schema: json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "The shell command to run"},
                "timeout_sec": {"type": "integer", "description": "Timeout in seconds (default 60)"},
                "cwd": {"type": "string", "description": "Working directory for the command"}
            },
            "required": ["command"]
        }),
        run: run_shell,
    });

    r.insert(Tool {
        name: "run_background",
        description: "Launch a command detached from the session and return immediately with its pid. Output is discarded. On Windows the process is created with DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP.",
        schema: json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "The command to launch"},
                "cwd": {"type": "string", "description": "Working directory for the command"}
            },
            "required": ["command"]
        }),
        run: run_background,
    });

    r.insert(Tool {
        name: "list_processes",
        description: "List running processes (pid, name, and cpu/mem where the platform provides it). Optional substring filter matched against name or pid.",
        schema: json!({
            "type": "object",
            "properties": {
                "filter": {"type": "string", "description": "Case-insensitive substring filter on name or pid (default: all processes)"}
            }
        }),
        run: list_processes,
    });

    r.insert(Tool {
        name: "kill_process",
        description: "Forcefully terminate a process by pid.",
        schema: json!({
            "type": "object",
            "properties": {
                "pid": {"type": "integer", "description": "Process id to kill"}
            },
            "required": ["pid"]
        }),
        run: kill_process,
    });

    r.insert(Tool {
        name: "launch_app",
        description: "Launch an application by name (uses the OS app launcher: `start` on Windows, `sh -c` on Unix) and return immediately.",
        schema: json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "Application name or path"},
                "args": {"type": "string", "description": "Optional arguments passed to the app"},
                "cwd": {"type": "string", "description": "Working directory for the app"}
            },
            "required": ["name"]
        }),
        run: launch_app,
    });

    r.insert(Tool {
        name: "list_installed_apps",
        description: "List installed applications by name. On Windows reads the HKLM Uninstall registry keys; on Unix only a `which` lookup of the query is available.",
        schema: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Case-insensitive substring filter (default: list all on Windows)"}
            }
        }),
        run: list_installed_apps,
    });
}

// ---------- arg helpers ----------

fn str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

fn u64_arg(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

// ---------- shared plumbing ----------

/// Build the platform shell invocation for a raw command line.
fn shell_command(command: &str, cwd: Option<&str>) -> Result<Command, String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-Command", command]);
        c
    } else {
        let mut c = Command::new("bash");
        c.arg("-c").arg(command);
        c
    };
    if let Some(dir) = cwd {
        validate_cwd(dir)?;
        cmd.current_dir(dir);
    }
    Ok(cmd)
}

/// `current_dir` silently ignores a bad path until spawn, which reports a
/// generic io::Error — fail early with a clear message instead.
fn validate_cwd(dir: &str) -> Result<(), String> {
    let path = Path::new(dir);
    if path.is_dir() {
        Ok(())
    } else {
        Err(format!("invalid cwd '{dir}': not a directory"))
    }
}

/// Put the child in its own process group so a timeout kill can take the
/// whole tree with it (see `kill_process_tree`).
fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
}

/// Kill a timed-out child together with its descendants. On Unix the child
/// was spawned as a process-group leader, so `kill -9 -<pgid>` reaches every
/// member of the group; on Windows `taskkill /T /F` walks the process tree.
fn kill_process_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-9", &format!("-{pid}")])
            .output();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Read a pipe to completion, capping retained output at OUTPUT_CAP bytes.
/// Returns a channel rather than a JoinHandle: on timeout the caller must not
/// block on the reader — orphaned grandchildren can hold the pipes open
/// indefinitely, so the thread is abandoned daemon-style instead.
fn drain_pipe<R: Read + Send + 'static>(pipe: Option<R>) -> Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut truncated = false;
        if let Some(mut pipe) = pipe {
            // One byte past the cap so "exactly full" stays distinguishable
            // from "truncated"; the drop that follows unblocks the child.
            let mut take = (&mut pipe).take(OUTPUT_CAP as u64 + 1);
            if take.read_to_end(&mut buf).is_err() {
                // Keep whatever made it into the buffer.
            }
            if buf.len() > OUTPUT_CAP {
                buf.truncate(OUTPUT_CAP);
                truncated = true;
            }
        }
        let _ = tx.send((buf, truncated));
    });
    rx
}

/// Collect a drained pipe, waiting up to `grace` for the reader thread.
/// After the process tree is killed the pipes should close quickly; if a
/// grandchild still holds one open, the partial output is taken and the
/// thread left to finish on its own (it only writes to a channel).
fn collect_drained(rx: Receiver<(Vec<u8>, bool)>, grace: Duration) -> (Vec<u8>, bool) {
    rx.recv_timeout(grace).unwrap_or_default()
}

fn bytes_to_value(buf: Vec<u8>, truncated: bool) -> Value {
    let text = decode_console_output(&buf);
    // Plain string normally; an object with `truncated: true` when the cap
    // hit (IndexMut on a String value would panic, so build the object here).
    if truncated {
        json!({ "text": text, "truncated": true })
    } else {
        json!(text)
    }
}

/// Decode child-process output. Unix tools emit UTF-8; Windows console tools
/// (tasklist, reg, powershell) emit the OEM code page of the console, so
/// decoding them as UTF-8 mangles non-ASCII output (e.g. Cyrillic names on a
/// Russian Windows). Query the active code page and decode accordingly.
#[cfg(windows)]
fn decode_console_output(bytes: &[u8]) -> String {
    // 65001 is the Windows name for UTF-8; everything else is a legacy OEM page.
    let code_page = std::process::Command::new("reg")
        .args([
            "query",
            r"HKLM\SYSTEM\CurrentControlSet\Control\Nls\CodePage",
            "/v",
            "OEMCP",
        ])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.split_once("REG_SZ"))
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_else(|| "437".to_string());
    if code_page == "65001" {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    match encoding_rs::Encoding::for_label(format!("windows-{code_page}").as_bytes()) {
        Some(enc) => enc.decode(bytes).0.into_owned(),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(not(windows))]
fn decode_console_output(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

// ---------- tools ----------

fn run_shell(args: &Value) -> Result<Value, String> {
    let command = str_arg(args, "command").ok_or("missing required argument: command")?;
    let timeout_sec = u64_arg(args, "timeout_sec").unwrap_or(60).max(1);
    let cwd = str_arg(args, "cwd");

    let mut cmd = shell_command(&command, cwd.as_deref())?;
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    configure_process_group(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn command: {e}"))?;
    let stdout_t = drain_pipe(child.stdout.take());
    let stderr_t = drain_pipe(child.stderr.take());

    let start = Instant::now();
    let mut timed_out = false;
    let status = match child.wait_timeout(Duration::from_secs(timeout_sec)) {
        Ok(Some(status)) => Some(status),
        Ok(None) => {
            timed_out = true;
            kill_process_tree(&mut child);
            None
        }
        Err(e) => return Err(format!("failed to wait on child: {e}")),
    };
    let duration_ms = start.elapsed().as_millis() as u64;

    // The tree is dead (or the run succeeded and the pipes are closed), so a
    // short grace is enough; a straggler holding a pipe gets its thread
    // abandoned rather than blocking this call forever.
    let grace = if timed_out {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(30)
    };
    let (stdout, stdout_trunc) = collect_drained(stdout_t, grace);
    let (stderr, stderr_trunc) = collect_drained(stderr_t, grace);

    let exit_code = match status {
        Some(status) if !timed_out => status.code().map(|c| json!(c)).unwrap_or(Value::Null),
        _ => Value::Null,
    };

    Ok(json!({
        "exit_code": exit_code,
        "stdout": bytes_to_value(stdout, stdout_trunc),
        "stderr": bytes_to_value(stderr, stderr_trunc),
        "duration_ms": duration_ms,
        "timed_out": timed_out,
    }))
}

fn run_background(args: &Value) -> Result<Value, String> {
    let command = str_arg(args, "command").ok_or("missing required argument: command")?;
    let cwd = str_arg(args, "cwd");

    let mut cmd = shell_command(&command, cwd.as_deref())?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn command: {e}"))?;
    Ok(json!({ "pid": child.id() }))
}

/// Split one CSV line honoring double-quoted fields.
fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => fields.push(std::mem::take(&mut cur)),
                _ => cur.push(c),
            }
        }
    }
    fields.push(cur);
    fields
}

fn list_processes(args: &Value) -> Result<Value, String> {
    let filter = str_arg(args, "filter").unwrap_or_default().to_lowercase();

    let parse = |line: &str| -> Option<Value> {
        let f = split_csv_line(line);
        let pid = f.get(1)?.trim().parse::<u64>().ok()?;
        let name = f.first()?.trim().to_string();
        let mem = f.get(4)?.trim().to_string();
        Some(json!({ "pid": pid, "name": name, "mem": mem }))
    };

    let mut processes = Vec::new();
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/fo", "csv"])
            .output()
            .map_err(|e| format!("failed to run tasklist: {e}"))?;
        let text = decode_console_output(&out.stdout);
        for line in text.lines().skip(1) {
            if let Some(p) = parse(line) {
                processes.push(p);
            }
        }
    } else {
        let out = Command::new("ps")
            .arg("aux")
            .output()
            .map_err(|e| format!("failed to run ps: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines().skip(1) {
            // USER PID %CPU %MEM VSZ RSS TTY STAT START TIME COMMAND...
            // split_whitespace (not splitn): consecutive spaces must collapse.
            let tokens: Vec<&str> = line.split_whitespace().collect();
            if tokens.len() < 11 {
                continue;
            }
            let pid = tokens[1].parse::<u64>().ok();
            let cpu = tokens[2].parse::<f64>().ok();
            let mem = tokens[3].parse::<f64>().ok();
            let command = tokens[10..].join(" ");
            let (Some(pid), Some(command)) = (pid, (!command.is_empty()).then_some(command)) else {
                continue;
            };
            let name = command.split_whitespace().next().unwrap_or(&command);
            let mut p = json!({ "pid": pid, "name": name, "command": command });
            if let Some(cpu) = cpu {
                p["cpu"] = json!(cpu);
            }
            if let Some(mem) = mem {
                p["mem"] = json!(mem);
            }
            processes.push(p);
        }
    }

    if !filter.is_empty() {
        processes.retain(|p| {
            let name = p["name"].as_str().unwrap_or("");
            let pid = p["pid"].to_string();
            name.to_lowercase().contains(&filter) || pid.contains(&filter)
        });
    }

    Ok(json!({ "processes": processes, "count": processes.len() }))
}

fn kill_process(args: &Value) -> Result<Value, String> {
    let pid = u64_arg(args, "pid").ok_or("missing or invalid argument: pid")?;

    let output = if cfg!(windows) {
        // /T takes the whole process tree down, not just the direct child.
        Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).output()
    }
    .map_err(|e| format!("failed to run kill: {e}"))?;

    if output.status.success() {
        Ok(json!({ "killed": true, "pid": pid }))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!("kill failed for pid {pid}: {stderr}"))
    }
}

fn launch_app(args: &Value) -> Result<Value, String> {
    let name = str_arg(args, "name").ok_or("missing required argument: name")?;
    let app_args = str_arg(args, "args");
    let cwd = str_arg(args, "cwd");

    // No shell, no `cmd /c start`: the name is the executable (or a path),
    // and args go through the argv array — nothing is re-parsed by a shell,
    // so `name` cannot smuggle commands past the tool allowlist. File
    // associations (opening a document with its default app) are handled by
    // handing the path to explorer.exe, which is itself spawned directly.
    let mut cmd = if cfg!(windows) && looks_like_document_path(&name) {
        let mut c = Command::new("explorer.exe");
        c.arg(&name);
        c
    } else {
        let mut c = Command::new(&name);
        if let Some(a) = &app_args {
            c.arg(a);
        }
        c
    };
    if let Some(dir) = cwd.as_deref() {
        validate_cwd(dir)?;
        cmd.current_dir(dir);
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("failed to launch '{name}': {e}"))?;
    Ok(json!({ "launched": true, "name": name }))
}

/// A document path (has a separator or an extension, and is not an .exe) is
/// opened through explorer.exe so file associations still work; anything
/// else is treated as an executable name/path.
fn looks_like_document_path(name: &str) -> bool {
    let is_exe = name.to_lowercase().ends_with(".exe");
    (name.contains('\\') || name.contains('/') || name.contains('.')) && !is_exe
}

fn list_installed_apps(args: &Value) -> Result<Value, String> {
    let query = str_arg(args, "query").unwrap_or_default().to_lowercase();

    let mut apps: Vec<Value> = Vec::new();
    if cfg!(windows) {
        // Both the native and the 32-bit-on-64-bit views of the Uninstall key.
        let keys = [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            r"HKLM\SOFTWARE\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ];
        for key in keys {
            let out = Command::new("reg")
                .args(["query", key, "/s", "/v", "DisplayName"])
                .output()
                .map_err(|e| format!("failed to run reg query: {e}"))?;
            let text = decode_console_output(&out.stdout);
            for line in text.lines() {
                let Some((_, value)) = line.split_once("REG_SZ") else {
                    continue;
                };
                let name = value.trim();
                if name.is_empty() {
                    continue;
                }
                if !query.is_empty() && !name.to_lowercase().contains(&query) {
                    continue;
                }
                let app = json!({ "name": name });
                if !apps.contains(&app) {
                    apps.push(app);
                }
            }
        }
    } else {
        // Unix has no system-wide install registry; fall back to a `which`
        // lookup when the caller names a specific binary.
        if !query.is_empty() {
            if let Ok(out) = Command::new("which").arg(&query).output() {
                if out.status.success() {
                    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !path.is_empty() {
                        apps.push(json!({ "name": query, "path": path }));
                    }
                }
            }
        }
    }

    Ok(json!({ "apps": apps, "count": apps.len() }))
}
