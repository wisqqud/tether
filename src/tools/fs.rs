// Filesystem tools: read, write, edit, glob, grep and list directories.
// All path handling goes through std::path, so both `/` and `\` work on Windows.

use crate::tools::{Tool, ToolRegistry};
use encoding_rs::WINDOWS_1251;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_WRITE_CHARS: usize = 2_000_000;
/// Files larger than this are skipped by grep_files.
const GREP_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// A NUL byte in the first 8 KiB marks a file as binary.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

pub fn register(r: &mut ToolRegistry) {
    r.insert(Tool {
        name: "read_file",
        description: "Read a text file. UTF-8 is assumed; if the bytes are not valid UTF-8 the file is decoded as cp1251. Returns content, start_line, end_line, total_lines and truncated.",
        schema: json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path" },
                "start_line": { "type": "integer", "minimum": 1, "description": "1-based first line to return (default 1)" },
                "max_chars": { "type": "integer", "minimum": 1, "description": "Maximum characters of returned content (default 40000)" }
            },
            "required": ["path"]
        }),
        run: tool_read_file,
    });

    r.insert(Tool {
        name: "write_file",
        description: "Write text to a file (UTF-8). Creates parent directories by default; append=true adds to the end. Refuses content larger than 2,000,000 characters.",
        schema: json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path" },
                "content": { "type": "string", "description": "Text to write" },
                "append": { "type": "boolean", "description": "Append instead of overwrite (default false)" },
                "create_dirs": { "type": "boolean", "description": "Create missing parent directories (default true)" }
            },
            "required": ["path", "content"]
        }),
        run: tool_write_file,
    });

    r.insert(Tool {
        name: "edit_file",
        description: "Replace old_string with new_string in a file. old_string must occur exactly once, otherwise the call fails with the number of occurrences found.",
        schema: json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path" },
                "old_string": { "type": "string", "description": "Exact text to replace; must be unique in the file" },
                "new_string": { "type": "string", "description": "Replacement text" }
            },
            "required": ["path", "old_string", "new_string"]
        }),
        run: tool_edit_file,
    });

    r.insert(Tool {
        name: "glob_files",
        description: "Find paths by glob pattern (supports **). Patterns use `/` or `\\` on Windows.",
        schema: json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Glob pattern, e.g. src/**/*.rs" },
                "root": { "type": "string", "description": "Directory the pattern is relative to (default '.')" },
                "max_results": { "type": "integer", "minimum": 1, "description": "Maximum number of paths to return (default 500)" }
            },
            "required": ["pattern"]
        }),
        run: tool_glob_files,
    });

    r.insert(Tool {
        name: "grep_files",
        description: "Search text files line by line. Pattern is a regex by default (regex=false for literal). Skips files over 10 MB and binary files (NUL byte in the first 8 KiB).",
        schema: json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Regex or literal text to search for" },
                "root": { "type": "string", "description": "Directory to search (default '.')" },
                "file_glob": { "type": "string", "description": "Glob restricting which files are searched (default '**/*')" },
                "regex": { "type": "boolean", "description": "Treat pattern as a regex (default true)" },
                "ignore_case": { "type": "boolean", "description": "Case-insensitive matching (default false)" },
                "context_lines": { "type": "integer", "minimum": 0, "description": "Lines of context around each match (default 0)" },
                "max_results": { "type": "integer", "minimum": 1, "description": "Maximum number of matches to return (default 200)" }
            },
            "required": ["pattern"]
        }),
        run: tool_grep_files,
    });

    r.insert(Tool {
        name: "list_dir",
        description: "List a directory: name, size in bytes, is_dir and modification time (ISO 8601 UTC) for each entry, sorted by name.",
        schema: json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Directory path (default '.')" }
            }
        }),
        run: tool_list_dir,
    });
}

// --- arg helpers -----------------------------------------------------------

fn get_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing or non-string argument: {key}"))
}

fn get_str_or(args: &Value, key: &str, default: &str) -> String {
    args.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
}

fn get_u64_or(args: &Value, key: &str, default: u64) -> Result<u64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_u64().ok_or_else(|| format!("argument {key} must be a non-negative integer")),
    }
}

fn get_bool_or(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| format!("argument {key} must be a boolean")),
    }
}

// --- shared helpers --------------------------------------------------------

/// Decode bytes as UTF-8, falling back to cp1251 (lossless in that direction).
fn decode_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => WINDOWS_1251.decode(bytes).0.into_owned(),
    }
}

fn io_err(what: &str, path: &Path, e: std::io::Error) -> String {
    format!("{what} {}: {e}", path.display())
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Format a SystemTime as ISO 8601 UTC ("YYYY-MM-DDTHH:MM:SSZ").
/// Times before the epoch are clamped to it (fs timestamps that old do not occur in practice).
fn iso8601(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

// --- tools -----------------------------------------------------------------

fn tool_read_file(args: &Value) -> Result<Value, String> {
    let path = get_str(args, "path")?;
    let start_line = get_u64_or(args, "start_line", 1)?;
    let max_chars = get_u64_or(args, "max_chars", 40_000)?;
    if start_line < 1 {
        return Err("start_line must be >= 1".into());
    }
    if max_chars < 1 {
        return Err("max_chars must be >= 1".into());
    }
    let p = PathBuf::from(&path);
    let bytes = fs::read(&p).map_err(|e| io_err("read", &p, e))?;
    let text = decode_text(&bytes);

    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len() as u64;
    let start_idx = ((start_line - 1) as usize).min(lines.len());

    let mut content = String::new();
    let mut used = 0usize;
    let mut end_line = start_line - 1;
    let mut truncated = false;
    for (i, line) in lines[start_idx..].iter().enumerate() {
        let line_no = start_idx as u64 + i as u64 + 1;
        let sep = if content.is_empty() { 0 } else { 1 };
        let line_chars = line.chars().count();
        if used + sep + line_chars <= max_chars as usize {
            if sep == 1 {
                content.push('\n');
            }
            content.push_str(line);
            used += sep + line_chars;
            end_line = line_no;
        } else {
            // used+sep can already equal max_chars; saturate instead of underflowing
            let budget = (max_chars as usize).saturating_sub(used + sep);
            if budget > 0 {
                if sep == 1 {
                    content.push('\n');
                }
                content.extend(line.chars().take(budget));
                end_line = line_no;
            }
            truncated = true;
            break;
        }
    }

    Ok(json!({
        "content": content,
        "start_line": start_line,
        "end_line": end_line,
        "total_lines": total_lines,
        "truncated": truncated,
    }))
}

fn tool_write_file(args: &Value) -> Result<Value, String> {
    let path = get_str(args, "path")?;
    let content = get_str(args, "content")?;
    let append = get_bool_or(args, "append", false)?;
    let create_dirs = get_bool_or(args, "create_dirs", true)?;

    let char_count = content.chars().count();
    if char_count > MAX_WRITE_CHARS {
        return Err(format!(
            "content too large: {char_count} chars (limit {MAX_WRITE_CHARS})"
        ));
    }

    let p = PathBuf::from(&path);
    if create_dirs {
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| io_err("create dirs in", &p, e))?;
            }
        }
    }

    let bytes = content.into_bytes();
    if append {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .map_err(|e| io_err("open for append", &p, e))?;
        f.write_all(&bytes).map_err(|e| io_err("write", &p, e))?;
    } else {
        fs::write(&p, &bytes).map_err(|e| io_err("write", &p, e))?;
    }

    Ok(json!({
        "path": path,
        "bytes_written": bytes.len(),
        "chars_written": char_count,
        "append": append,
    }))
}

fn tool_edit_file(args: &Value) -> Result<Value, String> {
    let path = get_str(args, "path")?;
    let old_string = get_str(args, "old_string")?;
    let new_string = get_str(args, "new_string")?;
    if old_string.is_empty() {
        return Err("old_string must not be empty".into());
    }

    let p = PathBuf::from(&path);
    let bytes = fs::read(&p).map_err(|e| io_err("read", &p, e))?;

    // UTF-8 first; cp1251 files are decoded and re-encoded losslessly,
    // so editing never changes the file's encoding.
    let (text, is_cp1251) = match std::str::from_utf8(&bytes) {
        Ok(s) => (s.to_string(), false),
        Err(_) => {
            let (decoded, _, had_errors) = WINDOWS_1251.decode(&bytes);
            if had_errors {
                return Err(format!("{}: not valid UTF-8 or cp1251", path));
            }
            (decoded.into_owned(), true)
        }
    };

    let count = text.matches(old_string.as_str()).count();
    if count != 1 {
        return Err(format!(
            "old_string must occur exactly once, found {count} occurrence(s) in {path}"
        ));
    }

    let updated = text.replacen(old_string.as_str(), &new_string, 1);
    let out_bytes = if is_cp1251 {
        let (encoded, _, had_errors) = WINDOWS_1251.encode(&updated);
        if had_errors {
            return Err("new_string contains characters not representable in cp1251".into());
        }
        encoded.into_owned()
    } else {
        updated.into_bytes()
    };

    fs::write(&p, &out_bytes).map_err(|e| io_err("write", &p, e))?;
    Ok(json!({
        "path": path,
        "replaced": 1,
        "bytes_written": out_bytes.len(),
    }))
}

fn tool_glob_files(args: &Value) -> Result<Value, String> {
    let pattern = get_str(args, "pattern")?;
    let root = get_str_or(args, "root", ".");
    let max_results = get_u64_or(args, "max_results", 500)? as usize;
    if max_results < 1 {
        return Err("max_results must be >= 1".into());
    }

    let full = Path::new(&root).join(&pattern);
    let full_str = full.to_str().ok_or_else(|| "pattern is not valid UTF-8".to_string())?;
    let entries = glob::glob(full_str).map_err(|e| format!("invalid glob pattern: {e}"))?;

    let mut files = Vec::new();
    let mut truncated = false;
    for entry in entries {
        // A single unreadable path should not fail the whole listing.
        if let Ok(p) = entry {
            if files.len() >= max_results {
                truncated = true;
                break;
            }
            files.push(p.display().to_string());
        }
    }

    Ok(json!({
        "pattern": pattern,
        "root": root,
        "files": files,
        "count": files.len(),
        "truncated": truncated,
    }))
}

fn tool_grep_files(args: &Value) -> Result<Value, String> {
    let pattern = get_str(args, "pattern")?;
    let root = get_str_or(args, "root", ".");
    let file_glob = get_str_or(args, "file_glob", "**/*");
    let regex_mode = get_bool_or(args, "regex", true)?;
    let ignore_case = get_bool_or(args, "ignore_case", false)?;
    let context_lines = get_u64_or(args, "context_lines", 0)? as usize;
    let max_results = get_u64_or(args, "max_results", 200)? as usize;
    if max_results < 1 {
        return Err("max_results must be >= 1".into());
    }

    let source = if regex_mode { pattern.clone() } else { regex::escape(&pattern) };
    let re = regex::RegexBuilder::new(&source)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|e| format!("invalid regex: {e}"))?;

    let full = Path::new(&root).join(&file_glob);
    let full_str = full.to_str().ok_or_else(|| "file_glob is not valid UTF-8".to_string())?;
    let entries = glob::glob(full_str).map_err(|e| format!("invalid file_glob: {e}"))?;

    let mut matches = Vec::new();
    let mut files_searched = 0u64;
    let mut files_skipped = 0u64;
    let mut truncated = false;
    'outer: for entry in entries {
        let p = match entry {
            Ok(p) => p,
            Err(_) => continue, // unreadable path, not a search failure
        };
        if !p.is_file() {
            continue;
        }
        let meta = match fs::metadata(&p) {
            Ok(m) => m,
            Err(_) => {
                files_skipped += 1;
                continue;
            }
        };
        if meta.len() > GREP_MAX_FILE_BYTES {
            files_skipped += 1;
            continue;
        }
        let bytes = match fs::read(&p) {
            Ok(b) => b,
            Err(_) => {
                files_skipped += 1;
                continue;
            }
        };
        let sniff = BINARY_SNIFF_BYTES.min(bytes.len());
        if bytes[..sniff].contains(&0) {
            files_skipped += 1;
            continue;
        }
        let text = decode_text(&bytes);
        files_searched += 1;

        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !re.is_match(line) {
                continue;
            }
            if matches.len() >= max_results {
                truncated = true;
                break 'outer;
            }
            let ctx_start = i.saturating_sub(context_lines);
            let ctx_end = (i + context_lines).min(lines.len() - 1);
            let context: Vec<Value> = (ctx_start..=ctx_end)
                .filter(|&j| j != i)
                .map(|j| json!({ "line_number": j as u64 + 1, "line": lines[j] }))
                .collect();
            matches.push(json!({
                "file": p.display().to_string(),
                "line_number": i as u64 + 1,
                "line": line,
                "context": context,
            }));
        }
    }

    Ok(json!({
        "pattern": pattern,
        "root": root,
        "file_glob": file_glob,
        "regex": regex_mode,
        "ignore_case": ignore_case,
        "matches": matches,
        "count": matches.len(),
        "files_searched": files_searched,
        "files_skipped": files_skipped,
        "truncated": truncated,
    }))
}

fn tool_list_dir(args: &Value) -> Result<Value, String> {
    let path = get_str_or(args, "path", ".");
    let p = PathBuf::from(&path);
    let rd = fs::read_dir(&p).map_err(|e| io_err("list", &p, e))?;

    let mut entries: Vec<(String, Option<u64>, bool, Option<String>)> = Vec::new();
    for entry in rd {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => return Err(io_err("list", &p, e)),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        // Metadata can fail on broken links/junctions: report the entry with nulls.
        let (size, is_dir, modified) = match entry.metadata() {
            Ok(md) => (Some(md.len()), md.is_dir(), md.modified().ok().map(iso8601)),
            Err(_) => (None, entry.path().is_dir(), None),
        };
        entries.push((name, size, is_dir, modified));
    }
    entries.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));

    let items: Vec<Value> = entries
        .into_iter()
        .map(|(name, size, is_dir, modified)| {
            json!({ "name": name, "size": size, "is_dir": is_dir, "modified": modified })
        })
        .collect();
    let count = items.len();

    Ok(json!({
        "path": path,
        "entries": items,
        "count": count,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("tether-fs-test-{}-{}", tag, std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }

        fn path(&self, name: &str) -> String {
            self.0.join(name).display().to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn write_then_read_roundtrip() {
        let td = TempDir::new("rw");
        let path = td.path("nested/dir/file.txt");
        let out = tool_write_file(&json!({ "path": path, "content": "alpha\nbeta\ngamma" })).unwrap();
        assert_eq!(out["bytes_written"], 16);

        let out = tool_read_file(&json!({ "path": path })).unwrap();
        assert_eq!(out["content"], "alpha\nbeta\ngamma");
        assert_eq!(out["start_line"], 1);
        assert_eq!(out["end_line"], 3);
        assert_eq!(out["total_lines"], 3);
        assert_eq!(out["truncated"], false);
    }

    #[test]
    fn read_file_line_window_and_truncation() {
        let td = TempDir::new("win");
        let path = td.path("lines.txt");
        fs::write(&path, "l1\nl2\nl3\nl4\nl5").unwrap();

        let out = tool_read_file(&json!({ "path": path, "start_line": 2 })).unwrap();
        assert_eq!(out["content"], "l2\nl3\nl4\nl5");
        assert_eq!(out["start_line"], 2);
        assert_eq!(out["end_line"], 5);
        assert_eq!(out["total_lines"], 5);
        assert_eq!(out["truncated"], false);

        // max_chars cuts mid-window -> truncated=true
        let out = tool_read_file(&json!({ "path": path, "start_line": 1, "max_chars": 5 })).unwrap();
        assert_eq!(out["content"], "l1\nl2");
        assert_eq!(out["end_line"], 2);
        assert_eq!(out["truncated"], true);

        // start beyond the end -> empty, not truncated
        let out = tool_read_file(&json!({ "path": path, "start_line": 10 })).unwrap();
        assert_eq!(out["content"], "");
        assert_eq!(out["truncated"], false);
    }

    #[test]
    fn read_file_cp1251_fallback() {
        let td = TempDir::new("cp1251");
        let path = td.path("win1251.txt");
        // "Привет\r\nмир" in cp1251
        fs::write(&path, b"\xcf\xf0\xe8\xe2\xe5\xf2\r\n\xec\xe8\xf0").unwrap();

        let out = tool_read_file(&json!({ "path": path })).unwrap();
        assert_eq!(out["content"], "Привет\nмир");
        assert_eq!(out["total_lines"], 2);
    }

    #[test]
    fn write_append_and_limit() {
        let td = TempDir::new("append");
        let path = td.path("log.txt");
        tool_write_file(&json!({ "path": path, "content": "one" })).unwrap();
        tool_write_file(&json!({ "path": path, "content": "two", "append": true })).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "onetwo");

        let big = "x".repeat(MAX_WRITE_CHARS + 1);
        let err = tool_write_file(&json!({ "path": path, "content": big })).unwrap_err();
        assert!(err.contains("content too large"), "got: {err}");
    }

    #[test]
    fn edit_file_occurrence_rules() {
        let td = TempDir::new("edit");
        let path = td.path("code.txt");
        fs::write(&path, "aaa bbb aaa").unwrap();

        // two occurrences -> Err mentioning the count
        let err = tool_edit_file(&json!({ "path": path, "old_string": "aaa", "new_string": "z" })).unwrap_err();
        assert!(err.contains("2 occurrence"), "got: {err}");
        // zero occurrences -> Err mentioning the count
        let err = tool_edit_file(&json!({ "path": path, "old_string": "zzz", "new_string": "z" })).unwrap_err();
        assert!(err.contains("0 occurrence"), "got: {err}");

        // unique occurrence -> replaced
        tool_edit_file(&json!({ "path": path, "old_string": "bbb", "new_string": "ccc" })).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "aaa ccc aaa");
    }

    #[test]
    fn edit_file_cp1251_roundtrip() {
        let td = TempDir::new("edit1251");
        let path = td.path("win.txt");
        // "Привет мир" in cp1251
        fs::write(&path, b"\xcf\xf0\xe8\xe2\xe5\xf2 \xec\xe8\xf0").unwrap();

        tool_edit_file(&json!({ "path": path, "old_string": "мир", "new_string": "друг" })).unwrap();
        let bytes = fs::read(&path).unwrap();
        // "Привет друг" in cp1251
        assert_eq!(bytes, b"\xcf\xf0\xe8\xe2\xe5\xf2 \xe4\xf0\xf3\xe3");
    }

    #[test]
    fn glob_files_finds_and_limits() {
        let td = TempDir::new("glob");
        fs::write(td.0.join("a.rs"), "").unwrap();
        fs::create_dir_all(td.0.join("sub")).unwrap();
        fs::write(td.0.join("sub/b.rs"), "").unwrap();
        fs::write(td.0.join("sub/c.txt"), "").unwrap();

        let out = tool_glob_files(&json!({ "pattern": "**/*.rs", "root": td.0.display().to_string() })).unwrap();
        assert_eq!(out["count"], 2);
        assert_eq!(out["truncated"], false);

        let out = tool_glob_files(&json!({ "pattern": "**/*.rs", "root": td.0.display().to_string(), "max_results": 1 })).unwrap();
        assert_eq!(out["count"], 1);
        assert_eq!(out["truncated"], true);
    }

    #[test]
    fn grep_files_matches_context_and_skips_binary() {
        let td = TempDir::new("grep");
        let path = td.path("hay.txt");
        fs::write(&path, "one\nneedle here\nthree\nfour needle\nfive").unwrap();
        fs::write(td.0.join("bin.dat"), b"ok\x00binary").unwrap();
        fs::write(td.0.join("skip.rs"), "nothing relevant").unwrap();

        let out = tool_grep_files(&json!({
            "pattern": "needle",
            "root": td.0.display().to_string(),
            "file_glob": "**/*.txt",
            "context_lines": 1,
        }))
        .unwrap();
        assert_eq!(out["count"], 2);
        assert_eq!(out["files_searched"], 1);
        let m = &out["matches"][0];
        assert_eq!(m["line_number"], 2);
        assert_eq!(m["context"][0]["line_number"], 1);

        // case-insensitive + literal (regex=false so the dot is not a wildcard)
        let out = tool_grep_files(&json!({
            "pattern": "NEEDLE HERE",
            "root": td.0.display().to_string(),
            "ignore_case": true,
            "regex": false,
        }))
        .unwrap();
        assert_eq!(out["count"], 1);

        // binary file is skipped, not matched
        let out = tool_grep_files(&json!({
            "pattern": "binary",
            "root": td.0.display().to_string(),
            "file_glob": "**/*.dat",
        }))
        .unwrap();
        assert_eq!(out["count"], 0);
        assert_eq!(out["files_skipped"], 1);
    }

    #[test]
    fn list_dir_entries() {
        let td = TempDir::new("ls");
        fs::create_dir_all(td.0.join("subdir")).unwrap();
        fs::write(td.0.join("file.txt"), "hello").unwrap();

        let out = tool_list_dir(&json!({ "path": td.0.display().to_string() })).unwrap();
        assert_eq!(out["count"], 2);
        let entries = out["entries"].as_array().unwrap();
        let file = entries.iter().find(|e| e["name"] == "file.txt").unwrap();
        assert_eq!(file["size"], 5);
        assert_eq!(file["is_dir"], false);
        let modified = file["modified"].as_str().unwrap();
        assert_eq!(modified.len(), 20);
        assert!(modified.ends_with('Z'), "got: {modified}");

        let dir = entries.iter().find(|e| e["name"] == "subdir").unwrap();
        assert_eq!(dir["is_dir"], true);
    }

    #[test]
    fn append_uses_openoptions() {
        // guard against accidentally importing the wrong Write trait
        let td = TempDir::new("wo");
        let path = td.path("new/deep/file.txt");
        let out = tool_write_file(&json!({ "path": path, "content": "data", "append": true })).unwrap();
        assert_eq!(out["append"], true);
        assert_eq!(fs::read_to_string(&path).unwrap(), "data");
    }
}
