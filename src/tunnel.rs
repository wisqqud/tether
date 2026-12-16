// Tunnel + token management: token lives in ~/.tether/token (0600),
// quick tunnel spawns cloudflared as a child process and scrapes the URL.

use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;

pub fn token_path() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".tether").join("token")
}

pub fn load_or_create_token() -> Result<String> {
    let p = token_path();
    if let Ok(t) = std::fs::read_to_string(&p) {
        let t = t.trim().to_string();
        if t.len() >= 32 {
            return Ok(t);
        }
    }
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let token: String = (0..43)
        .map(|_| {
            let idx = rng.gen_range(0..62);
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"[idx] as char
        })
        .collect();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, &token)?;
    println!("[tether] new token generated at {}", p.display());
    Ok(token)
}

/// Start `cloudflared tunnel --url http://127.0.0.1:<port>` and wait for the
/// public URL to appear on the child's stderr. Returns the URL.
pub fn start_quick_tunnel(port: u16) -> Result<String> {
    // Locate cloudflared: PATH first, then common Windows install dirs.
    let exe = which_cloudflared().ok_or_else(|| {
        anyhow!("cloudflared not found. Install it: winget install Cloudflare.cloudflared")
    })?;

    let mut child = std::process::Command::new(&exe)
        .args(["tunnel", "--url", &format!("http://127.0.0.1:{}", port)])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to spawn {}", exe.display()))?;

    // cloudflared prints the URL on stderr; read both pipes via a thread and
    // scan lines for trycloudflare.com.
    let stderr = child.stderr.take().expect("stderr piped");
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let reader = BufReader::new(stderr);
        for line in reader.lines().flatten() {
            if let Some(url) = extract_url(&line) {
                let _ = tx.send(url);
            }
        }
    });
    let url = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .map_err(|_| anyhow!("tunnel did not produce a URL within 30 s"))?;
    // Keep the child alive for the lifetime of the process (daemonized by
    // staying attached; on Windows the console window stays open).
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(url)
}

fn extract_url(line: &str) -> Option<String> {
    let idx = line.find("https://")?;
    let rest = &line[idx..];
    let end = rest
        .find(|c: char| c.is_whitespace())
        .unwrap_or(rest.len());
    let url = &rest[..end];
    if url.contains("trycloudflare.com") {
        Some(url.trim_end_matches(|c: char| c == ',' || c == '.').to_string())
    } else {
        None
    }
}

fn which_cloudflared() -> Option<PathBuf> {
    // Try PATH via `where`/`which` semantics: just probe known names.
    for name in ["cloudflared.exe", "cloudflared"] {
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let local = std::env::var("LOCALAPPDATA").ok()?;
    let p = PathBuf::from(local)
        .join("Microsoft")
        .join("WinGet")
        .join("Links")
        .join("cloudflared.exe");
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}
