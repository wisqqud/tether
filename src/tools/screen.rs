// Screen capture and window management tools.
// Windows: capture via scrap (DXGI desktop duplication), windows via Win32.

use serde_json::{json, Value};

use crate::tools::{Tool, ToolRegistry};

pub fn register(r: &mut ToolRegistry) {
    r.insert(Tool {
        name: "screenshot",
        description: "Capture the screen as JPEG; returns {mime, data(base64), width, height}",
        schema: json!({
            "type": "object",
            "properties": {
                "max_width": { "type": "integer", "description": "Downscale so width does not exceed this (default 1600)" },
                "quality": { "type": "integer", "description": "JPEG quality 1-100 (default 80)" },
                "monitor": { "type": "integer", "description": "Monitor index, see screen_info (default 0)" }
            }
        }),
        run: run_screenshot,
    });
    r.insert(Tool {
        name: "screenshot_window",
        description: "Capture a single window by title as JPEG; returns {mime, data(base64), width, height}",
        schema: json!({
            "type": "object",
            "required": ["title"],
            "properties": {
                "title": { "type": "string", "description": "Window title: exact match first, else case-insensitive substring" },
                "max_width": { "type": "integer", "description": "Downscale so width does not exceed this (default 1600)" },
                "quality": { "type": "integer", "description": "JPEG quality 1-100 (default 80)" }
            }
        }),
        run: run_screenshot_window,
    });
    r.insert(Tool {
        name: "screen_info",
        description: "List monitors: index, width, height, position, primary flag",
        schema: json!({ "type": "object", "properties": {} }),
        run: run_screen_info,
    });
    r.insert(Tool {
        name: "list_windows",
        description: "List visible top-level windows with title and process name",
        schema: json!({
            "type": "object",
            "properties": {
                "filter": { "type": "string", "description": "Case-insensitive substring filter on title (default \"\")" }
            }
        }),
        run: run_list_windows,
    });
    r.insert(Tool {
        name: "focus_window",
        description: "Bring a window to the foreground (restoring it first if minimized)",
        schema: json!({
            "type": "object",
            "required": ["title"],
            "properties": {
                "title": { "type": "string", "description": "Window title: exact match first, else case-insensitive substring" }
            }
        }),
        run: run_focus_window,
    });
    r.insert(Tool {
        name: "window_action",
        description: "Minimize, maximize, restore or close a window",
        schema: json!({
            "type": "object",
            "required": ["title", "action"],
            "properties": {
                "title": { "type": "string", "description": "Window title: exact match first, else case-insensitive substring" },
                "action": { "type": "string", "enum": ["minimize", "maximize", "restore", "close"] }
            }
        }),
        run: run_window_action,
    });
    r.insert(Tool {
        name: "move_window",
        description: "Move (and optionally resize) a window",
        schema: json!({
            "type": "object",
            "required": ["title", "x", "y"],
            "properties": {
                "title": { "type": "string", "description": "Window title: exact match first, else case-insensitive substring" },
                "x": { "type": "integer", "description": "New left edge, screen coordinates" },
                "y": { "type": "integer", "description": "New top edge, screen coordinates" },
                "width": { "type": "integer", "description": "New width; omit to keep current" },
                "height": { "type": "integer", "description": "New height; omit to keep current" }
            }
        }),
        run: run_move_window,
    });
}

// ---------- argument parsing (shared, testable) ----------

fn opt_str(args: &Value, key: &str, default: &str) -> Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default.to_owned()),
        Some(v) => v
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("argument '{key}' must be a string")),
    }
}

fn require_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing or non-string argument: {key}"))
}

fn opt_u32(args: &Value, key: &str, default: u32) -> Result<u32, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| *n <= u32::MAX as u64)
            .map(|n| n as u32)
            .ok_or_else(|| format!("argument '{key}' must be a non-negative integer")),
    }
}

fn opt_i32(args: &Value, key: &str) -> Result<Option<i32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .filter(|n| i32::try_from(*n) == Ok(*n as i32))
            .map(|n| Some(n as i32))
            .ok_or_else(|| format!("argument '{key}' must be an integer")),
    }
}

fn require_i32(args: &Value, key: &str) -> Result<i32, String> {
    opt_i32(args, key)?.ok_or_else(|| format!("missing or non-integer argument: {key}"))
}

// ---------- tool entry points ----------

#[cfg(windows)]
fn run_screenshot(args: &Value) -> Result<Value, String> {
    let max_width = opt_u32(args, "max_width", 1600)?.max(1);
    let quality = opt_u32(args, "quality", 80)?.clamp(1, 100);
    let monitor = opt_u32(args, "monitor", 0)?;
    let (w, h, bgra) = win::capture_display(monitor as usize)?;
    let jpeg = win::encode_jpeg(w, h, &bgra, max_width, quality as u8)?;
    Ok(json!({
        "mime": "image/jpeg",
        "data": b64(&jpeg),
        "width": w,
        "height": h,
        "monitor": monitor
    }))
}

#[cfg(not(windows))]
fn run_screenshot(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(windows)]
fn run_screenshot_window(args: &Value) -> Result<Value, String> {
    let title = require_str(args, "title")?;
    let max_width = opt_u32(args, "max_width", 1600)?.max(1);
    let quality = opt_u32(args, "quality", 80)?.clamp(1, 100);
    let hwnd = win::find_window(&title)?;
    let (w, h, bgra) = win::capture_window(hwnd)?;
    let jpeg = win::encode_jpeg(w, h, &bgra, max_width, quality as u8)?;
    Ok(json!({ "mime": "image/jpeg", "data": b64(&jpeg), "width": w, "height": h }))
}

#[cfg(not(windows))]
fn run_screenshot_window(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(windows)]
fn run_screen_info(_args: &Value) -> Result<Value, String> {
    Ok(json!({ "monitors": win::monitors()? }))
}

#[cfg(not(windows))]
fn run_screen_info(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(windows)]
fn run_list_windows(args: &Value) -> Result<Value, String> {
    let filter = opt_str(args, "filter", "")?.to_lowercase();
    let windows = win::windows_with_info()
        .into_iter()
        .filter(|(_, title, _)| !title.is_empty())
        .filter(|(_, title, _)| filter.is_empty() || title.to_lowercase().contains(&filter))
        .map(|(_, title, process)| json!({ "title": title, "process": process }))
        .collect::<Vec<_>>();
    Ok(json!({ "windows": windows, "count": windows.len() }))
}

#[cfg(not(windows))]
fn run_list_windows(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(windows)]
fn run_focus_window(args: &Value) -> Result<Value, String> {
    let title = require_str(args, "title")?;
    win::focus_window(win::find_window(&title)?)?;
    Ok(json!({ "ok": true }))
}

#[cfg(not(windows))]
fn run_focus_window(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(windows)]
fn run_window_action(args: &Value) -> Result<Value, String> {
    let title = require_str(args, "title")?;
    let hwnd = win::find_window(&title)?;
    match require_str(args, "action")?.as_str() {
        "minimize" => win::show(hwnd, win::Show::Minimize)?,
        "maximize" => win::show(hwnd, win::Show::Maximize)?,
        "restore" => win::show(hwnd, win::Show::Restore)?,
        "close" => win::close(hwnd)?,
        other => return Err(format!("unknown action '{other}': expected minimize|maximize|restore|close")),
    }
    Ok(json!({ "ok": true }))
}

#[cfg(not(windows))]
fn run_window_action(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(windows)]
fn run_move_window(args: &Value) -> Result<Value, String> {
    let title = require_str(args, "title")?;
    let x = require_i32(args, "x")?;
    let y = require_i32(args, "y")?;
    let size = match (opt_i32(args, "width")?, opt_i32(args, "height")?) {
        (Some(w), Some(h)) => Some((w, h)),
        (None, None) => None,
        _ => return Err("arguments 'width' and 'height' must be given together".into()),
    };
    win::move_window(win::find_window(&title)?, x, y, size)?;
    Ok(json!({ "ok": true }))
}

#[cfg(not(windows))]
fn run_move_window(_args: &Value) -> Result<Value, String> {
    unavailable()
}

#[cfg(not(windows))]
fn unavailable<T>() -> Result<T, String> {
    Err("unavailable on this platform".into())
}

fn b64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn opt_str_defaults_and_rejects() {
        let args = json!({});
        assert_eq!(opt_str(&args, "filter", "").unwrap(), "");
        assert!(opt_str(&json!({"filter": 3}), "filter", "").is_err());
    }

    #[test]
    fn require_str_reports_missing_key() {
        assert_eq!(require_str(&json!({}), "title").unwrap_err(), "missing or non-string argument: title");
        assert_eq!(require_str(&json!({"title": "Notepad"}), "title").unwrap(), "Notepad");
    }

    #[test]
    fn opt_u32_defaults_and_rejects_negatives() {
        assert_eq!(opt_u32(&json!({}), "quality", 80).unwrap(), 80);
        assert_eq!(opt_u32(&json!({"quality": 95}), "quality", 80).unwrap(), 95);
        assert!(opt_u32(&json!({"quality": -1}), "quality", 80).is_err());
    }

    #[test]
    fn i32_parsers() {
        assert_eq!(require_i32(&json!({"x": -5}), "x").unwrap(), -5);
        assert!(require_i32(&json!({}), "x").is_err());
        assert_eq!(opt_i32(&json!({}), "width").unwrap(), None);
        assert_eq!(opt_i32(&json!({"width": 800}), "width").unwrap(), Some(800));
    }

    #[test]
    fn unavailable_is_reported() {
        assert_eq!(unavailable::<Value>().unwrap_err(), "unavailable on this platform");
    }
}

// ---------- Windows implementation ----------

#[cfg(windows)]
mod win {
    use std::mem;

    use serde_json::{json, Value};
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{BOOL, CloseHandle, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
        DIB_RGB_COLORS, EnumDisplayMonitors, GetDIBits, GetMonitorInfoW, GetWindowDC, HBITMAP,
        HDC, HMONITOR, MONITORENUMPROC, MONITORINFO, MONITORINFOF_PRIMARY, PrintWindow,
        PW_RENDERFULLCONTENT, ReleaseDC, SelectObject, SRCCOPY,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
        SetWindowPos, ShowWindow, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, WNDENUMPROC, WM_CLOSE,
    };
    use windows::Win32::Foundation::HWND;

    const CAPTURE_RETRIES: usize = 10;

    pub fn capture_display(index: usize) -> Result<(usize, usize, Vec<u8>), String> {
        let displays = scrap::Displays::new()
            .map_err(|e| format!("cannot enumerate displays: {e}"))?;
        let display = displays
            .into_iter()
            .nth(index)
            .ok_or_else(|| format!("monitor {index} not found"))?;
        let (w, h) = (display.width() as usize, display.height() as usize);
        if w == 0 || h == 0 {
            return Err("display reported zero size".into());
        }
        let mut capturer = scrap::Capturer::new(&display)
            .map_err(|e| format!("cannot start screen capture: {e}"))?;
        // The first frames may time out while the desktop image is unchanged
        // or the duplication is warming up; retry briefly.
        for _ in 0..CAPTURE_RETRIES {
            match capturer.frame(100) {
                Ok(frame) => {
                    if frame.len() < w * h * 4 {
                        return Err("capture buffer smaller than the display size".into());
                    }
                    return Ok((w, h, frame.to_vec()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(format!("screen capture failed: {e}")),
            }
        }
        Err("screen capture timed out (screen may be locked or idle)".into())
    }

    pub fn capture_window(hwnd: HWND) -> Result<(usize, usize, Vec<u8>), String> {
        unsafe {
            let rect = GetWindowRect(hwnd).map_err(|e| format!("GetWindowRect failed: {e}"))?;
            let w = (rect.right - rect.left).max(0) as usize;
            let h = (rect.bottom - rect.top).max(0) as usize;
            if w == 0 || h == 0 {
                return Err("window has zero size".into());
            }
            let hdc_win = GetWindowDC(hwnd);
            if hdc_win.is_invalid() {
                return Err("GetWindowDC failed".into());
            }
            let hdc_mem = CreateCompatibleDC(Some(hdc_win));
            let hbmp: HBITMAP = CreateCompatibleBitmap(hdc_win, w as i32, h as i32);
            let old = SelectObject(hdc_mem, hbmp.into());

            // PrintWindow handles occluded windows; PW_RENDERFULLCONTENT also
            // works for hardware-accelerated (DirectComposition) windows.
            // Fall back to a plain BitBlt of the window DC.
            let drawn = PrintWindow(hwnd, hdc_mem, PW_RENDERFULLCONTENT).as_bool()
                || BitBlt(hdc_mem, 0, 0, w as i32, h as i32, Some(hdc_win), 0, 0, SRCCOPY | CAPTUREBLT).as_bool();
            let mut out = Err("failed to draw window contents".to_string());
            if drawn {
                let mut buf = vec![0u8; w * h * 4];
                let mut bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32), // negative: top-down rows
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let lines = GetDIBits(
                    hdc_mem,
                    hbmp,
                    0,
                    h as u32,
                    buf.as_mut_ptr().cast(),
                    &mut bi,
                    DIB_RGB_COLORS,
                );
                if lines == h as i32 {
                    out = Ok((w, h, buf));
                } else {
                    out = Err("GetDIBits failed".into());
                }
            }

            SelectObject(hdc_mem, old);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(Some(hwnd), hdc_win);
            out
        }
    }

    /// BGRA capture buffer -> resized JPEG (aspect ratio preserved).
    pub fn encode_jpeg(w: usize, h: usize, bgra: &[u8], max_width: u32, quality: u8) -> Result<Vec<u8>, String> {
        let mut rgba = vec![0u8; w * h * 4];
        for (dst, src) in rgba.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
            .ok_or("invalid image buffer")?;
        let scaled = if img.width() > max_width {
            let nw = max_width.max(1);
            let nh = (((h as u64) * (nw as u64)) / (w as u64)).max(1) as u32;
            image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .write_image(
                scaled.as_raw(),
                scaled.width(),
                scaled.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| format!("JPEG encode failed: {e}"))?;
        Ok(out)
    }

    pub fn monitors() -> Result<Vec<Value>, String> {
        struct Ctx {
            monitors: Vec<Value>,
        }
        unsafe extern "system" fn mon_cb(hmon: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            let mut info = MONITORINFO {
                cbSize: mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut info).is_ok() {
                let r = info.rcMonitor;
                ctx.monitors.push(json!({
                    "index": ctx.monitors.len(),
                    "width": r.right - r.left,
                    "height": r.bottom - r.top,
                    "x": r.left,
                    "y": r.top,
                    "primary": (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
                }));
            }
            true.into()
        }
        let mut ctx = Ctx { monitors: Vec::new() };
        unsafe {
            EnumDisplayMonitors(
                None,
                None,
                MONITORENUMPROC(Some(mon_cb)),
                LPARAM(&mut ctx as *mut Ctx as isize),
            )
        }
        .map_err(|e| format!("EnumDisplayMonitors failed: {e}"))?;
        Ok(ctx.monitors)
    }

    pub fn windows_with_info() -> Vec<(HWND, String, String)> {
        unsafe { visible_windows() }
            .into_iter()
            .map(|hwnd| {
                let title = unsafe { title_of(hwnd) };
                let process = unsafe { process_of(hwnd) };
                (hwnd, title, process)
            })
            .collect()
    }

    pub fn find_window(title: &str) -> Result<HWND, String> {
        let windows = unsafe { visible_windows() };
        let title_lower = title.to_lowercase();
        let mut partial = None;
        for &hwnd in &windows {
            let t = unsafe { title_of(hwnd) };
            if t == title {
                return Ok(hwnd);
            }
            if partial.is_none() && t.to_lowercase().contains(&title_lower) {
                partial = Some(hwnd);
            }
        }
        partial.ok_or_else(|| format!("no window matching title '{title}'"))
    }

    pub enum Show {
        Minimize,
        Maximize,
        Restore,
    }

    pub fn show(hwnd: HWND, what: Show) -> Result<(), String> {
        let cmd = match what {
            Show::Minimize => SW_MINIMIZE,
            Show::Maximize => SW_MAXIMIZE,
            Show::Restore => SW_RESTORE,
        };
        if unsafe { ShowWindow(hwnd, cmd) }.as_bool() || what == Show::Restore {
            Ok(())
        } else {
            Err("ShowWindow failed (window may be gone)".into())
        }
    }

    pub fn focus_window(hwnd: HWND) -> Result<(), String> {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                ShowWindow(hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(hwnd).as_bool() {
                Ok(())
            } else {
                Err("SetForegroundWindow failed".into())
            }
        }
    }

    pub fn close(hwnd: HWND) -> Result<(), String> {
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default()) }
            .map_err(|e| format!("PostMessage(WM_CLOSE) failed: {e}"))
    }

    pub fn move_window(hwnd: HWND, x: i32, y: i32, size: Option<(i32, i32)>) -> Result<(), String> {
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        let (w, h) = size.unwrap_or((0, 0));
        if size.is_none() {
            flags |= SWP_NOSIZE;
        }
        unsafe { SetWindowPos(hwnd, None, x, y, w, h, flags) }
            .map_err(|e| format!("SetWindowPos failed: {e}"))
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<HWND>);
        if IsWindowVisible(hwnd).as_bool() {
            out.push(hwnd);
        }
        true.into()
    }

    unsafe fn visible_windows() -> Vec<HWND> {
        let mut out: Vec<HWND> = Vec::new();
        let cb = WNDENUMPROC(Some(enum_cb));
        // EnumWindows can only fail in exotic cases; an empty list is a fine fallback.
        let _ = EnumWindows(cb, LPARAM(&mut out as *mut Vec<HWND> as isize));
        out
    }

    unsafe fn title_of(hwnd: HWND) -> String {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let written = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..written.max(0) as usize])
    }

    unsafe fn process_of(hwnd: HWND) -> String {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let name = if QueryFullProcessImageNameW(
            handle,
            0,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok()
        {
            let full = String::from_utf16_lossy(&buf[..size as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or("").to_owned()
        } else {
            String::new()
        };
        let _ = CloseHandle(handle);
        name
    }
}
