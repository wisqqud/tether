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
# 1. On your PC: start the bridge (add --tunnel for remote access)
tether serve --tunnel

# 2. Copy the printed briefing into any AI chat
tether prompt
```

That's it. The agent now calls your PC like any other tool:

```bash
# From the agent's shell:
curl -s "$TETHER_URL/tool/screenshot" -H "Authorization: Bearer $TETHER_TOKEN"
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
- `--allow` restricts the tool set, e.g. `tether serve --allow screenshot,read_file,list_dir`
  for a read-only observation agent.
- A quick tunnel URL is unguessable but public. Treat the token as a password:
  anyone with both can run commands on your PC.
- Run it as a normal user, not Administrator, unless a task truly needs it.

## Building

```bash
cargo build --release
# Windows: target/release/tether.exe
```

Cross-compiling for Windows from Linux/macOS: `cargo build --release --target x86_64-pc-windows-gnu`
(the Windows-specific input/screen backends use `enigo`, `scrap` and the
`windows` crate and only compile on Windows targets).

## License

MIT — see [LICENSE](LICENSE).
