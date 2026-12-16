// Screen capture and window management tools.
// Windows: capture via scrap (DXGI desktop duplication), windows via Win32.

use serde_json::{json, Value};

use crate::tools::{Tool, ToolRegistry};

pub fn register(r: &mut ToolRegistry) {
    // Must run before any window-geometry call; see the doc comment in win.
    #[cfg(windows)]
    win::ensure_per_monitor_dpi_awareness();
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
// Call sites live in cfg(windows) code; on other targets these are
// exercised only by the unit tests.
#[cfg_attr(not(windows), allow(dead_code))]
fn opt_str(args: &Value, key: &str, default: &str) -> Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default.to_owned()),
        Some(v) => v
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("argument '{key}' must be a string")),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn require_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing or non-string argument: {key}"))
}

#[cfg_attr(not(windows), allow(dead_code))]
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

#[cfg_attr(not(windows), allow(dead_code))]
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

#[cfg_attr(not(windows), allow(dead_code))]
fn require_i32(args: &Value, key: &str) -> Result<i32, String> {
    opt_i32(args, key)?.ok_or_else(|| format!("missing or non-integer argument: {key}"))
}

// ---------- tool entry points ----------

#[cfg(windows)]
fn run_screenshot(args: &Value) -> Result<Value, String> {
    let max_width = opt_u32(args, "max_width", 1600)?.max(1);
    let quality = opt_u32(args, "quality", 80)?.clamp(1, 100);
    let monitor = opt_u32(args, "monitor", 0)?;
    let (w, h, rgba) = win::capture_display(monitor as usize)?;
    let (jpeg, out_w, out_h) = encode_jpeg(rgba, w, h, max_width, quality as u8)?;
    Ok(json!({
        "mime": "image/jpeg",
        "data": b64(&jpeg),
        "width": out_w,
        "height": out_h,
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
    let (w, h, rgba) = win::capture_window(hwnd)?;
    let (jpeg, out_w, out_h) = encode_jpeg(rgba, w, h, max_width, quality as u8)?;
    Ok(json!({ "mime": "image/jpeg", "data": b64(&jpeg), "width": out_w, "height": out_h }))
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
    let windows = win::windows_with_info()?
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
        other => {
            return Err(format!(
                "unknown action '{other}': expected minimize|maximize|restore|close"
            ))
        }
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

#[cfg_attr(not(windows), allow(dead_code))]
fn b64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

// ---------- JPEG encoding (pure, platform-independent, unit-tested) ----------

/// Encoded RGBA buffer -> JPEG, downscaled so width <= max_width (aspect
/// ratio preserved). Consumes `rgba` (RgbaImage::from_raw takes ownership)
/// and returns (jpeg_bytes, out_width, out_height) — the dimensions of the
/// ENCODED image, which callers must report instead of the capture size.
#[cfg_attr(not(windows), allow(dead_code))]
fn encode_jpeg(
    rgba: Vec<u8>,
    w: usize,
    h: usize,
    max_width: u32,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32), String> {
    if w == 0 || h == 0 {
        return Err("image has zero size".into());
    }
    let expected = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .ok_or("image too large")?;
    let mut rgba = rgba;
    if rgba.len() < expected {
        return Err("image buffer smaller than the frame size".into());
    }
    // Scrap may hand back a buffer with trailing stride padding; the encoder
    // wants exactly w*h*4 bytes.
    rgba.truncate(expected);
    let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or("invalid image buffer")?;
    let scaled = if img.width() > max_width {
        let nw = max_width.max(1);
        let nh = (((h as u64) * (nw as u64)) / (w as u64)).max(1) as u32;
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let (out_w, out_h) = (scaled.width(), scaled.height());
    // image 0.25's JPEG encoder only accepts 8-bit RGB (no Rgba8); drop the
    // alpha plane after scaling so we convert the smallest buffer possible.
    let mut rgb = Vec::with_capacity((out_w as usize) * (out_h as usize) * 3);
    for px in scaled.pixels() {
        rgb.extend_from_slice(&[px.0[0], px.0[1], px.0[2]]);
    }
    let mut out = Vec::new();
    use image::ImageEncoder as _;
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .write_image(&rgb, out_w, out_h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("JPEG encode failed: {e}"))?;
    Ok((out, out_w, out_h))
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
        assert_eq!(
            require_str(&json!({}), "title").unwrap_err(),
            "missing or non-string argument: title"
        );
        assert_eq!(
            require_str(&json!({"title": "Notepad"}), "title").unwrap(),
            "Notepad"
        );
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
        assert_eq!(
            unavailable::<Value>().unwrap_err(),
            "unavailable on this platform"
        );
    }

    #[test]
    fn encode_jpeg_reports_encoded_dimensions() {
        // 200x100 downscaled to width 50 -> 50x25.
        let (jpeg, w, h) = encode_jpeg(vec![128u8; 200 * 100 * 4], 200, 100, 50, 80).unwrap();
        assert_eq!((w, h), (50, 25));
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (50, 25));

        // No upscale when max_width exceeds the capture width.
        let (_, w, h) = encode_jpeg(vec![0u8; 200 * 100 * 4], 200, 100, 400, 80).unwrap();
        assert_eq!((w, h), (200, 100));
    }

    #[test]
    fn encode_jpeg_rejects_short_buffer() {
        let rgba = vec![0u8; 10 * 10 * 4 - 1];
        assert!(encode_jpeg(rgba, 10, 10, 100, 80).is_err());
    }
}

// ---------- Windows implementation ----------

#[cfg(windows)]
mod win {
    use std::mem;

    use serde_json::{json, Value};
    use windows::core::PWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Foundation::{CloseHandle, BOOL, LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
        EnumDisplayMonitors, GetDIBits, GetMonitorInfoW, GetWindowDC, ReleaseDC, SelectObject,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
        HMONITOR, MONITORENUMPROC, MONITORINFO, MONITORINFOEXW, SRCCOPY,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindow, IsWindowVisible, PostMessageW, SetForegroundWindow, SetWindowPos,
        ShowWindow, MONITORINFOF_PRIMARY, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE,
        SW_MINIMIZE, SW_RESTORE, WM_CLOSE, WNDENUMPROC,
    };

    use scrap::dxgi::{Capturer as DxgiCapturer, Displays as DxgiDisplays};

    const CAPTURE_RETRIES: usize = 30;
    const CAPTURE_FRAME_TIMEOUT_MS: u32 = 100;

    // The `windows` crate gates SetProcessDpiAwarenessContext behind the
    // Win32_UI_HiDpi feature and PrintWindow behind Win32_Storage_Xps; link
    // both directly so the shared Cargo.toml does not need new feature
    // flags while seven coders work in parallel.
    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(value: *mut std::ffi::c_void) -> i32;
        fn PrintWindow(hwnd: HWND, hdc: HDC, nflags: u32) -> i32;
    }

    /// PrintWindow flag: include DirectComposition (hardware-accelerated)
    /// content. Value from the Win32 headers (PW_RENDERFULLCONTENT).
    const PRINTWINDOW_RENDERFULLCONTENT: u32 = 0x0000_0002;

    /// Set per-monitor-v2 DPI awareness, once, before any window geometry is
    /// queried. Without it GetWindowRect/PrintWindow/SetWindowPos silently
    /// work in virtualized (scaled) coordinates on scaled displays, so
    /// window captures and moves land on the wrong pixels.
    ///
    /// The return value is deliberately ignored: the call fails benignly
    /// (ERROR_ACCESS_DENIED) when a DPI context is already set, e.g. by the
    /// host process or a manifest.
    pub fn ensure_per_monitor_dpi_awareness() {
        // Documented pseudo-handle DPI_AWARENESS_CONTEXT(-4).
        let per_monitor_v2 = -4isize as *mut std::ffi::c_void;
        unsafe { SetProcessDpiAwarenessContext(per_monitor_v2) };
    }

    /// One monitor as reported by GDI. `device` is the GDI device name
    /// ("\\.\DISPLAY1"), the same string DXGI reports for its output, used
    /// to match this monitor to a capturable DXGI display.
    struct MonitorGeom {
        device: String,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        primary: bool,
    }

    /// THE single enumeration source for monitor indexing: both `monitors()`
    /// (screen_info) and `capture_display` (screenshot) resolve their monitor
    /// index through this list, so their ordering can never diverge.
    fn gdi_monitors() -> Result<Vec<MonitorGeom>, String> {
        struct Ctx {
            monitors: Vec<MonitorGeom>,
        }
        unsafe extern "system" fn mon_cb(
            hmon: HMONITOR,
            _: HDC,
            _: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            let mut info = MONITORINFOEXW {
                monitorInfo: MONITORINFO {
                    cbSize: mem::size_of::<MONITORINFOEXW>() as u32,
                    ..Default::default()
                },
                szDevice: [0; 32],
            };
            if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool()
            {
                let r = info.monitorInfo.rcMonitor;
                let device = String::from_utf16_lossy(&info.szDevice);
                let device = device.split('\0').next().unwrap_or("").to_owned();
                ctx.monitors.push(MonitorGeom {
                    device,
                    x: r.left,
                    y: r.top,
                    w: r.right - r.left,
                    h: r.bottom - r.top,
                    primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
                });
            }
            true.into()
        }
        let mut ctx = Ctx {
            monitors: Vec::new(),
        };
        unsafe {
            // hdc = NULL (HDC::default()): enumerate every monitor on the
            // virtual desktop. Returns BOOL; .ok() carries GetLastError.
            EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(mon_cb),
                LPARAM(&mut ctx as *mut Ctx as isize),
            )
        }
        .ok()
        .map_err(|e| format!("EnumDisplayMonitors failed: {e}"))?;
        Ok(ctx.monitors)
    }

    /// Captures a monitor as (width, height, RGBA pixels). The monitor index
    /// refers to the same list `monitors()` returns.
    pub fn capture_display(index: usize) -> Result<(usize, usize, Vec<u8>), String> {
        let monitors = gdi_monitors()?;
        if monitors.is_empty() {
            return Err("no displays found".into());
        }
        let mon = monitors.get(index).ok_or_else(|| {
            format!(
                "monitor {index} not found ({} monitor(s), valid indexes 0..={})",
                monitors.len(),
                monitors.len() - 1
            )
        })?;

        // scrap enumerates outputs per DXGI adapter with no GDI ordering
        // guarantee, so match the selected monitor by device name instead of
        // relying on any incidental order.
        let mut displays =
            DxgiDisplays::new().map_err(|e| format!("cannot enumerate displays: {e}"))?;
        let display = displays
            .find(|d| String::from_utf16_lossy(d.name()).eq_ignore_ascii_case(&mon.device))
            .ok_or_else(|| {
                format!(
                    "monitor {index} ('{}') was not exposed by DXGI; screen capture cannot target it",
                    mon.device
                )
            })?;
        let (w, h) = (display.width() as usize, display.height() as usize);
        if w == 0 || h == 0 {
            return Err("display reported zero size".into());
        }
        let mut capturer =
            DxgiCapturer::new(&display).map_err(|e| format!("cannot start screen capture: {e}"))?;
        // WouldBlock means 'no frame within the timeout', which is normal
        // while the duplication warms up or the desktop image is unchanged.
        // It is NOT evidence of a locked screen; give slow machines a full
        // 3 s of retries before giving up. A hard error is reported at once.
        for _ in 0..CAPTURE_RETRIES {
            match capturer.frame(CAPTURE_FRAME_TIMEOUT_MS) {
                Ok(frame) => {
                    if frame.len() < w * h * 4 {
                        return Err("capture buffer smaller than the display size".into());
                    }
                    // Convert straight out of the capturer's buffer into the
                    // RGBA destination; no intermediate copy of the full frame.
                    let mut rgba = vec![0u8; w * h * 4];
                    for (dst, src) in rgba
                        .chunks_exact_mut(4)
                        .zip(frame[..w * h * 4].chunks_exact(4))
                    {
                        dst[0] = src[2];
                        dst[1] = src[1];
                        dst[2] = src[0];
                        dst[3] = src[3];
                    }
                    return Ok((w, h, rgba));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(format!("screen capture failed: {e}")),
            }
        }
        Err(format!(
            "screen capture: no frame yet after {} x {} ms (desktop duplication would not produce a frame); \
             the screen is most likely locked or the desktop idle - retry after unlocking",
            CAPTURE_RETRIES, CAPTURE_FRAME_TIMEOUT_MS
        ))
    }

    /// Captures a window as (width, height, RGBA pixels).
    pub fn capture_window(hwnd: HWND) -> Result<(usize, usize, Vec<u8>), String> {
        unsafe {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).map_err(|e| format!("GetWindowRect failed: {e}"))?;
            let w = (rect.right - rect.left).max(0) as usize;
            let h = (rect.bottom - rect.top).max(0) as usize;
            if w == 0 || h == 0 {
                return Err("window has zero size".into());
            }
            let hdc_win = GetWindowDC(hwnd);
            if hdc_win.is_invalid() {
                return Err("GetWindowDC failed".into());
            }
            let hdc_mem = CreateCompatibleDC(hdc_win);
            if hdc_mem.is_invalid() {
                let err = windows::core::Error::from_win32();
                ReleaseDC(hwnd, hdc_win);
                return Err(format!("CreateCompatibleDC failed: {err}"));
            }
            let hbmp: HBITMAP = CreateCompatibleBitmap(hdc_win, w as i32, h as i32);
            if hbmp.is_invalid() {
                let err = windows::core::Error::from_win32();
                let _ = DeleteDC(hdc_mem);
                ReleaseDC(hwnd, hdc_win);
                return Err(format!("CreateCompatibleBitmap failed: {err}"));
            }
            let hbmp_obj: HGDIOBJ = hbmp.into();
            let old = SelectObject(hdc_mem, hbmp_obj);

            // PrintWindow handles occluded windows; PW_RENDERFULLCONTENT also
            // works for hardware-accelerated (DirectComposition) windows.
            // Fall back to a plain BitBlt of the window DC.
            let drawn = PrintWindow(hwnd, hdc_mem, PRINTWINDOW_RENDERFULLCONTENT) != 0
                || BitBlt(
                    hdc_mem,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    hdc_win,
                    0,
                    0,
                    SRCCOPY | CAPTUREBLT,
                )
                .is_ok();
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
                    Some(buf.as_mut_ptr().cast()),
                    &mut bi,
                    DIB_RGB_COLORS,
                );
                if lines == h as i32 {
                    // GetDIBits yields BGRA; convert in place so every capture
                    // function returns the same RGBA layout.
                    for px in buf.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                    out = Ok((w, h, buf));
                } else {
                    out = Err("GetDIBits failed".into());
                }
            }

            SelectObject(hdc_mem, old);
            let _ = DeleteObject(hbmp_obj);
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(hwnd, hdc_win);
            out
        }
    }

    pub fn monitors() -> Result<Vec<Value>, String> {
        let list = gdi_monitors()?;
        if list.is_empty() {
            return Err("no displays found".into());
        }
        Ok(list
            .into_iter()
            .enumerate()
            .map(|(index, m)| {
                json!({
                    "index": index,
                    "width": m.w,
                    "height": m.h,
                    "x": m.x,
                    "y": m.y,
                    "primary": m.primary,
                })
            })
            .collect())
    }

    pub fn windows_with_info() -> Result<Vec<(HWND, String, String)>, String> {
        Ok(unsafe { visible_windows() }?
            .into_iter()
            .map(|hwnd| {
                let title = unsafe { title_of(hwnd) };
                let process = unsafe { process_of(hwnd) };
                (hwnd, title, process)
            })
            .collect())
    }

    pub fn find_window(title: &str) -> Result<HWND, String> {
        let windows = unsafe { visible_windows() }?;
        let title_lower = title.to_lowercase();
        let mut partials: Vec<(HWND, String)> = Vec::new();
        for &hwnd in &windows {
            let t = unsafe { title_of(hwnd) };
            if t == title {
                // An exact match always wins, however many partials exist.
                return Ok(hwnd);
            }
            if t.to_lowercase().contains(&title_lower) {
                partials.push((hwnd, t));
            }
        }
        match partials.len() {
            0 => Err(format!("no window matching title '{title}'")),
            1 => Ok(partials.remove(0).0),
            _ => {
                let list = partials
                    .iter()
                    .map(|(_, t)| format!("'{t}'"))
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(format!(
                    "ambiguous title '{title}': {} partial matches ({list}); pass the full window title",
                    partials.len()
                ))
            }
        }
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
        // ShowWindow's return value is the window's PREVIOUS visibility, not
        // a success flag: false is normal for an already-hidden window. Only
        // the window disappearing afterwards is an error.
        let _ = unsafe { ShowWindow(hwnd, cmd) };
        if unsafe { IsWindow(hwnd) }.as_bool() {
            Ok(())
        } else {
            Err("window is gone after ShowWindow".into())
        }
    }

    pub fn focus_window(hwnd: HWND) -> Result<(), String> {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(hwnd).as_bool() {
                Ok(())
            } else {
                Err("SetForegroundWindow failed".into())
            }
        }
    }

    pub fn close(hwnd: HWND) -> Result<(), String> {
        unsafe { PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|e| format!("PostMessage(WM_CLOSE) failed: {e}"))
    }

    pub fn move_window(hwnd: HWND, x: i32, y: i32, size: Option<(i32, i32)>) -> Result<(), String> {
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        let (w, h) = size.unwrap_or((0, 0));
        if size.is_none() {
            flags |= SWP_NOSIZE;
        }
        // SWP_NOZORDER makes the insert-after handle irrelevant; pass NULL.
        unsafe { SetWindowPos(hwnd, HWND::default(), x, y, w, h, flags) }
            .map_err(|e| format!("SetWindowPos failed: {e}"))
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<HWND>);
        if IsWindowVisible(hwnd).as_bool() {
            out.push(hwnd);
        }
        true.into()
    }

    unsafe fn visible_windows() -> Result<Vec<HWND>, String> {
        let mut out: Vec<HWND> = Vec::new();
        let cb: WNDENUMPROC = Some(enum_cb);
        unsafe { EnumWindows(cb, LPARAM(&mut out as *mut Vec<HWND> as isize)) }
            .map_err(|e| format!("EnumWindows failed: {e}"))?;
        Ok(out)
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
            PROCESS_NAME_FORMAT(0),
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
