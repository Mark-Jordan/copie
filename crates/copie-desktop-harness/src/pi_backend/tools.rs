//! Rust implementations of pi's read-only search tools.
//!
//! The JS extension `copie-tools.js` registers these over the built-in tools
//! (same name, same description/parameters from `create*ToolDefinition`) and
//! forwards the call here over the control channel. Output must match pi's
//! built-in tool byte for byte; the formatting rules live in pi's bundle
//! (`chunk-I52WLI6L.js`, `chunk-ZGHME7ZA.js`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// pi's `DEFAULT_LIMIT3` for `ls`.
const LS_DEFAULT_LIMIT: usize = 500;
/// pi's `DEFAULT_MAX_BYTES`.
const MAX_BYTES: usize = 51_200;
/// pi's `Number.MAX_SAFE_INTEGER`, passed as `maxLines` for `ls`.
const MAX_SAFE_INTEGER: usize = 9_007_199_254_740_991;

/// `tool_ls` control method: `{"path", "limit", "cwd"}` -> pi tool result.
pub(super) fn ls_rpc(params: &Value) -> Result<Value, String> {
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(".");
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(".");
    let limit = params.get("limit").and_then(Value::as_i64);
    ls(Path::new(cwd), path, limit)
}

fn resolve_path(cwd: &Path, path: &str) -> PathBuf {
    let expanded = expand_tilde(path);
    let candidate = Path::new(expanded.as_str());
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        cwd.join(candidate)
    }
}

/// pi's `normalizePath` expands `~` and `~/` against the home directory before
/// resolving against the working directory.
fn expand_tilde(path: &str) -> String {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if path == "~" {
        return home
            .map(|home| home.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
    }
    for prefix in ["~/", "~\\"] {
        if let Some(rest) = path.strip_prefix(prefix)
            && let Some(home) = &home
        {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    path.to_string()
}

fn ls(cwd: &Path, path: &str, limit: Option<i64>) -> Result<Value, String> {
    let dir_path = resolve_path(cwd, path);
    if !dir_path.exists() {
        return Err(format!("Path not found: {}", dir_path.display()));
    }
    if !dir_path.is_dir() {
        return Err(format!("Not a directory: {}", dir_path.display()));
    }
    let entries = std::fs::read_dir(&dir_path)
        .map_err(|error| format!("Cannot read directory: {error}"))?;
    let mut names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    // pi sorts with `a.toLowerCase().localeCompare(b.toLowerCase())`. For the
    // ASCII file names that dominate this is the same as a lowercase compare;
    // ties keep the readdir order like a stable sort does.
    names.sort_by_key(|name| name.to_lowercase());

    let effective_limit = limit.map(|value| value.max(1) as usize).unwrap_or(LS_DEFAULT_LIMIT);
    let mut results: Vec<String> = Vec::new();
    let mut entry_limit_reached = false;
    for name in &names {
        if results.len() >= effective_limit {
            entry_limit_reached = true;
            break;
        }
        let full = dir_path.join(name);
        let suffix = match std::fs::metadata(&full) {
            Ok(metadata) if metadata.is_dir() => "/",
            Ok(_) => "",
            Err(_) => continue,
        };
        results.push(format!("{name}{suffix}"));
    }
    if results.is_empty() {
        return Ok(json!({
            "content": [{"type": "text", "text": "(empty directory)"}],
            "details": null
        }));
    }

    let raw_output = results.join("\n");
    let truncation = truncate_head(&raw_output, MAX_SAFE_INTEGER, MAX_BYTES);
    let mut output = truncation.content.clone();
    let mut details = serde_json::Map::new();
    let mut notices: Vec<String> = Vec::new();
    if entry_limit_reached {
        notices.push(format!(
            "{effective_limit} entries limit reached. Use limit={} for more",
            effective_limit * 2
        ));
        details.insert("entryLimitReached".into(), json!(effective_limit));
    }
    if truncation.truncated {
        notices.push(format!("{} limit reached", format_size(MAX_BYTES)));
        details.insert("truncation".into(), truncation.to_json());
    }
    if !notices.is_empty() {
        output.push_str(&format!("\n\n[{}]", notices.join(". ")));
    }
    let details_value = if details.is_empty() {
        Value::Null
    } else {
        Value::Object(details)
    };
    Ok(json!({
        "content": [{"type": "text", "text": output}],
        "details": details_value
    }))
}

/// pi's `truncateHead` (`chunk-ZGHME7ZA.js`), with the fields its `details`
/// payload carries.
struct Truncation {
    content: String,
    truncated: bool,
    truncated_by: Option<&'static str>,
    total_lines: usize,
    total_bytes: usize,
    output_lines: usize,
    output_bytes: usize,
    max_lines: usize,
    max_bytes: usize,
}

impl Truncation {
    fn to_json(&self) -> Value {
        json!({
            "content": self.content,
            "truncated": self.truncated,
            "truncatedBy": self.truncated_by,
            "totalLines": self.total_lines,
            "totalBytes": self.total_bytes,
            "outputLines": self.output_lines,
            "outputBytes": self.output_bytes,
            "lastLinePartial": false,
            "firstLineExceedsLimit": false,
            "maxLines": self.max_lines,
            "maxBytes": self.max_bytes,
        })
    }
}

/// pi's `splitLinesForCounting`: `content.split("\n")`, dropping the trailing
/// empty entry produced by a final newline, and `[]` for an empty string.
fn split_lines(content: &str) -> Vec<&str> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = content.split('\n').collect();
    if content.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn format_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes}B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1}KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn truncate_head(content: &str, max_lines: usize, max_bytes: usize) -> Truncation {
    let total_bytes = content.len();
    let lines = split_lines(content);
    let total_lines = lines.len();
    if total_lines <= max_lines && total_bytes <= max_bytes {
        return Truncation {
            content: content.to_string(),
            truncated: false,
            truncated_by: None,
            total_lines,
            total_bytes,
            output_lines: total_lines,
            output_bytes: total_bytes,
            max_lines,
            max_bytes,
        };
    }
    if lines.first().is_some_and(|line| line.len() > max_bytes) {
        return Truncation {
            content: String::new(),
            truncated: true,
            truncated_by: Some("bytes"),
            total_lines,
            total_bytes,
            output_lines: 0,
            output_bytes: 0,
            max_lines,
            max_bytes,
        };
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut kept_bytes = 0usize;
    let mut truncated_by = "lines";
    for (index, line) in lines.iter().enumerate() {
        if index >= max_lines {
            break;
        }
        let line_bytes = line.len() + if index > 0 { 1 } else { 0 };
        if kept_bytes + line_bytes > max_bytes {
            truncated_by = "bytes";
            break;
        }
        kept.push(line);
        kept_bytes += line_bytes;
    }
    if kept.len() >= max_lines && kept_bytes <= max_bytes {
        truncated_by = "lines";
    }
    let output = kept.join("\n");
    let output_bytes = output.len();
    Truncation {
        content: output,
        truncated: true,
        truncated_by: Some(truncated_by),
        total_lines,
        total_bytes,
        output_lines: kept.len(),
        output_bytes,
        max_lines,
        max_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(result: &Value) -> &str {
        result["content"][0]["text"].as_str().unwrap_or_default()
    }

    #[test]
    fn lists_files_and_directories_sorted_with_slash_suffix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Beta")).unwrap();
        std::fs::write(dir.path().join("alpha.txt"), "x").unwrap();
        std::fs::create_dir(dir.path().join("gamma")).unwrap();

        let result = ls(dir.path(), ".", None).unwrap();
        assert_eq!(text_of(&result), "alpha.txt\nBeta/\ngamma/");
        assert!(result["details"].is_null());
    }

    #[test]
    fn empty_directory_uses_pi_wording() {
        let dir = tempfile::tempdir().unwrap();
        let result = ls(dir.path(), ".", None).unwrap();
        assert_eq!(text_of(&result), "(empty directory)");
    }

    #[test]
    fn limit_reached_appends_notice_and_details() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let result = ls(dir.path(), ".", Some(2)).unwrap();
        assert_eq!(text_of(&result), "a\nb\n\n[2 entries limit reached. Use limit=4 for more]");
        assert_eq!(result["details"]["entryLimitReached"], 2);
        // pi clamps a non-positive limit to 1.
        let zero = ls(dir.path(), ".", Some(0)).unwrap();
        assert_eq!(text_of(&zero), "a\n\n[1 entries limit reached. Use limit=2 for more]");
        let negative = ls(dir.path(), ".", Some(-3)).unwrap();
        assert_eq!(text_of(&negative), "a\n\n[1 entries limit reached. Use limit=2 for more]");
    }

    #[test]
    fn tilde_expands_against_home() {
        let expanded = expand_tilde("~/inner.txt");
        assert!(expanded.ends_with("inner.txt"));
        assert!(
            Path::new(&expanded).is_absolute(),
            "expanded path should be absolute: {expanded}"
        );
        assert_eq!(expand_tilde("plain/path"), "plain/path");
    }

    #[test]
    fn missing_path_and_non_directory_errors_match_pi() {
        let dir = tempfile::tempdir().unwrap();
        let missing = ls(dir.path(), "nope", None).unwrap_err();
        assert!(missing.starts_with("Path not found: "));
        std::fs::write(dir.path().join("file.txt"), "x").unwrap();
        let not_dir = ls(dir.path(), "file.txt", None).unwrap_err();
        assert!(not_dir.starts_with("Not a directory: "));
    }

    #[test]
    fn truncate_head_keeps_lines_under_the_byte_budget() {
        let content = "one\ntwo\nthree";
        let kept = truncate_head(content, 2, 1024);
        assert_eq!(kept.content, "one\ntwo");
        assert!(kept.truncated);
        assert_eq!(kept.truncated_by, Some("lines"));
        assert_eq!(kept.total_lines, 3);

        let bytes = truncate_head("abcdefgh\nij", usize::MAX, 5);
        assert_eq!(bytes.content, "");
        assert_eq!(bytes.truncated_by, Some("bytes"));
    }

    #[test]
    fn format_size_matches_pi() {
        assert_eq!(format_size(512), "512B");
        assert_eq!(format_size(51_200), "50.0KB");
        assert_eq!(format_size(1024 * 1024), "1.0MB");
    }
}
