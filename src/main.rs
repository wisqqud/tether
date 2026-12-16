// Tether — give any AI agent full control of your PC over HTTP.
// Single binary: `tether serve` runs the bridge, `tether run <tool>` calls it,
// `tether prompt` prints a zero-context briefing for an AI chat.
mod client;
mod prompt;
mod server;
mod tools;
mod tunnel;

use clap::{Parser, Subcommand};

/// Read-only tools allowed by default when `--tunnel` runs without `--allow`.
/// Everything here can observe the machine but not change it. The server
/// allowlist is name-based, so `clipboard` permits both read and write until
/// arg-level filtering exists in the server.
const READ_ONLY_TOOLS: &[&str] = &[
    "screenshot",
    "screen_info",
    "list_windows",
    "sys_info",
    "battery",
    "read_file",
    "glob_files",
    "grep_files",
    "list_dir",
    "clipboard",
];

#[derive(Parser)]
#[command(
    name = "tether",
    version,
    about = "Full PC access for AI agents, one binary"
)]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Run the HTTP bridge on this machine
    Serve {
        /// Port to listen on (default 8765, localhost only)
        #[arg(long, default_value_t = 8765)]
        port: u16,
        /// Expose via a cloudflared quick tunnel (prints the public URL)
        #[arg(long, default_value_t = false)]
        tunnel: bool,
        /// Restrict to these tool names (comma-separated). Default: all on
        /// localhost; a read-only set when --tunnel is used without --allow
        #[arg(long)]
        allow: Option<String>,
        /// Confirm exposing ALL tools through --tunnel without --allow
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
    /// Call one tool on a running bridge; prints the JSON result
    Run {
        /// Bridge base URL (or set TETHER_URL)
        #[arg(long)]
        url: Option<String>,
        /// Bridge token (or set TETHER_TOKEN; also read from ~/.tether/token)
        #[arg(long)]
        token: Option<String>,
        /// Tool name, e.g. screenshot, run_shell, type_text
        tool: String,
        /// Tool arguments as JSON, e.g. '{"x":100,"y":200}'
        #[arg(default_value = "{}")]
        args: String,
    },
    /// List tools available on a bridge
    Tools {
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        token: Option<String>,
    },
    /// Print (and copy) a ready-to-paste briefing for a zero-context AI chat
    Prompt {
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        token: Option<String>,
        /// Do not copy to clipboard
        #[arg(long, default_value_t = false)]
        no_copy: bool,
    },
}

/// Safe default for `--tunnel`: without an explicit `--allow`, only read-only
/// tools are exposed. `--yes` confirms the full tool set over the public URL.
fn resolve_allowlist(tunnel: bool, allow: Option<Vec<String>>, yes: bool) -> Option<Vec<String>> {
    if !tunnel {
        return allow;
    }
    match allow {
        Some(list) => Some(list),
        None if yes => {
            eprintln!(
                "[tether] WARNING: --tunnel --yes exposes ALL tools (run_shell, file writes, \
                 mouse/keyboard input) through a public https://*.trycloudflare.com URL"
            );
            None
        }
        None => {
            eprintln!("[tether] --tunnel without --allow: restricting to read-only tools");
            eprintln!(
                "[tether] use --allow <names> for a custom set, or --yes to expose all tools"
            );
            Some(READ_ONLY_TOOLS.iter().map(|s| s.to_string()).collect())
        }
    }
}

/// Token precedence: --token (discouraged: visible in `ps` and shell history),
/// then TETHER_TOKEN, then ~/.tether/token written by `tether serve`. Returns
/// None when TETHER_TOKEN is set so the client resolves it itself.
fn resolve_token(flag: Option<String>) -> Option<String> {
    if flag.is_some() {
        eprintln!(
            "[tether] warning: --token leaks into `ps` and shell history; \
             prefer TETHER_TOKEN or ~/.tether/token"
        );
        return flag;
    }
    if std::env::var("TETHER_TOKEN")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        return None;
    }
    match std::fs::read_to_string(tunnel::token_path()) {
        Ok(t) => {
            let t = t.trim().to_string();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        }
        Err(_) => None,
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Serve {
            port,
            tunnel,
            allow,
            yes,
        } => {
            let allow = allow.map(|s| s.split(',').map(|x| x.trim().to_string()).collect());
            let allow = resolve_allowlist(tunnel, allow, yes);
            tokio::runtime::Runtime::new()?.block_on(server::serve(port, tunnel, allow))
        }
        Cmd::Run {
            url,
            token,
            tool,
            args,
        } => {
            let v: serde_json::Value = serde_json::from_str(&args)?;
            let token = resolve_token(token);
            let out = client::call(&url, &token, &tool, v)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Cmd::Tools { url, token } => {
            let token = resolve_token(token);
            let out = client::list(&url, &token)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Cmd::Prompt {
            url,
            token,
            no_copy,
        } => {
            let token = resolve_token(token);
            prompt::print_prompt(url, token, no_copy)
        }
    }
}
