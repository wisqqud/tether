// sys tools: wait, notify, sys_info, battery.
// Pure-std implementations; /proc & sysfs on Unix, powershell/wmic on Windows.

use serde_json::{json, Value};

use super::ToolRegistry;

// Cross-platform pure helpers are compiled everywhere (and used by the tests
// on every platform) so their parsing rules stay verifiable off-Windows too.

/// Parse a memory size like "32,768 MB", "32.768 MB" or "7.7 GB" into bytes.
/// `systeminfo` groups digits per the OS locale (comma, dot, space or
/// apostrophe) and reports the unit in the line, so separators are stripped
/// before parsing and the unit decides the scale. In GB the dot can be a real
/// decimal separator ("7.7 GB"); in MB/KB the value is an integer and every
/// dot/comma/space is a digit-group separator.
#[allow(dead_code)]
fn parse_mem_bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    let num_len = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\''))
        .count();
    if num_len == 0 {
        return None;
    }
    let (raw_num, unit) = s.split_at(num_len);
    let unit = unit.trim().to_ascii_uppercase();
    let decimal_dot = unit.starts_with("GB");
    let num: String = raw_num
        .chars()
        .filter(|c| {
            if *c == ',' || c.is_whitespace() || *c == '\'' {
                false
            } else {
                *c != '.' || decimal_dot
            }
        })
        .collect();
    let value: f64 = num.parse().ok()?;
    let mult = if unit.starts_with("GB") {
        1024.0 * 1024.0 * 1024.0
    } else if unit.starts_with("MB") {
        1024.0 * 1024.0
    } else if unit.starts_with("KB") {
        1024.0
    } else {
        1.0
    };
    Some((value * mult) as u64)
}

/// Escape text for embedding inside an XML toast element: the five XML
/// metacharacters, so a title/body cannot inject toast XML nodes.
#[allow(dead_code)]
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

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
        description:
            "Local system info: hostname, os, arch, uptime, cpu_model, mem_total, mem_free",
        schema: json!({ "type": "object", "properties": {} }),
        run: tool_sys_info,
    });
    r.insert(super::Tool {
        name: "battery",
        description:
            "Battery level (percent) and charging status; {'available': false} if no battery",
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

    // Escape title/body for the toast XML (the text is injected into
    // LoadXml; without escaping, `</text><text>` in the body injects nodes),
    // then escape single quotes for the surrounding PowerShell string.
    // CreateToastNotifier must name a registered AppUserModelID or the toast
    // silently fails to show; 'Microsoft.PowerShell' is a valid registered
    // AUMID present wherever PowerShell is.
    let esc = |s: &str| s.replace('\'', "''");
    let ps = format!(
        "$xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
         $xml.LoadXml('<toast><text id=\"1\">{0}</text><text id=\"2\">{1}</text></toast>'); \
         $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Microsoft.PowerShell').Show($toast)",
        esc(&xml_escape(&title)),
        esc(&xml_escape(&body))
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .output()
        .map_err(|e| format!("failed to run powershell: {e}"))?;
    if out.status.success() {
        return Ok(json!({ "sent": true, "method": "toast" }));
    }

    // Fallback: legacy `msg` popup. Command::new runs without a shell, so a
    // literal "%USERNAME%" is never expanded — resolve the session name from
    // the environment inside PowerShell instead.
    let text = format!("{title}\n{body}");
    let esc = |s: &str| s.replace('\'', "''");
    let ps = format!("$t = '{}'; msg $env:USERNAME $t", esc(&text));
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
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

/// Read a KEY=VALUE pair from an os-release-style file. PRETTY_NAME is not
/// always the first line, so every line is scanned and surrounding quotes
/// (both kinds) are stripped.
#[cfg(unix)]
fn os_release_field(content: &str, key: &str) -> Option<String> {
    content
        .lines()
        .filter_map(|l| l.trim().strip_prefix(key).and_then(|v| v.strip_prefix('=')))
        .next()
        .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
}

#[cfg(unix)]
fn tool_sys_info(_args: &Value) -> Result<Value, String> {
    let hostname = read_first_line("/proc/sys/kernel/hostname")
        .or_else(|| read_first_line("/etc/hostname"))
        .unwrap_or_default();

    // /proc/uptime: "<uptime_seconds> <idle>"
    let uptime = read_first_line("/proc/uptime")
        .and_then(|s| {
            s.split_whitespace()
                .next()
                .and_then(|t| t.parse::<f64>().ok())
        })
        .map(|s| s as u64)
        .unwrap_or(0);

    let cpu_model = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| {
                    l.starts_with("model name")
                        || l.starts_with("Model")
                        || l.starts_with("cpu model")
                })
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

    let os = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|content| {
            os_release_field(&content, "PRETTY_NAME")
                .or_else(|| os_release_field(&content, "NAME"))
                .filter(|v| !v.is_empty())
        })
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
struct CimSysInfo {
    cpu_model: String,
    uptime_secs: u64,
}

/// CPU name and uptime from a single PowerShell CIM round-trip. CIM is the
/// primary source because wmic was removed in Windows 11 24H2; LastBootUpTime
/// arrives as a DateTime, so uptime is exact seconds instead of parsing a
/// localized "System Boot Time" string.
#[cfg(windows)]
fn cim_cpu_uptime() -> Option<CimSysInfo> {
    let out = run_ps(
        "$p = Get-CimInstance Win32_Processor | Select-Object -First 1; \
         $os = Get-CimInstance Win32_OperatingSystem; \
         if ($p -and $os) { \"$($p.Name)|$([int64]((Get-Date) - $os.LastBootUpTime).TotalSeconds)\" }",
    )?;
    let (name, uptime) = out.split_once('|')?;
    let uptime_secs = uptime.trim().parse::<u64>().ok()?;
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(CimSysInfo {
        cpu_model: name,
        uptime_secs,
    })
}

/// Run a PowerShell script, returning trimmed stdout on success. None means
/// the launch failed, the script errored or it printed nothing — callers
/// fall back to the next source.
#[cfg(windows)]
fn run_ps(script: &str) -> Option<String> {
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Legacy wmic path, kept as the fallback for systems where PowerShell's CIM
/// provider is unavailable. Returns trimmed stdout on success.
#[cfg(windows)]
fn run_wmic(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("wmic")
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(windows)]
fn wmic_cpu_model() -> Option<String> {
    let text = run_wmic(&["cpu", "get", "name", "/value"])?;
    text.lines()
        .find(|l| l.starts_with("Name="))
        .map(|l| l["Name=".len()..].trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(windows)]
fn tool_sys_info(_args: &Value) -> Result<Value, String> {
    // One systeminfo call covers hostname, os and memory.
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

    // cpu/uptime prefer CIM, then wmic, then the systeminfo output.
    let cim = cim_cpu_uptime();
    let cpu_model = cim
        .as_ref()
        .map(|c| c.cpu_model.clone())
        .or_else(wmic_cpu_model)
        .or_else(|| field("Processor(s)"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());

    Ok(json!({
        "hostname": field("Host Name").unwrap_or_default(),
        "os": field("OS Name").map(|n| match field("OS Version") {
            Some(v) => format!("{n} {v}"),
            None => n,
        }).unwrap_or_default(),
        "arch": field("System Type").unwrap_or_else(|| std::env::consts::ARCH.into()),
        "uptime": cim.as_ref().map(|c| c.uptime_secs).unwrap_or(0),
        "cpu_model": cpu_model,
        "mem_total": field("Total Physical Memory").and_then(|v| parse_mem_bytes(&v)),
        "mem_free": field("Available Physical Memory").and_then(|v| parse_mem_bytes(&v)),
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
    // (2 = on AC/charging, 1 = on battery). CIM first (wmic is removed in
    // Win11 24H2), wmic as the fallback for older systems. No battery or no
    // queryable source is a normal result (available:false), not an error.
    if let Some((level, status)) = cim_battery().or_else(wmic_battery) {
        return Ok(json!({
            "available": true,
            "level": level,
            "charging": status == 2,
        }));
    }
    Ok(json!({ "available": false }))
}

/// (level, BatteryStatus) from PowerShell's CIM provider.
#[cfg(windows)]
fn cim_battery() -> Option<(u64, u64)> {
    let out = run_ps(
        "$b = Get-CimInstance Win32_Battery | Select-Object -First 1; \
         if ($b) { \"$($b.EstimatedChargeRemaining);$($b.BatteryStatus)\" }",
    )?;
    let (level, status) = out.split_once(';')?;
    Some((level.trim().parse().ok()?, status.trim().parse().ok()?))
}

/// (level, BatteryStatus) from legacy wmic.
#[cfg(windows)]
fn wmic_battery() -> Option<(u64, u64)> {
    let text = run_wmic(&[
        "path",
        "Win32_Battery",
        "get",
        "EstimatedChargeRemaining,BatteryStatus",
        "/value",
    ])?;
    let val = |key: &str| -> Option<u64> {
        text.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split('=').nth(1))
            .and_then(|v| v.trim().parse().ok())
    };
    Some((val("EstimatedChargeRemaining")?, val("BatteryStatus")?))
}

#[cfg(not(any(windows, unix)))]
fn tool_battery(_args: &Value) -> Result<Value, String> {
    Ok(json!({ "available": false }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grouped_mb_value() {
        // "32,768 MB" is 32 GiB — the old parser read "32" and scaled as GB.
        assert_eq!(parse_mem_bytes("32,768 MB"), Some(32_768 * 1024 * 1024));
    }

    #[test]
    fn parses_gb_decimal_value() {
        assert_eq!(
            parse_mem_bytes("7.7 GB"),
            Some((7.7 * 1024.0 * 1024.0 * 1024.0) as u64)
        );
    }

    #[test]
    fn parses_dot_and_space_grouping() {
        // Some locales group with dots or spaces, not commas.
        assert_eq!(parse_mem_bytes("32.768 MB"), Some(32_768 * 1024 * 1024));
        assert_eq!(parse_mem_bytes("1 024 MB"), Some(1024 * 1024 * 1024));
    }

    #[test]
    fn garbage_memory_is_none() {
        assert_eq!(parse_mem_bytes("n/a"), None);
        assert_eq!(parse_mem_bytes(""), None);
    }

    #[test]
    fn xml_escape_covers_all_metacharacters() {
        assert_eq!(
            xml_escape("<a & \"b\" 'c'>"),
            "&lt;a &amp; &quot;b&quot; &apos;c&apos;&gt;"
        );
    }

    #[test]
    fn xml_escape_leaves_plain_text() {
        assert_eq!(xml_escape("Build done: 42 files"), "Build done: 42 files");
    }

    #[cfg(unix)]
    #[test]
    fn os_release_scans_every_line() {
        let ubuntu = concat!(
            "NAME=\"Ubuntu\"\n",
            "ID=ubuntu\n",
            "VERSION_ID=\"22.04\"\n",
            "HOME_URL=\"https://www.ubuntu.com/\"\n",
            "PRETTY_NAME=\"Ubuntu 22.04.3 LTS\"\n"
        );
        assert_eq!(
            os_release_field(ubuntu, "PRETTY_NAME").as_deref(),
            Some("Ubuntu 22.04.3 LTS")
        );
        assert_eq!(
            os_release_field(ubuntu, "VERSION_ID").as_deref(),
            Some("22.04")
        );
        assert_eq!(
            os_release_field(ubuntu, "HOME_URL").as_deref(),
            Some("https://www.ubuntu.com/")
        );
        // Keys that are genuinely absent, and prefix collisions ("ID" must
        // not match "ID_LIKE" or "VERSION_ID").
        assert_eq!(os_release_field(ubuntu, "SUPPORT_URL"), None);
        let alpine = "ID=alpine\nID_LIKE=alpinelinux\n";
        assert_eq!(os_release_field(alpine, "ID").as_deref(), Some("alpine"));
        // Single-quoted values and missing keys.
        let debian = "ID=debian\nPRETTY_NAME='Debian GNU/Linux 12'\n";
        assert_eq!(
            os_release_field(debian, "PRETTY_NAME").as_deref(),
            Some("Debian GNU/Linux 12")
        );
        assert_eq!(os_release_field(debian, "PRETTY_NAMEX"), None);
    }
}
