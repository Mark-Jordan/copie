//! Read pi session files into the desktop's session catalog and transcript
//! model.
//!
//! pi stores sessions as JSONL under
//! `<agent-dir>/sessions/--<encoded-cwd>--/<timestamp>_<session-id>.jsonl`.
//! Each file starts with a session header and continues with tree entries.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use jcode_sdk::{
    HistoryMessage, HistoryTool, RenderedImage, RenderedImageAnchor, RenderedImageSource,
    SessionInfo,
};
use serde_json::Value;

const HEAD_WINDOW: u64 = 256 * 1024;
const TAIL_WINDOW: u64 = 64 * 1024;
const MAX_TITLE_CHARS: usize = 110;

/// copie's own session storage: `<desktop agent dir>/sessions`. The agent
/// directory is the desktop's; pi's `~/.pi/agent` is never used.
pub fn sessions_dir() -> PathBuf {
    jcode_desktop_model::providers::agent_dir().join("sessions")
}

pub fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Clone, Debug)]
pub struct SessionMeta {
    pub id: String,
    pub path: PathBuf,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub first_user: Option<String>,
    pub parent_session_id: Option<String>,
    pub updated_at_ms: i64,
    pub bytes: u64,
}

impl SessionMeta {
    pub fn title(&self) -> Option<String> {
        if let Some(name) = self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            return Some(truncate_title(name));
        }
        self.first_user
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(truncate_title)
    }

    /// What a session looks like in the catalog. Ownership, role and project
    /// come from Bridge metadata when present; the transcript header is the
    /// fallback for sessions created before the registry existed.
    pub fn info(&self, status: &str) -> SessionInfo {
        let record = super::subagents::meta_for(&self.id);
        let project = super::subagents::project_for_session(&self.id);
        self.info_with(status, record.as_ref(), project.as_ref())
    }

    /// The same metadata with explicit records, so tests do not read the
    /// machine's real state directory.
    pub fn info_with(
        &self,
        status: &str,
        record: Option<&super::subagents::SubagentRecord>,
        project: Option<&super::projects::ProjectRecord>,
    ) -> SessionInfo {
        let agent_label = record
            .map(|record| record.label.clone())
            .filter(|label| !label.trim().is_empty())
            .or_else(|| self.name.clone());
        let swarm_status = record.map(|record| {
            match record.status.as_str() {
                "running" => "running",
                "done" => "done",
                "error" => "error",
                "aborted" => "stopped",
                "idle" => "idle",
                other => other,
            }
            .to_string()
        });
        // The Bridge's record is authoritative for ownership; a forked header
        // is only the fallback.
        let parent_session_id = record
            .map(|record| record.parent_session_id.clone())
            .filter(|parent| !parent.trim().is_empty())
            .or_else(|| self.parent_session_id.clone());
        let personal = super::subagents::is_personal_session(&self.id);
        let role = if personal {
            Some("personal".to_string())
        } else {
            record
                .and_then(|record| record.role.clone())
                .or_else(|| record.map(|_| "worker".to_string()))
        };
        let project_id = record
            .and_then(|record| record.project_id.clone())
            .or_else(|| project.map(|project| project.project_id.clone()));
        let worker_function = record.and_then(|record| record.worker_function.clone()).or_else(|| {
            (role.as_deref() == Some("worker")).then(|| "general".to_string())
        });
        SessionInfo {
            user_connected: false,
            edit_stats: None,
            session_id: self.id.clone(),
            parent_session_id,
            agent_label,
            swarm_status,
            working_dir: self.cwd.clone(),
            title: self.title(),
            status: status.to_string(),
            transcript_bytes: Some(self.bytes),
            saved: false,
            save_label: None,
            updated_at_ms: Some(self.updated_at_ms),
            last_active_at_ms: Some(self.updated_at_ms),
            archived: false,
            archived_at_ms: None,
            role,
            project_id,
            project_origin: project.map(|project| project.origin.clone()),
            worker_function,
        }
    }
}

fn truncate_title(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_TITLE_CHARS {
        return collapsed;
    }
    let mut short: String = collapsed.chars().take(MAX_TITLE_CHARS).collect();
    short.push('…');
    short
}

type MetaCache = Mutex<HashMap<PathBuf, (u64, i64, SessionMeta)>>;

fn meta_cache() -> &'static MetaCache {
    static CACHE: OnceLock<MetaCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// List every stored pi session, newest first.
pub fn list_sessions() -> Vec<SessionInfo> {
    let mut sessions: Vec<SessionMeta> = Vec::new();
    let root = sessions_dir();
    for path in session_files(&root) {
        if let Some(meta) = session_meta(&path) {
            sessions.push(meta);
        }
    }
    sessions.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    sessions.iter().map(|meta| meta.info("idle")).collect()
}

/// Find one session's metadata by pi session id.
pub fn find_session(session_id: &str) -> Option<SessionMeta> {
    let root = sessions_dir();
    for path in session_files(&root) {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.contains(session_id) {
            continue;
        }
        if let Some(meta) = session_meta(&path)
            && meta.id == session_id
        {
            return Some(meta);
        }
    }
    None
}

/// Collect session files from pi's default per-cwd subdirectories and from a
/// flat directory, which pi uses when `PI_CODING_AGENT_SESSION_DIR` is set.
fn session_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            if let Ok(children) = std::fs::read_dir(&path) {
                for child in children.flatten() {
                    let path = child.path();
                    if path.extension().and_then(|value| value.to_str()) == Some("jsonl") {
                        files.push(path);
                    }
                }
            }
        } else if path.extension().and_then(|value| value.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
    files
}

fn session_meta(path: &Path) -> Option<SessionMeta> {
    let stat = std::fs::metadata(path).ok()?;
    let modified_ms = stat
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default();
    let bytes = stat.len();
    {
        let cache = meta_cache().lock().unwrap_or_else(|error| error.into_inner());
        if let Some((cached_bytes, cached_ms, meta)) = cache.get(path)
            && *cached_bytes == bytes
            && *cached_ms == modified_ms
        {
            return Some(meta.clone());
        }
    }
    let meta = parse_session_meta(path, bytes, modified_ms)?;
    meta_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(path.to_path_buf(), (bytes, modified_ms, meta.clone()));
    Some(meta)
}

fn parse_session_meta(path: &Path, bytes: u64, updated_at_ms: i64) -> Option<SessionMeta> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();

    // Header
    reader.read_line(&mut line).ok()?;
    let header: Value = serde_json::from_str(line.trim()).ok()?;
    if header.get("type").and_then(Value::as_str) != Some("session") {
        return None;
    }
    let id = header.get("id").and_then(Value::as_str)?.to_string();
    let cwd = header
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::to_string);
    let parent_session_id = parent_session_id_from_header(&header);
    let mut name: Option<String> = None;
    let mut first_user: Option<String> = None;

    // Head window: first user prompt and any early session name.
    let mut consumed = line.len() as u64;
    while consumed < bytes.min(HEAD_WINDOW) {
        line.clear();
        let read = match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(read) => read as u64,
        };
        consumed += read;
        if let Ok(entry) = serde_json::from_str::<Value>(line.trim()) {
            observe_meta_entry(&entry, &mut name, &mut first_user);
        }
    }

    // Tail window: the latest session name may have been set by `/name`.
    if bytes > HEAD_WINDOW + TAIL_WINDOW {
        if reader.seek(SeekFrom::Start(bytes - TAIL_WINDOW)).is_ok() {
            // Drop the partial line at the window boundary.
            let mut partial = String::new();
            let _ = reader.read_line(&mut partial);
            loop {
                line.clear();
                let read = match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read as u64,
                };
                let _ = read;
                if let Ok(entry) = serde_json::from_str::<Value>(line.trim()) {
                    if entry.get("type").and_then(Value::as_str) == Some("session_info") {
                        name = entry
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                }
            }
        }
    }

    Some(SessionMeta {
        id,
        path: path.to_path_buf(),
        cwd,
        name,
        first_user,
        parent_session_id,
        updated_at_ms,
        bytes,
    })
}

/// pi records `parentSession` as the parent session file path. Resolve it to
/// the parent's session id, preferring the parent header and falling back to
/// the `<timestamp>_<id>.jsonl` filename convention.
fn parent_session_id_from_header(header: &Value) -> Option<String> {
    let raw = header
        .get("parentSession")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let path = Path::new(raw);
    if !path.is_file() {
        // The parent session file is gone (deleted or archived elsewhere).
        // Treat the child as a root so it is not orphaned in the sidebar.
        return None;
    }
    if path.is_file()
        && let Ok(file) = File::open(path)
    {
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok()
            && let Ok(parent) = serde_json::from_str::<Value>(line.trim())
            && let Some(id) = parent.get("id").and_then(Value::as_str)
            && !id.is_empty()
        {
            return Some(id.to_string());
        }
    }
    if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
        let stem = name.strip_suffix(".jsonl").unwrap_or(name);
        if let Some((_, id)) = stem.rsplit_once('_')
            && !id.is_empty()
        {
            return Some(id.to_string());
        }
    }
    Some(raw.to_string())
}

fn observe_meta_entry(entry: &Value, name: &mut Option<String>, first_user: &mut Option<String>) {
    match entry.get("type").and_then(Value::as_str) {
        Some("session_info") => {
            *name = entry
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        Some("message") => {
            let message = &entry["message"];
            if first_user.is_none()
                && message.get("role").and_then(Value::as_str) == Some("user")
            {
                let (text, _) = content_text_and_images(&message["content"]);
                if !text.trim().is_empty() {
                    *first_user = Some(text);
                }
            }
        }
        _ => {}
    }
}

/// Send time of one user prompt, taken from its session entry.
///
/// pi records `timestamp` on every JSONL entry but `get_messages` returns bare
/// agent messages, so the entry list is the only place a send time survives a
/// reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPromptStamp {
    pub text: String,
    pub at: String,
}

/// Collect the send time of every user prompt in `entries` (`get_entries`
/// rows, or the raw session JSONL lines).
pub fn user_prompt_stamps(entries: &[Value]) -> Vec<UserPromptStamp> {
    let mut stamps = Vec::new();
    for entry in entries {
        if entry.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let message = &entry["message"];
        if message.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(at) = entry.get("timestamp").and_then(Value::as_str) else {
            continue;
        };
        let (text, _) = content_text_and_images(&message["content"]);
        stamps.push(UserPromptStamp {
            text,
            at: at.to_string(),
        });
    }
    stamps
}

/// Advance `cursor` to the stamp matching `text` and return its time.
///
/// Repeated prompts are consumed in order, so a session that sends the same
/// text twice keeps both times. A prompt with no matching stamp is timed from
/// the cursor onwards only, never reusing an earlier prompt's time.
fn take_stamp(stamps: &[UserPromptStamp], cursor: &mut usize, text: &str) -> Option<String> {
    while *cursor < stamps.len() {
        let stamp = &stamps[*cursor];
        *cursor += 1;
        if stamp.text == text {
            return Some(stamp.at.clone());
        }
    }
    None
}

/// Convert pi `AgentMessage` values (from `get_messages` or session JSONL) into
/// the desktop transcript rows.
///
/// `stamps` supplies the send time of each user prompt in order; a prompt whose
/// text no longer matches a stamp (compaction, an injected notice, a branched
/// session) simply carries no time.
pub fn history_from_messages(
    messages: &[Value],
    stamps: &[UserPromptStamp],
) -> (Vec<HistoryMessage>, Vec<RenderedImage>) {
    let mut rows: Vec<HistoryMessage> = Vec::new();
    let mut images: Vec<RenderedImage> = Vec::new();
    let mut tool_rows: HashMap<String, usize> = HashMap::new();
    let mut prompt_ordinal = 0usize;
    let mut stamp_cursor = 0usize;

    for message in messages {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        match role {
            "user" => {
                let (text, attached) = content_text_and_images(&message["content"]);
                if text.trim().is_empty() && attached.is_empty() {
                    continue;
                }
                for (media_type, data) in attached {
                    images.push(RenderedImage {
                        media_type,
                        data,
                        label: None,
                        source: RenderedImageSource::UserInput,
                        anchor: Some(RenderedImageAnchor::UserPrompt {
                            ordinal: prompt_ordinal,
                        }),
                        history_message_index: None,
                    });
                }
                let sent_at = take_stamp(stamps, &mut stamp_cursor, &text);
                rows.push(HistoryMessage {
                    response_stats: None,
                    role: "user".into(),
                    content: text,
                    tool: None,
                    sent_at,
                });
                prompt_ordinal += 1;
            }
            "assistant" => {
                let content = message
                    .get("content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut text = String::new();
                for block in &content {
                    if block.get("type").and_then(Value::as_str) == Some("text") {
                        text.push_str(block.get("text").and_then(Value::as_str).unwrap_or(""));
                    }
                }
                if !text.trim().is_empty() {
                    rows.push(HistoryMessage {
                        response_stats: None,
                        role: "assistant".into(),
                        content: text,
                        tool: None,
                        sent_at: None,
                    });
                }
                for block in &content {
                    if block.get("type").and_then(Value::as_str) != Some("toolCall") {
                        continue;
                    }
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let input = block.get("arguments").cloned().unwrap_or(Value::Null);
                    let index = rows.len();
                    tool_rows.insert(id.clone(), index);
                    rows.push(HistoryMessage {
                        response_stats: None,
                        role: "tool".into(),
                        content: String::new(),
                        tool: Some(HistoryTool { id, name, input }),
                        sent_at: None,
                    });
                }
            }
            "toolResult" => {
                let call_id = message
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let tool_name = message
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let (text, attached) = content_text_and_images(&message["content"]);
                let is_error = message
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let content = if is_error && !text.starts_with("Error") {
                    format!("Error: {text}")
                } else {
                    text
                };
                match tool_rows.get(&call_id) {
                    Some(&index) => rows[index].content = content,
                    None => {
                        let index = rows.len();
                        tool_rows.insert(call_id.clone(), index);
                        rows.push(HistoryMessage {
                            response_stats: None,
                            role: "tool".into(),
                            content,
                            tool: Some(HistoryTool {
                                id: call_id.clone(),
                                name: tool_name.clone(),
                                input: Value::Null,
                            }),
                            sent_at: None,
                        });
                    }
                }
                for (media_type, data) in attached {
                    images.push(RenderedImage {
                        media_type,
                        data,
                        label: None,
                        source: RenderedImageSource::ToolResult {
                            tool_name: tool_name.clone(),
                        },
                        anchor: Some(RenderedImageAnchor::ToolCall {
                            id: call_id.clone(),
                        }),
                        history_message_index: None,
                    });
                }
            }
            "bashExecution" => {
                let command = message
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let output = message
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                rows.push(HistoryMessage {
                    response_stats: None,
                    role: "tool".into(),
                    content: output,
                    tool: Some(HistoryTool {
                        id: format!("bash-{}", rows.len()),
                        name: "bash".into(),
                        input: serde_json::json!({ "command": command }),
                    }),
                    sent_at: None,
                });
            }
            "custom" => {
                if message.get("display").and_then(Value::as_bool) == Some(false) {
                    continue;
                }
                let (text, _) = content_text_and_images(&message["content"]);
                if !text.trim().is_empty() {
                    rows.push(HistoryMessage {
                        response_stats: None,
                        role: "assistant".into(),
                        content: text,
                        tool: None,
                        sent_at: None,
                    });
                }
            }
            _ => {}
        }
    }
    (rows, images)
}

/// Extract plain text and inline images from a pi message content value.
pub fn content_text_and_images(content: &Value) -> (String, Vec<(String, String)>) {
    match content {
        Value::String(text) => (text.clone(), Vec::new()),
        Value::Array(blocks) => {
            let mut text = String::new();
            let mut images = Vec::new();
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        text.push_str(block.get("text").and_then(Value::as_str).unwrap_or(""));
                    }
                    Some("image") => {
                        let mime = block
                            .get("mimeType")
                            .and_then(Value::as_str)
                            .unwrap_or("image/png")
                            .to_string();
                        if let Some(data) = block.get("data").and_then(Value::as_str) {
                            images.push((mime, data.to_string()));
                        }
                    }
                    _ => {}
                }
            }
            (text, images)
        }
        _ => (String::new(), Vec::new()),
    }
}

/// Convert pi's usage object into jcode token counters.
pub fn usage_counters(usage: &Value) -> (u64, u64, u64, u64) {
    let input = usage.get("input").and_then(Value::as_u64).unwrap_or(0);
    let output = usage.get("output").and_then(Value::as_u64).unwrap_or(0);
    let cache_read = usage.get("cacheRead").and_then(Value::as_u64).unwrap_or(0);
    let cache_write = usage.get("cacheWrite").and_then(Value::as_u64).unwrap_or(0);
    (input, output, cache_read, cache_write)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_pi_messages_to_history_rows() {
        let messages = vec![
            json!({"role":"system","content":"","sections":{}}),
            json!({"role":"user","content":[{"type":"text","text":"Fix the build"}]}),
            json!({"role":"assistant","content":[
                {"type":"thinking","thinking":"hmm"},
                {"type":"text","text":"Running tests."},
                {"type":"toolCall","id":"call_1","name":"bash","arguments":{"command":"cargo test"}}
            ]}),
            json!({"role":"toolResult","toolCallId":"call_1","toolName":"bash","content":[{"type":"text","text":"ok"}],"isError":false}),
            json!({"role":"assistant","content":[{"type":"text","text":"All green."}]}),
        ];
        let (rows, images) = history_from_messages(&messages, &[]);
        assert!(images.is_empty());
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].role, "user");
        assert_eq!(rows[0].content, "Fix the build");
        assert_eq!(rows[0].sent_at, None);
        assert_eq!(rows[1].role, "assistant");
        assert_eq!(rows[1].content, "Running tests.");
        assert_eq!(rows[2].role, "tool");
        assert_eq!(rows[2].content, "ok");
        assert_eq!(rows[2].tool.as_ref().unwrap().name, "bash");
        assert_eq!(rows[3].content, "All green.");
    }

    #[test]
    fn encodes_windows_and_unix_usage() {
        let usage = json!({"input": 10, "output": 3, "cacheRead": 4, "cacheWrite": 2});
        assert_eq!(usage_counters(&usage), (10, 3, 4, 2));
    }

    #[test]
    fn collects_flat_and_nested_session_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("--cwd--")).unwrap();
        std::fs::write(root.join("flat.jsonl"), "").unwrap();
        std::fs::write(root.join("--cwd--").join("nested.jsonl"), "").unwrap();
        std::fs::write(root.join("notes.txt"), "").unwrap();
        let mut names: Vec<String> = session_files(root)
            .into_iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["flat.jsonl", "nested.jsonl"]);
    }

    #[test]
    fn missing_parent_file_treats_child_as_root() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join("2026_parent-id.jsonl");
        std::fs::write(
            &parent,
            format!(
                "{}\n",
                json!({"type": "session", "id": "parent-id", "cwd": "/tmp"})
            ),
        )
        .unwrap();
        let header = json!({
            "type": "session",
            "id": "child-id",
            "parentSession": parent.to_string_lossy(),
        });
        assert_eq!(
            parent_session_id_from_header(&header).as_deref(),
            Some("parent-id")
        );
        std::fs::remove_file(&parent).unwrap();
        assert_eq!(parent_session_id_from_header(&header), None);
    }

    #[test]
    fn session_info_carries_role_and_project_metadata() {
        let meta = SessionMeta {
            id: "lead-1".into(),
            path: PathBuf::from("/tmp/lead-1.jsonl"),
            cwd: Some("/repo".into()),
            name: Some("Payments".into()),
            first_user: None,
            parent_session_id: Some("old-parent".into()),
            updated_at_ms: 1,
            bytes: 10,
        };
        let record = super::super::subagents::SubagentRecord {
            session_id: "lead-1".into(),
            parent_session_id: "personal-1".into(),
            label: "Payments".into(),
            status: "running".into(),
            role: Some("project".into()),
            project_id: Some("proj-1".into()),
            ..Default::default()
        };
        let project = super::super::projects::ProjectRecord {
            project_id: "proj-1".into(),
            name: "Payments".into(),
            origin: "agent".into(),
            ..Default::default()
        };
        let info = meta.info_with("idle", Some(&record), Some(&project));
        // The Bridge record owns the parent link, not the forked header.
        assert_eq!(info.parent_session_id.as_deref(), Some("personal-1"));
        assert_eq!(info.role.as_deref(), Some("project"));
        assert_eq!(info.project_id.as_deref(), Some("proj-1"));
        assert_eq!(info.project_origin.as_deref(), Some("agent"));
        assert_eq!(info.worker_function, None);

        // A worker without a function reports the default `general`.
        let worker = super::super::subagents::SubagentRecord {
            session_id: "w1".into(),
            parent_session_id: "lead-1".into(),
            role: Some("worker".into()),
            ..Default::default()
        };
        let mut worker_meta = meta.clone();
        worker_meta.id = "w1".into();
        let info = worker_meta.info_with("idle", Some(&worker), Some(&project));
        assert_eq!(info.role.as_deref(), Some("worker"));
        assert_eq!(info.worker_function.as_deref(), Some("general"));

        // Legacy records (no role) read as workers; plain sessions have none.
        let legacy = super::super::subagents::SubagentRecord {
            session_id: "old-child".into(),
            parent_session_id: "parent".into(),
            ..Default::default()
        };
        let info = meta.info_with("idle", Some(&legacy), None);
        assert_eq!(info.role.as_deref(), Some("worker"));
        let plain = meta.info_with("idle", None, None);
        assert_eq!(plain.role, None);
        assert_eq!(plain.project_id, None);
        assert_eq!(plain.parent_session_id.as_deref(), Some("old-parent"));
    }
}
