// tools/input.rs — mouse, keyboard and clipboard tools.
//
// Windows is implemented on top of enigo 0.2 (mouse/keyboard) and arboard 3
// (clipboard). Every other platform gets a stub backend that returns
// Err("unavailable on this platform"); argument parsing and validation still
// run, so callers see identical schema errors everywhere.

use serde_json::{json, Value};

use super::{Tool, ToolRegistry};

const UNAVAILABLE: &str = "unavailable on this platform";
/// Animation length for `smooth: true` on point-to-point moves (seconds).
const SMOOTH_MOVE_SECS: f64 = 0.15;

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

pub fn register(r: &mut ToolRegistry) {
    r.insert(Tool {
        name: "mouse_move",
        description:
            "Move the mouse cursor to absolute screen coordinates (pixels, origin at top-left).",
        schema: json!({
            "type": "object",
            "properties": {
                "x": { "type": "integer", "description": "target X in pixels" },
                "y": { "type": "integer", "description": "target Y in pixels" },
                "smooth": { "type": "boolean", "default": false,
                            "description": "animate the cursor along the path instead of jumping" }
            },
            "required": ["x", "y"]
        }),
        run: tool_mouse_move,
    });

    r.insert(Tool {
        name: "mouse_click",
        description: "Click a mouse button, optionally moving to the given coordinates first.",
        schema: json!({
            "type": "object",
            "properties": {
                "x": { "type": "integer", "description": "target X in pixels (omit to click at the current position)" },
                "y": { "type": "integer", "description": "target Y in pixels (omit to click at the current position)" },
                "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
                "clicks": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1,
                            "description": "number of clicks (2 = double-click)" },
                "smooth": { "type": "boolean", "default": false }
            }
        }),
        run: tool_mouse_click,
    });

    r.insert(Tool {
        name: "mouse_drag",
        description: "Press the mouse button at the start point, move along an interpolated path, release at the end point.",
        schema: json!({
            "type": "object",
            "properties": {
                "from_x": { "type": "integer", "description": "start X in pixels" },
                "from_y": { "type": "integer", "description": "start Y in pixels" },
                "to_x": { "type": "integer", "description": "end X in pixels" },
                "to_y": { "type": "integer", "description": "end Y in pixels" },
                "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
                "duration": { "type": "number", "minimum": 0.01, "maximum": 30.0, "default": 0.5,
                              "description": "seconds the drag should take" }
            },
            "required": ["from_x", "from_y", "to_x", "to_y"]
        }),
        run: tool_mouse_drag,
    });

    r.insert(Tool {
        name: "mouse_scroll",
        description: "Scroll the mouse wheel; positive clicks scroll down, negative scroll up.",
        schema: json!({
            "type": "object",
            "properties": {
                "clicks": { "type": "integer", "description": "wheel notches; positive = down, negative = up" },
                "x": { "type": "integer", "description": "optional X to move to before scrolling" },
                "y": { "type": "integer", "description": "optional Y to move to before scrolling" }
            },
            "required": ["clicks"]
        }),
        run: tool_mouse_scroll,
    });

    r.insert(Tool {
        name: "type_text",
        description: "Type text into the focused window, optionally paced at a human-like speed.",
        schema: json!({
            "type": "object",
            "properties": {
                "text": { "type": "string", "description": "text to type" },
                "wpm": { "type": "integer", "minimum": 0, "maximum": 1000, "default": 0,
                         "description": "typing speed in words per minute; 0 = type instantly" }
            },
            "required": ["text"]
        }),
        run: tool_type_text,
    });

    r.insert(Tool {
        name: "press_key",
        description: "Press a special key one or more times.",
        schema: json!({
            "type": "object",
            "properties": {
                "key": { "type": "string",
                         "enum": ["enter", "tab", "escape", "backspace", "delete", "up", "down",
                                  "left", "right", "home", "end", "pageup", "pagedown",
                                  "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12"] },
                "presses": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1 }
            },
            "required": ["key"]
        }),
        run: tool_press_key,
    });

    r.insert(Tool {
        name: "hotkey",
        description: "Press a key combination: modifiers held down, then the key, then modifiers released.",
        schema: json!({
            "type": "object",
            "properties": {
                "keys": { "type": "array", "items": { "type": "string" },
                          "description": "modifier names (ctrl, shift, alt, win) followed by the actual key, e.g. [\"ctrl\", \"shift\", \"s\"]" }
            },
            "required": ["keys"]
        }),
        run: tool_hotkey,
    });

    r.insert(Tool {
        name: "paste_text",
        description: "Put text on the clipboard and paste it with Ctrl+V.",
        schema: json!({
            "type": "object",
            "properties": {
                "text": { "type": "string", "description": "text to paste" }
            },
            "required": ["text"]
        }),
        run: tool_paste_text,
    });

    r.insert(Tool {
        name: "clipboard",
        description: "Read from or write to the system clipboard.",
        schema: json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["read", "write"] },
                "text": { "type": "string", "description": "text to store (required for action=write)" }
            },
            "required": ["action"]
        }),
        run: tool_clipboard,
    });
}

// ---------------------------------------------------------------------------
// Argument types and parsing
// ---------------------------------------------------------------------------

type Args = serde_json::Map<String, Value>;

#[derive(Clone, Copy)]
enum MouseButton {
    Left,
    Right,
    Middle,
}

// On non-Windows the stub backend never reads the payload fields of the
// F/Char variants; silence dead_code there without hiding real problems on
// Windows, where key_of reads them.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy)]
enum KeyName {
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    F(u8),
    Char(char),
}

#[derive(Clone, Copy)]
enum Modifier {
    Ctrl,
    Shift,
    Alt,
    Win,
}

fn obj(args: &Value) -> Result<&Args, String> {
    args.as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())
}

/// Fetch an argument, treating an explicit null as absent.
fn get<'a>(o: &'a Args, key: &str) -> Option<&'a Value> {
    o.get(key).filter(|v| !v.is_null())
}

fn i32_of(key: &str, v: &Value) -> Result<i32, String> {
    let n = v
        .as_i64()
        .ok_or_else(|| format!("argument '{key}' must be an integer, got {v}"))?;
    i32::try_from(n).map_err(|_| format!("argument '{key}' is outside the i32 range: {n}"))
}

fn req_i32(o: &Args, key: &str) -> Result<i32, String> {
    match get(o, key) {
        Some(v) => i32_of(key, v),
        None => Err(format!("missing required argument '{key}'")),
    }
}

fn opt_i32(o: &Args, key: &str) -> Result<Option<i32>, String> {
    match get(o, key) {
        Some(v) => i32_of(key, v).map(Some),
        None => Ok(None),
    }
}

fn arg_i32(o: &Args, key: &str, default: i32) -> Result<i32, String> {
    match get(o, key) {
        Some(v) => i32_of(key, v),
        None => Ok(default),
    }
}

fn arg_bool(o: &Args, key: &str, default: bool) -> Result<bool, String> {
    match get(o, key) {
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("argument '{key}' must be a boolean, got {v}")),
        None => Ok(default),
    }
}

fn arg_f64(o: &Args, key: &str, default: f64) -> Result<f64, String> {
    match get(o, key) {
        Some(v) => v
            .as_f64()
            .ok_or_else(|| format!("argument '{key}' must be a number, got {v}")),
        None => Ok(default),
    }
}

fn req_str(o: &Args, key: &str) -> Result<String, String> {
    match get(o, key) {
        Some(v) => v
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("argument '{key}' must be a string, got {v}")),
        None => Err(format!("missing required argument '{key}'")),
    }
}

fn arg_str(o: &Args, key: &str, default: &str) -> Result<String, String> {
    match get(o, key) {
        Some(v) => v
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("argument '{key}' must be a string, got {v}")),
        None => Ok(default.to_owned()),
    }
}

fn arg_str_list(o: &Args, key: &str) -> Result<Vec<String>, String> {
    match get(o, key) {
        Some(v) => {
            let items = v
                .as_array()
                .ok_or_else(|| format!("argument '{key}' must be an array of strings, got {v}"))?;
            items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("argument '{key}' must contain only strings, got {item}")
                    })
                })
                .collect()
        }
        None => Err(format!("missing required argument '{key}'")),
    }
}

fn parse_button(s: &str) -> Result<MouseButton, String> {
    match s {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        other => Err(format!(
            "unknown button '{other}': expected 'left', 'right' or 'middle'"
        )),
    }
}

fn parse_key(s: &str) -> Result<KeyName, String> {
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "enter" | "return" => return Ok(KeyName::Enter),
        "tab" => return Ok(KeyName::Tab),
        "escape" | "esc" => return Ok(KeyName::Escape),
        "backspace" => return Ok(KeyName::Backspace),
        "delete" | "del" => return Ok(KeyName::Delete),
        "up" => return Ok(KeyName::Up),
        "down" => return Ok(KeyName::Down),
        "left" => return Ok(KeyName::Left),
        "right" => return Ok(KeyName::Right),
        "home" => return Ok(KeyName::Home),
        "end" => return Ok(KeyName::End),
        "pageup" | "page_up" => return Ok(KeyName::PageUp),
        "pagedown" | "page_down" => return Ok(KeyName::PageDown),
        "space" => return Ok(KeyName::Space),
        _ => {}
    }
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u8>() {
            if (1..=12).contains(&n) {
                return Ok(KeyName::F(n));
            }
            return Err(format!(
                "unsupported function key '{s}': only f1..f12 are accepted"
            ));
        }
    }
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Ok(KeyName::Char(c));
    }
    Err(format!(
        "unsupported key '{s}': expected enter, tab, escape, backspace, delete, up, down, left, \
         right, home, end, pageup, pagedown, f1..f12, space, or a single character"
    ))
}

fn parse_modifier(s: &str) -> Result<Modifier, String> {
    // Case-insensitive, like parse_key, so ["Ctrl", "s"] works too.
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "ctrl" | "control" => Ok(Modifier::Ctrl),
        "shift" => Ok(Modifier::Shift),
        "alt" | "option" | "opt" => Ok(Modifier::Alt),
        "win" | "windows" | "meta" | "super" | "cmd" | "command" => Ok(Modifier::Win),
        other => Err(format!(
            "unknown modifier '{other}': expected 'ctrl', 'shift', 'alt' or 'win'"
        )),
    }
}

fn is_modifier(s: &str) -> bool {
    parse_modifier(s).is_ok()
}

// ---------------------------------------------------------------------------
// Shared orchestration
// ---------------------------------------------------------------------------

/// Fixed time step between points of an animated path. A fixed step (instead
/// of clamping the point count) keeps long drags smooth: a 30 s drag gets
/// 3000 points at 10 ms rather than a clamped, jerky ~13 points/s.
const PATH_STEP: std::time::Duration = std::time::Duration::from_millis(10);

/// Interpolated cursor path from `from` to `to`, eased with smoothstep so the
/// motion starts and stops gently.
fn lerp_path(from: (i32, i32), to: (i32, i32), duration: f64) -> Vec<(i32, i32)> {
    // One point per PATH_STEP; the upper cap only guards pathological inputs.
    let steps = ((duration / PATH_STEP.as_secs_f64()).round() as usize).clamp(2, 5_000);
    let dx = (to.0 - from.0) as f64;
    let dy = (to.1 - from.1) as f64;
    let mut points = Vec::with_capacity(steps);
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let eased = t * t * (3.0 - 2.0 * t);
        points.push((
            (from.0 as f64 + dx * eased).round() as i32,
            (from.1 as f64 + dy * eased).round() as i32,
        ));
    }
    points
}

fn path_step(duration: f64, steps: usize) -> std::time::Duration {
    std::time::Duration::from_secs_f64(duration / steps.max(1) as f64)
}

fn animate_to(x: i32, y: i32) -> Result<(), String> {
    let from = platform::cursor_pos()?;
    let path = lerp_path(from, (x, y), SMOOTH_MOVE_SECS);
    platform::move_path(&path, path_step(SMOOTH_MOVE_SECS, path.len()))
}

fn tool_mouse_move(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let x = req_i32(o, "x")?;
    let y = req_i32(o, "y")?;
    let smooth = arg_bool(o, "smooth", false)?;
    if smooth {
        animate_to(x, y)?;
    } else {
        platform::move_to(x, y)?;
    }
    Ok(json!({ "x": x, "y": y, "smooth": smooth }))
}

fn tool_mouse_click(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let button_str = arg_str(o, "button", "left")?;
    let button = parse_button(&button_str)?;
    let clicks = arg_i32(o, "clicks", 1)?;
    if !(1..=100).contains(&clicks) {
        return Err("'clicks' must be between 1 and 100".to_string());
    }
    let x = opt_i32(o, "x")?;
    let y = opt_i32(o, "y")?;
    let smooth = arg_bool(o, "smooth", false)?;
    match (x, y) {
        (Some(x), Some(y)) => {
            if smooth {
                animate_to(x, y)?;
            } else {
                platform::move_to(x, y)?;
            }
        }
        (None, None) => {}
        _ => return Err("mouse_click: 'x' and 'y' must be provided together".to_string()),
    }
    platform::click(button, clicks as u32)?;
    Ok(json!({ "button": button_str, "clicks": clicks, "x": x, "y": y }))
}

fn tool_mouse_drag(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let from_x = req_i32(o, "from_x")?;
    let from_y = req_i32(o, "from_y")?;
    let to_x = req_i32(o, "to_x")?;
    let to_y = req_i32(o, "to_y")?;
    let button_str = arg_str(o, "button", "left")?;
    let button = parse_button(&button_str)?;
    let duration = arg_f64(o, "duration", 0.5)?;
    if !(0.01..=30.0).contains(&duration) {
        return Err("'duration' must be between 0.01 and 30 seconds".to_string());
    }
    let path = lerp_path((from_x, from_y), (to_x, to_y), duration);
    let step = path_step(duration, path.len());
    // Press at the start point, not wherever the cursor happens to be.
    platform::move_to(from_x, from_y)?;
    platform::button_down(button)?;
    let move_res = platform::move_path(&path, step);
    // Always release, even when the move failed, so we never leave the
    // button held down on the user's desktop.
    let up_res = platform::button_up(button);
    move_res?;
    up_res?;
    Ok(json!({
        "from": [from_x, from_y],
        "to": [to_x, to_y],
        "button": button_str,
        "duration": duration,
    }))
}

fn tool_mouse_scroll(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let clicks = req_i32(o, "clicks")?;
    if clicks == i32::MIN {
        return Err("'clicks' is out of range".to_string());
    }
    let x = opt_i32(o, "x")?;
    let y = opt_i32(o, "y")?;
    match (x, y) {
        (Some(x), Some(y)) => platform::move_to(x, y)?,
        (None, None) => {}
        _ => return Err("mouse_scroll: 'x' and 'y' must be provided together".to_string()),
    }
    platform::scroll(clicks)?;
    Ok(json!({ "clicks": clicks, "x": x, "y": y }))
}

fn tool_type_text(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let text = req_str(o, "text")?;
    let wpm = arg_i32(o, "wpm", 0)?;
    if !(0..=1000).contains(&wpm) {
        return Err("'wpm' must be between 0 and 1000".to_string());
    }
    if !text.is_empty() {
        if wpm == 0 {
            platform::send_text(&text)?;
        } else {
            // Standard estimate: one "word" is 5 keystrokes.
            let per_char = 60.0 / (wpm as f64 * 5.0);
            let delay = std::time::Duration::from_secs_f64(per_char);
            // One backend instance for the whole call, not one per character.
            platform::send_text_paced(&text, delay)?;
        }
    }
    Ok(json!({ "chars": text.chars().count(), "wpm": wpm }))
}

fn tool_press_key(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let key_str = req_str(o, "key")?;
    let key = parse_key(&key_str)?;
    let presses = arg_i32(o, "presses", 1)?;
    if !(1..=100).contains(&presses) {
        return Err("'presses' must be between 1 and 100".to_string());
    }
    platform::tap_key(key, presses as u32)?;
    Ok(json!({ "key": key_str, "presses": presses }))
}

fn tool_hotkey(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let keys = arg_str_list(o, "keys")?;
    if keys.is_empty() {
        return Err("hotkey: 'keys' must contain at least one key".to_string());
    }
    let mods = &keys[..keys.len() - 1];
    let last = &keys[keys.len() - 1];
    if is_modifier(last) {
        return Err(format!(
            "hotkey: the last key must be the actual key to press (e.g. [\"ctrl\", \"s\"]), \
             not the modifier '{last}'"
        ));
    }
    let mut modifiers = Vec::with_capacity(mods.len());
    for name in mods {
        modifiers.push(parse_modifier(name)?);
    }
    let key = parse_key(last)?;
    platform::combo(&modifiers, key)?;
    Ok(json!({ "keys": keys }))
}

fn tool_paste_text(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let text = req_str(o, "text")?;
    // arboard's set_text is synchronous: once it returns, the OS clipboard
    // already holds the new text, so no settle delay is needed before Ctrl+V.
    // Save the user's clipboard so it can be restored after the paste.
    let previous = platform::clip_read().ok();
    platform::clip_write(&text)?;
    let paste_res = platform::paste_combo();
    // Restore the user's clipboard even when the paste failed.
    let restore_res = match &previous {
        Some(prev) => platform::clip_write(prev),
        None => Ok(()),
    };
    paste_res?;
    restore_res?;
    Ok(json!({ "chars": text.chars().count() }))
}

fn tool_clipboard(args: &Value) -> Result<Value, String> {
    let o = obj(args)?;
    let action = req_str(o, "action")?;
    match action.as_str() {
        "read" => {
            let text = platform::clip_read()?;
            Ok(json!({ "action": "read", "text": text }))
        }
        "write" => {
            let text = match get(o, "text") {
                Some(v) => v
                    .as_str()
                    .ok_or_else(|| format!("argument 'text' must be a string, got {v}"))?,
                None => return Err("clipboard: 'text' is required for action=write".to_string()),
            };
            platform::clip_write(text)?;
            Ok(json!({ "action": "write", "chars": text.chars().count() }))
        }
        other => Err(format!(
            "unknown action '{other}': expected 'read' or 'write'"
        )),
    }
}

// ---------------------------------------------------------------------------
// Platform backends
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod platform {
    use std::thread;
    use std::time::Duration;

    use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};

    use super::{KeyName, Modifier, MouseButton};

    fn enigo() -> Result<Enigo, String> {
        Enigo::new(&Settings::default())
            .map_err(|e| format!("failed to initialize input backend: {e}"))
    }

    fn button_of(b: MouseButton) -> Button {
        match b {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
        }
    }

    fn key_of(k: KeyName) -> Key {
        match k {
            KeyName::Enter => Key::Return,
            KeyName::Tab => Key::Tab,
            KeyName::Escape => Key::Escape,
            KeyName::Backspace => Key::Backspace,
            KeyName::Delete => Key::Delete,
            KeyName::Up => Key::UpArrow,
            KeyName::Down => Key::DownArrow,
            KeyName::Left => Key::LeftArrow,
            KeyName::Right => Key::RightArrow,
            KeyName::Home => Key::Home,
            KeyName::End => Key::End,
            KeyName::PageUp => Key::PageUp,
            KeyName::PageDown => Key::PageDown,
            KeyName::Space => Key::Space,
            KeyName::F(1) => Key::F1,
            KeyName::F(2) => Key::F2,
            KeyName::F(3) => Key::F3,
            KeyName::F(4) => Key::F4,
            KeyName::F(5) => Key::F5,
            KeyName::F(6) => Key::F6,
            KeyName::F(7) => Key::F7,
            KeyName::F(8) => Key::F8,
            KeyName::F(9) => Key::F9,
            KeyName::F(10) => Key::F10,
            KeyName::F(11) => Key::F11,
            KeyName::F(12) => Key::F12,
            // parse_key only accepts f1..f12
            KeyName::F(_) => unreachable!("function key out of range"),
            KeyName::Char(c) => Key::Unicode(c),
        }
    }

    fn modifier_of(m: Modifier) -> Key {
        match m {
            Modifier::Ctrl => Key::Control,
            Modifier::Shift => Key::Shift,
            Modifier::Alt => Key::Alt,
            Modifier::Win => Key::Meta,
        }
    }

    pub(super) fn cursor_pos() -> Result<(i32, i32), String> {
        let e = enigo()?;
        e.location()
            .map_err(|e| format!("failed to read cursor position: {e}"))
    }

    pub(super) fn move_to(x: i32, y: i32) -> Result<(), String> {
        let mut e = enigo()?;
        e.move_mouse(x, y, Coordinate::Abs)
            .map_err(|e| format!("mouse move failed: {e}"))
    }

    pub(super) fn move_path(points: &[(i32, i32)], step: Duration) -> Result<(), String> {
        let mut e = enigo()?;
        for &(x, y) in points {
            e.move_mouse(x, y, Coordinate::Abs)
                .map_err(|e| format!("mouse move failed: {e}"))?;
            thread::sleep(step);
        }
        Ok(())
    }

    pub(super) fn click(b: MouseButton, clicks: u32) -> Result<(), String> {
        let mut e = enigo()?;
        let b = button_of(b);
        for i in 0..clicks {
            if i > 0 {
                thread::sleep(Duration::from_millis(25));
            }
            e.button(b, Direction::Click)
                .map_err(|e| format!("mouse click failed: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn button_down(b: MouseButton) -> Result<(), String> {
        let mut e = enigo()?;
        e.button(button_of(b), Direction::Press)
            .map_err(|e| format!("mouse press failed: {e}"))
    }

    pub(super) fn button_up(b: MouseButton) -> Result<(), String> {
        let mut e = enigo()?;
        e.button(button_of(b), Direction::Release)
            .map_err(|e| format!("mouse release failed: {e}"))
    }

    pub(super) fn scroll(clicks: i32) -> Result<(), String> {
        // enigo scrolls up for positive amounts; the tool contract is
        // "positive = scroll down", so negate here.
        let amount = clicks
            .checked_neg()
            .ok_or_else(|| "'clicks' is out of range".to_string())?;
        let mut e = enigo()?;
        e.scroll(amount, Axis::Vertical)
            .map_err(|e| format!("scroll failed: {e}"))
    }

    pub(super) fn send_text(s: &str) -> Result<(), String> {
        let mut e = enigo()?;
        e.text(s).map_err(|e| format!("typing failed: {e}"))
    }

    /// Type `s` one character at a time with `delay` between characters,
    /// using a single Enigo instance for the whole call.
    pub(super) fn send_text_paced(s: &str, delay: Duration) -> Result<(), String> {
        let mut e = enigo()?;
        for (i, c) in s.chars().enumerate() {
            if i > 0 {
                thread::sleep(delay);
            }
            e.text(&c.to_string())
                .map_err(|e| format!("typing failed: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn tap_key(k: KeyName, presses: u32) -> Result<(), String> {
        let mut e = enigo()?;
        let key = key_of(k);
        for i in 0..presses {
            if i > 0 {
                thread::sleep(Duration::from_millis(25));
            }
            e.key(key, Direction::Click)
                .map_err(|e| format!("key press failed: {e}"))?;
        }
        Ok(())
    }

    fn release_modifiers(e: &mut Enigo, mods: &[Modifier]) -> Result<(), String> {
        for m in mods.iter().rev() {
            e.key(modifier_of(*m), Direction::Release)
                .map_err(|e| format!("modifier release failed: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn combo(mods: &[Modifier], key: KeyName) -> Result<(), String> {
        let mut e = enigo()?;
        for m in mods {
            e.key(modifier_of(*m), Direction::Press)
                .map_err(|e| format!("modifier press failed: {e}"))?;
        }
        // Release the modifiers on every path: if the key press fails, we
        // must not leave Ctrl/Alt/Win stuck down at the OS level.
        let key_res = e
            .key(key_of(key), Direction::Click)
            .map_err(|e| format!("key press failed: {e}"));
        let release_res = release_modifiers(&mut e, mods);
        key_res?;
        release_res?;
        Ok(())
    }

    /// Ctrl+V as a real virtual-key combo. `Key::Unicode('v')` is delivered
    /// via KEYEVENTF_UNICODE (VK_PACKET) on Windows, which many applications
    /// do not recognize as a hotkey when combined with a modifier;
    /// `Key::Other` maps to a Virtual_Key instead (VK_V = 0x56).
    pub(super) fn paste_combo() -> Result<(), String> {
        let mut e = enigo()?;
        e.key(Key::Control, Direction::Press)
            .map_err(|e| format!("modifier press failed: {e}"))?;
        let key_res = e
            .key(Key::Other(0x56), Direction::Click)
            .map_err(|e| format!("key press failed: {e}"));
        let release_res = e
            .key(Key::Control, Direction::Release)
            .map_err(|e| format!("modifier release failed: {e}"));
        key_res?;
        release_res?;
        Ok(())
    }

    pub(super) fn clip_read() -> Result<String, String> {
        let mut cb =
            arboard::Clipboard::new().map_err(|e| format!("clipboard unavailable: {e}"))?;
        cb.get_text()
            .map_err(|e| format!("failed to read clipboard: {e}"))
    }

    pub(super) fn clip_write(s: &str) -> Result<(), String> {
        let mut cb =
            arboard::Clipboard::new().map_err(|e| format!("clipboard unavailable: {e}"))?;
        cb.set_text(s.to_owned())
            .map_err(|e| format!("failed to write clipboard: {e}"))
    }
}

#[cfg(not(windows))]
#[allow(unused_variables)]
mod platform {
    use std::time::Duration;

    use super::{KeyName, Modifier, MouseButton};

    const ERR: &str = super::UNAVAILABLE;

    pub(super) fn cursor_pos() -> Result<(i32, i32), String> {
        Err(ERR.into())
    }

    pub(super) fn move_to(x: i32, y: i32) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn move_path(points: &[(i32, i32)], step: Duration) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn click(b: MouseButton, clicks: u32) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn button_down(b: MouseButton) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn button_up(b: MouseButton) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn scroll(clicks: i32) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn send_text(s: &str) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn send_text_paced(s: &str, delay: Duration) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn tap_key(k: KeyName, presses: u32) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn combo(mods: &[Modifier], key: KeyName) -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn paste_combo() -> Result<(), String> {
        Err(ERR.into())
    }

    pub(super) fn clip_read() -> Result<String, String> {
        Err(ERR.into())
    }

    pub(super) fn clip_write(s: &str) -> Result<(), String> {
        Err(ERR.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_keys_case_insensitively() {
        assert!(matches!(parse_key("ENTER"), Ok(KeyName::Enter)));
        assert!(matches!(parse_key("page_down"), Ok(KeyName::PageDown)));
        assert!(matches!(parse_key("F12"), Ok(KeyName::F(12))));
        assert!(matches!(parse_key("s"), Ok(KeyName::Char('s'))));
        assert!(parse_key("f13").is_err());
        assert!(parse_key("nope").is_err());
    }

    #[test]
    fn parses_modifiers_and_buttons() {
        assert!(matches!(parse_modifier("ctrl"), Ok(Modifier::Ctrl)));
        assert!(matches!(parse_modifier("cmd"), Ok(Modifier::Win)));
        assert!(parse_modifier("enter").is_err());
        assert!(matches!(parse_button("middle"), Ok(MouseButton::Middle)));
        assert!(parse_button("side").is_err());
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(tool_mouse_move(&json!({"x": 1})).is_err()); // missing y
        assert!(tool_mouse_move(&json!({"x": "a", "y": 2})).is_err());
        assert!(tool_hotkey(&json!({"keys": ["ctrl"]})).is_err()); // only a modifier
        assert!(tool_clipboard(&json!({"action": "write"})).is_err()); // no text
        assert!(tool_clipboard(&json!({"action": "zoom"})).is_err());
    }

    #[test]
    #[cfg(not(windows))]
    fn stub_backend_reports_unavailable() {
        let err = tool_mouse_move(&json!({"x": 1, "y": 2})).unwrap_err();
        assert_eq!(err, "unavailable on this platform");
    }

    #[test]
    fn lerp_path_hits_the_target() {
        let pts = lerp_path((0, 0), (100, 50), 0.5);
        assert_eq!(*pts.last().unwrap(), (100, 50));
        assert!(pts.len() >= 2);
    }
}
