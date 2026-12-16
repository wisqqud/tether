// sys tools: wait, notify, sys_info, battery.
// Pure-std implementations; /proc & sysfs on Unix, powershell/wmic on Windows.

use serde_json::{json, Value};

use super::ToolRegistry;

pub fn register(r: &mut ToolRegistry) {
    r.insert(super::Tool {
        name: "wait",
        description: "Pause for the given number of seconds (0.1..=120) and report how long it actually waited",
        schema: json!({
            "type": "object",
            "properties": {
                "seconds": { "type": "number", "description": "Seconds to wait, 0.1..=120" }
            },
            "required": ["seconds"]
        }),
        run: tool_wait,
    });
    r.insert(super::Tool {
        name: "notify",
        description: "Show a desktop notification with a title and body (toast on Windows, notify-send on Unix)",
        schema: json!({
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "Notification title" },
                "body": { "type": "string", "description": "Notification body" }
            },
            "required": ["title", "body"]
        }),
        run: tool_notify,
    });
    r.insert(super::Tool {
        name: "sys_info",
        description: "Local system info: hostname, os, arch, uptime, cpu_model, mem_total, mem_free",
        schema: json!({ "type": "object", "properties": {} }),
        run: tool_sys_info,
    });
    r.insert(super::Tool {
        name: "battery",
        description: "Battery level (percent) and charging status; {'available': false} if no battery",
        schema: json!({ "type": "object", "properties": {} }),
        run: tool_battery,
    });
}

fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("missing or non-string arg '{key}'"))
}

// --- wait ---

fn tool_wait(args: &Value) -> Result<Value, String> {
    let seconds = args
        .get("seconds")
        .and_then(|v| v.as_f64())
        .ok_or("missing or non-number arg 'seconds'")?;
    if !(0.1..=120.0).contains(&seconds) {
        return Err("'seconds' must be between 0.1 and 120".into());
    }
    let d = std::time::Duration::from_secs_f64(seconds);
    let start = std::time::Instant::now();
    std::thread::sleep(d);
    let waited_ms = start.elapsed().as_millis() as u64;
    Ok(json!({ "waited_ms": waited_ms }))
}

// --- notify ---

#[cfg(windows)]
fn tool_notify(args: &Value) -> Result<Value, String> {
    let title = arg_str(args, "title")?;
    let body = arg_str(args, "body")?;

    // Escape for embedding in a single-quoted PowerShell string.
    let esc = |s: &str| s.replace('\'', "''");
    let ps = format!(
        "$xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
         $xml.LoadXml('<toast><text id=\"1\">{0}</text><text id=\"2\">{1}</text></toast>'); \
         $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Tether').Show($toast)",
        esc(&title),
        esc(&body)
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .output()
        .map_err(|e| format!("failed to run powershell: {e}"))?;
    if out.status.success() {
        return Ok(json!({ "sent": true, "method": "toast" }));
    }

    // Fallback: legacy `msg` popup.
    let text = format!("{title}\n{body}");
    let out = std::process::Command::new("msg")
        .arg("%USERNAME%")
        .arg(&text)
        .output()
        .map_err(|e| format!("toast failed and msg fallback failed to start: {e}"))?;
    if out.status.success() {
        Ok(json!({ "sent": true, "method": "msg" }))
    } else {
        Err(format!(
            "toast failed: {}, msg fallback failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(unix)]
fn tool_notify(args: &Value) -> Result<Value, String> {
    let title = arg_str(args, "title")?;
    let body = arg_str(args, "body")?;

    let have_notify_send = std::process::Command::new("sh")
        .args(["-c", "command -v notify-send"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !have_notify_send {
        return Err("notify-send not found; install libnotify".into());
    }
    let out = std::process::Command::new("notify-send")
        .arg(&title)
        .arg(&body)
        .output()
        .map_err(|e| format!("failed to run notify-send: {e}"))?;
    if out.status.success() {
        Ok(json!({ "sent": true }))
    } else {
        Err(format!(
            "notify-send failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(not(any(windows, unix)))]
fn tool_notify(_args: &Value) -> Result<Value, String> {
    Err("notify is not supported on this platform".into())
}

// --- sys_info ---

#[cfg(unix)]
fn read_first_line(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
}

#[cfg(unix)]
fn tool_sys_info(_args: &Value) -> Result<Value, String> {
    let hostname = read_first_line("/proc/sys/kernel/hostname")
        .or_else(|| read_first_line("/etc/hostname"))
        .unwrap_or_default();

    // /proc/uptime: "<uptime_seconds> <idle>"
    let uptime = read_first_line("/proc/uptime")
        .and_then(|s| s.split_whitespace().next().and_then(|t| t.parse::<f64>().ok()))
        .map(|s| s as u64)
        .unwrap_or(0);

    let cpu_model = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .filter(|l| l.starts_with("model name") || l.starts_with("Model") || l.starts_with("cpu model"))
                .next()
                .and_then(|l| l.split(':').nth(1))
                .map(|v| v.trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into());

    // /proc/meminfo values are in kB.
    let mem_field = |name: &str| -> Option<u64> {
        std::fs::read_to_string("/proc/meminfo").ok().and_then(|s| {
            s.lines()
                .find(|l| l.starts_with(name))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        })
    };

    let os = read_first_line("/etc/os-release")
        .and_then(|l| l.split("PRETTY_NAME=").nth(1).map(|v| v.trim_matches('"').to_string()))
        .unwrap_or_else(|| format!("{} {}", std::env::consts::OS, hostname));

    Ok(json!({
        "hostname": hostname,
        "os": os,
        "arch": std::env::consts::ARCH,
        "uptime": uptime,
        "cpu_model": cpu_model,
        "mem_total": mem_field("MemTotal").unwrap_or(0),
        "mem_free": mem_field("MemFree").unwrap_or(0),
    }))
}

#[cfg(windows)]
fn tool_sys_info(_args: &Value) -> Result<Value, String> {
    // One systeminfo call covers hostname, os, uptime and memory.
    let out = std::process::Command::new("systeminfo")
        .output()
        .map_err(|e| format!("failed to run systeminfo: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let field = |label: &str| -> Option<String> {
        text.lines()
            .find(|l| l.starts_with(label))
            .and_then(|l| l.split(':').nth(1))
            .map(|v| v.trim().to_string())
    };
    let win_mem_gb = |label: &str| -> Option<u64> {
        field(label).and_then(|v| {
            let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            num.parse::<f64>().ok().map(|gb| (gb * 1024.0 * 1024.0) as u64)
        })
    };
    let cpu_model = std::process::Command::new("wmic")
        .args(["cpu", "get", "name", "/value"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.starts_with("Name="))
                .map(|l| l["Name=".len()..].trim().to_string())
        })
        .unwrap_or_else(|| field("Processor(s)").unwrap_or_else(|| "unknown".into()));

    Ok(json!({
        "hostname": field("Host Name").unwrap_or_default(),
        "os": field("OS Name").map(|n| match field("OS Version") {
            Some(v) => format!("{n} {v}"),
            None => n,
        }).unwrap_or_default(),
        "arch": field("System Type").unwrap_or_else(|| std::env::consts::ARCH.into()),
        "uptime": field("System Boot Time"),
        "cpu_model": cpu_model,
        "mem_total": win_mem_gb("Total Physical Memory"),
        "mem_free": win_mem_gb("Available Physical Memory"),
    }))
}

#[cfg(not(any(windows, unix)))]
fn tool_sys_info(_args: &Value) -> Result<Value, String> {
    Err("sys_info is not supported on this platform".into())
}

// --- battery ---

#[cfg(unix)]
fn tool_battery(_args: &Value) -> Result<Value, String> {
    // sysfs exposes one dir per power supply, e.g. BAT0.
    let entries = match std::fs::read_dir("/sys/class/power_supply") {
        Ok(e) => e,
        Err(_) => return Ok(json!({ "available": false })),
    };
    for entry in entries.flatten() {
        let base = entry.path();
        let name = base
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if !name.starts_with("BAT") {
            continue;
        }
        let capacity = std::fs::read_to_string(base.join("capacity"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        let status = std::fs::read_to_string(base.join("status"))
            .ok()
            .map(|s| s.trim().to_string());
        if let (Some(level), Some(status)) = (capacity, status.as_deref()) {
            let charging = status != "Discharging";
            return Ok(json!({
                "available": true,
                "level": level,
                "charging": charging,
                "status": status
            }));
        }
    }
    Ok(json!({ "available": false }))
}

#[cfg(windows)]
fn tool_battery(_args: &Value) -> Result<Value, String> {
    // WMI battery status: EstimatedChargeRemaining (0-100) and BatteryStatus
    // (2 = on AC/charging, 1 = on battery).
    let out = std::process::Command::new("wmic")
        .args(["path", "Win32_Battery", "get", "EstimatedChargeRemaining,BatteryStatus", "/value"])
        .output()
        .map_err(|e| format!("failed to run wmic: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let val = |key: &str| -> Option<u64> {
        text.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split('=').nth(1))
            .and_then(|v| v.trim().parse::<u64>().ok())
    };
    match (val("EstimatedChargeRemaining"), val("BatteryStatus")) {
        (Some(level), Some(status)) => Ok(json!({
            "available": true,
            "level": level,
            "charging": status == 2,
        })),
        _ => Ok(json!({ "available": false })),
    }
}

#[cfg(not(any(windows, unix)))]
fn tool_battery(_args: &Value) -> Result<Value, String> {
    Ok(json!({ "available": false }))
}
