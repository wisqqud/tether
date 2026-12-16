// Tether — give any AI agent full control of your PC over HTTP.
// Single binary: `tether serve` runs the bridge, `tether run <tool>` calls it,
// `tether prompt` prints a zero-context briefing for an AI chat.
mod tools;
mod server;
mod client;
mod prompt;
mod tunnel;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "tether", version, about = "Full PC access for AI agents, one binary")]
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
        /// Restrict to these tool names (comma-separated); default: all
        #[arg(long)]
        allow: Option<String>,
    },
    /// Call one tool on a running bridge; prints the JSON result
    Run {
        /// Bridge base URL (or set TETHER_URL)
        #[arg(long)]
        url: Option<String>,
        /// Bridge token (or set TETHER_TOKEN)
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

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Serve { port, tunnel, allow } => {
            let allow: Option<Vec<String>> = allow.map(|s| s.split(',').map(|x| x.trim().to_string()).collect());
            tokio::runtime::Runtime::new()?.block_on(server::serve(port, tunnel, allow))
        }
        Cmd::Run { url, token, tool, args } => {
            let v: serde_json::Value = serde_json::from_str(&args)?;
            let out = client::call(&url, &token, &tool, v)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Cmd::Tools { url, token } => {
            let out = client::list(&url, &token)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Cmd::Prompt { url, token, no_copy } => prompt::print_prompt(url, token, no_copy),
    }
}
