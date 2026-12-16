// Tunnel + token management: token lives in ~/.tether/token (0600),
// quick tunnel spawns cloudflared as a child process and scrapes the URL.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex;

pub fn token_path() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".tether").join("token")
}

/// The token is a bearer credential: only its owner may read it. On Windows
/// the file sits in the user profile and is already protected by ACLs; on
/// Unix the mode is enforced here — including tightening a too-open mode
/// left behind by older versions.
#[cfg(unix)]
fn enforce_owner_only(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn enforce_owner_only(_p: &Path) {}

/// Write the token with owner-only mode from the first byte (mode is applied
/// at create time on Unix, not patched after the fact).
#[cfg(unix)]
fn write_token(p: &Path, token: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(p)?;
    f.write_all(token.as_bytes())?;
    Ok(())
}
#[cfg(not(unix))]
fn write_token(p: &Path, token: &str) -> Result<()> {
    std::fs::write(p, token)?;
    Ok(())
}

pub fn load_or_create_token() -> Result<String> {
    let p = token_path();
    if let Ok(t) = std::fs::read_to_string(&p) {
        enforce_owner_only(&p);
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
    write_token(&p, &token)?;
    println!("[tether] new token generated at {}", p.display());
    Ok(token)
}

/// The running cloudflared child. A child owned only by a detached thread
/// survives its parent — an orphaned public tunnel — so the handle lives
/// here and is killed on shutdown.
static TUNNEL_CHILD: Mutex<Option<Child>> = Mutex::new(None);

/// Kill the tunnel child, if it is still running. Safe to call at any point;
/// the watcher thread stops once the handle is taken.
pub fn shutdown_tunnel() {
    let child = TUNNEL_CHILD.lock().expect("tunnel child lock").take();
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
        println!("[tether] cloudflared stopped");
    }
}

/// Best-effort shutdown hook, registered only while a quick tunnel is live:
/// Ctrl+C on every platform, SIGTERM on Unix. Cloudflared usually receives
/// Ctrl+C natively (same console on Windows, same process group on Unix),
/// but the hook guarantees the child is killed even when it does not — and
/// covers SIGTERM aimed at tether alone. The visible behavior is unchanged:
/// the process still terminates, with the conventional signal exit code,
/// after the child is reaped.
fn install_shutdown_hook() {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        std::thread::spawn(|| {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("[tether] shutdown hook unavailable: {e}");
                    return;
                }
            };
            let code = rt.block_on(async {
                #[cfg(unix)]
                {
                    use tokio::signal::unix::{signal, SignalKind};
                    let (mut int, mut term) = match (
                        signal(SignalKind::interrupt()),
                        signal(SignalKind::terminate()),
                    ) {
                        (Ok(i), Ok(t)) => (i, t),
                        // Failed to register: keep the default signal
                        // behavior instead of swallowing the signal.
                        _ => return None,
                    };
                    Some(tokio::select! {
                        _ = int.recv() => 130,
                        _ = term.recv() => 143,
                    })
                }
                #[cfg(not(unix))]
                {
                    match tokio::signal::ctrl_c().await {
                        Ok(_) => Some(130),
                        Err(_) => None,
                    }
                }
            });
            // None = registration failed; restore default semantics by doing
            // nothing (the next signal terminates the process as before).
            if let Some(code) = code {
                shutdown_tunnel();
                std::process::exit(code);
            }
        });
    });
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

    // Surface the pid so a stray process can be matched and killed by hand.
    println!(
        "[tether] cloudflared pid {} (stopped when tether exits)",
        child.id()
    );

    let stderr = child.stderr.take().expect("stderr piped");
    // Park the child in the global registry right away so the shutdown hook
    // can reach it from the very first moment of the tunnel's life.
    *TUNNEL_CHILD.lock().expect("tunnel child lock") = Some(child);
    install_shutdown_hook();

    // cloudflared prints the URL on stderr; read the pipe via a thread and
    // scan lines for trycloudflare.com.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(url) = extract_url(&line) {
                let _ = tx.send(url);
            }
        }
    });
    let url = match rx.recv_timeout(std::time::Duration::from_secs(30)) {
        Ok(url) => url,
        // Setup failed: kill the child we spawned instead of leaking it.
        Err(_) => {
            shutdown_tunnel();
            return Err(anyhow!("tunnel did not produce a URL within 30 s"));
        }
    };

    // Watcher: reap cloudflared when it exits on its own so it does not
    // linger as a zombie, and clear the registry slot for shutdown_tunnel.
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let mut guard = match TUNNEL_CHILD.lock() {
            Ok(g) => g,
            Err(e) => {
                eprintln!("[tether] tunnel watcher lost the child lock: {e}");
                return;
            }
        };
        match guard.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(status)) => {
                    eprintln!("[tether] cloudflared exited ({status})");
                    *guard = None;
                    return;
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("[tether] failed to poll cloudflared: {e}");
                    return;
                }
            },
            // Taken by shutdown_tunnel.
            None => return,
        }
    });
    Ok(url)
}

fn extract_url(line: &str) -> Option<String> {
    let idx = line.find("https://")?;
    let rest = &line[idx..];
    let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
    let url = &rest[..end];
    if url.contains("trycloudflare.com") {
        Some(url.trim_end_matches([',', '.']).to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_url_finds_trycloudflare() {
        assert_eq!(
            extract_url("2024-01-01T00:00:00Z INF +--------------------------------------------------------------------------------------------+"),
            None
        );
        assert_eq!(
            extract_url("|  https://random-words-here.trycloudflare.com  |"),
            Some("https://random-words-here.trycloudflare.com".to_string())
        );
        assert_eq!(extract_url("url: https://example.com/not-a-tunnel"), None);
        // Trailing sentence punctuation is not part of the URL.
        assert_eq!(
            extract_url("available at https://x-y-z.trycloudflare.com."),
            Some("https://x-y-z.trycloudflare.com".to_string())
        );
    }
}
