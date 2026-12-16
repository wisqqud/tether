# Tether

<p align="center">
  <img src="assets/hero.png" alt="Tether: AI agent connected to your PC" width="720">
</p>

**Give any AI agent full control of your PC — one binary, zero dependencies.**

Your AI chat can write code and run commands in its own sandbox. It cannot touch
*your* machine: click your mouse, read your screen, edit your files, run your
apps. Tether is the missing link — a single Rust binary that turns any computer
into a tool the agent can use over plain HTTP, even when the agent's only
interface is a bash prompt.

```
┌─────────────────────┐        HTTPS (cloudflared)        ┌──────────────────────┐
│  Any AI chat        │ ────────────────────────────────► │  Your PC             │
│  (Codex, Claude,    │   POST /tool/screenshot           │  tether serve        │
│  ChatGPT, anything  │   POST /tool/mouse_click          │  ├─ screen capture   │
│  with a shell)      │   POST /batch  ← one round-trip   │  ├─ mouse/keyboard   │
│                     │ ◄──────────────────────────────── │  ├─ files + shell    │
└─────────────────────┘        JSON results                 └──────────────────────┘
```

## Why Tether

- **Works with shell-only agents.** No MCP, no API, no app install on the agent
  side. If it can `curl`, it can drive your PC.
- **One binary.** `tether serve` is the whole server. No Python, no Node, no
  database, no venv.
- **Fast over slow links.** The `/batch` endpoint runs a whole action sequence
  (move → click → screenshot) in one round-trip — critical over a tunnel.

<p align="center">
  <img src="assets/batch.png" alt="One batched round-trip instead of many" width="720">
</p>

- **Safe by default.** Listens on `127.0.0.1` only, bearer-token auth with
  constant-time comparison, optional tool allowlist (`--allow screenshot,read_file`).
- **Zero-context onboarding.** `tether prompt` prints a complete briefing —
  URL, token, protocol, every tool with arguments — ready to paste into a fresh
  AI chat.

## Quick start

```powershell
# 1. On your PC: start the bridge (add --tunnel for remote access).
#    With --tunnel, serve prints a public https://<random-words>.trycloudflare.com
#    URL — that URL is what the agent must use. 127.0.0.1 is only reachable
#    on your own PC, so a remote agent cannot connect to it.
tether serve --tunnel

# 2. Point the client at the PUBLIC URL that serve just printed:
$env:TETHER_URL = "https://example-words-here.trycloudflare.com"

# 3. Copy the printed briefing into any AI chat
tether prompt
```

Without `--tunnel` the bridge is localhost-only — fine when the agent runs on
the same PC; skip step 2.

Security note: `tether serve --tunnel` without `--allow` restricts the bridge to
a read-only tool set. Pass `--allow <names>` for a custom set, or `--yes` to
explicitly confirm exposing ALL tools through the tunnel.

That's it. The agent now calls your PC like any other tool:

```bash
# From the agent's shell:
curl -s "$TETHER_URL/tool/screenshot" -H "Authorization: Bearer $TETHER_TOKEN" -d '{}'
curl -s "$TETHER_URL/tool/run_shell" -H "Authorization: Bearer $TETHER_TOKEN" \
     -d '{"command":"Get-Process | Measure-Object"}'
# Or a whole sequence in one round-trip:
curl -s "$TETHER_URL/batch" -H "Authorization: Bearer $TETHER_TOKEN" -d '[
  {"tool":"mouse_move","args":{"x":960,"y":540}},
  {"tool":"mouse_click","args":{}},
  {"tool":"screenshot","args":{}}]'
```

Or with the built-in client (no curl needed):

```bash
tether run screenshot --url $TETHER_URL --token $TETHER_TOKEN
tether tools
```

## Tools

| Group | Tools |
|---|---|
| **Screen** | `screenshot`, `screenshot_window`, `screen_info`, `list_windows`, `focus_window`, `window_action`, `move_window` |
| **Input** | `mouse_move`, `mouse_click`, `mouse_drag`, `mouse_scroll`, `type_text`, `press_key`, `hotkey`, `paste_text`, `clipboard` |
| **Files** | `read_file`, `write_file`, `edit_file`, `glob_files`, `grep_files`, `list_dir` |
| **Shell** | `run_shell`, `run_background`, `list_processes`, `kill_process`, `launch_app`, `list_installed_apps` |
| **System** | `wait`, `notify`, `sys_info`, `battery` |

`GET /health` returns the live catalog with the exact JSON schema of every tool
— an agent never has to guess arguments.

## Security model

Tether gives an AI **full control of the machine it runs on**. That is the
product. Read this before exposing it:

- The server binds to `127.0.0.1` unless you explicitly start a tunnel.
- Every request requires a bearer token (auto-generated, stored in `~/.tether/token`).
- `tether serve` prints the real token at startup; `tether prompt` picks it up
  automatically (or from `TETHER_TOKEN`). Prefer that over `--token`, which is
  visible in `ps` and shell history.
- To rotate the token: delete `~/.tether/token` and restart `tether serve` — a
  new token is generated and printed. Update any clients that saved the old one.
- With `--tunnel`, tools are restricted to a read-only set (`screenshot`,
  `screen_info`, `list_windows`, `sys_info`, `battery`, `read_file`,
  `glob_files`, `grep_files`, `list_dir`, `clipboard`) unless you pass
  `--allow` or confirm the full set with `--yes`. Note the allowlist is
  name-based, so `clipboard` permits both read and write.
- `--allow` restricts the tool set, e.g. `tether serve --allow screenshot,read_file,list_dir`
  for a read-only observation agent.
- A quick tunnel URL is unguessable but public. Treat the token as a password:
  anyone with both can run commands on your PC.
- Run it as a normal user, not Administrator, unless a task truly needs it.

## Installing

### Option A — download a prebuilt binary (no Rust needed)

Grab `tether.exe` from the GitHub Releases page of this project (prebuilt
Windows binaries are published there). Then install cloudflared (needed only
for `--tunnel`):

```powershell
winget install --id Cloudflare.cloudflared -e
```

### Option B — build from source

Prerequisites: Rust (via Rustup) and, for remote access, cloudflared.

```powershell
# Rustup + stable toolchain
winget install --id Rustlang.Rustup -e
rustup default stable

# cloudflared — only needed for `tether serve --tunnel`
winget install --id Cloudflare.cloudflared -e

git clone <this repo>
cd tether
cargo build --release
# Windows: target/release/tether.exe
```

Cross-compiling for Windows from Linux/macOS: `cargo build --release --target x86_64-pc-windows-gnu`
(the Windows-specific input/screen backends use `enigo`, `scrap` and the
`windows` crate and only compile on Windows targets).

## License

MIT — see [LICENSE](LICENSE).
