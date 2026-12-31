//! Read pi session files into the desktop's session catalog and transcript
//! model.
//!
//! pi stores sessions as JSONL under
//! `<agent-dir>/sessions/--<encoded-cwd>--/<timestamp>_<session-id>.jsonl`.
//! Each file starts with a session header and continues with tree entries.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use jcode_sdk::{
    HistoryMessage, HistoryTool, ModelUsage, RenderedImage, RenderedImageAnchor,
    RenderedImageSource, SessionInfo,
};
use serde_json::Value;

const HEAD_WINDOW: u64 = 256 * 1024;
const TAIL_WINDOW: u64 = 64 * 1024;
const MAX_TITLE_CHARS: usize = 110;

/// copie's own session storage: `<desktop agent dir>/sessions`. The agent
/// directory is the desktop's; pi's `~/.pi/agent` is never used.
pub fn sessions_dir() -> PathBuf {
    copie_desktop_model::providers::agent_dir().join("sessions")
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
        let personal = super::subagents::is_personal_session(&self.id);
        self.info_with_personal(status, record, project, personal)
    }

    /// The same metadata with the Personal Agent flag supplied by the caller,
    /// so the catalog can describe the live Personal session before its file
    /// exists and tests do not read the machine's real state directory.
    fn info_with_personal(
        &self,
        status: &str,
        record: Option<&super::subagents::SubagentRecord>,
        project: Option<&super::projects::ProjectRecord>,
        personal: bool,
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

/// Session id of the Personal Agent worker this Bridge owns, if any. pi only
/// writes a session file once the conversation has a message, so the fileless
/// Personal session exists only here until its first turn.
fn live_personal() -> &'static Mutex<Option<String>> {
    static LIVE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(None))
}

/// Record the Personal Agent session whose pi process this Bridge started.
pub fn mark_personal_live(session_id: &str) {
    *live_personal()
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(session_id.to_string());
}

/// Forget the live Personal session when its worker ends.
pub fn clear_personal_live(session_id: &str) {
    let mut live = live_personal()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if live.as_deref() == Some(session_id) {
        *live = None;
    }
}

/// Whether `session_id` is the Personal Agent worker this Bridge owns. The
/// idle worker reaper keeps it so the pinned row never disappears.
pub fn is_live_personal(session_id: &str) -> bool {
    live_personal()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_deref()
        == Some(session_id)
}

/// The catalog entry for a Personal session pi has not written to disk yet.
pub fn personal_meta(record: &super::projects::PersonalRecord) -> SessionMeta {
    let path = record
        .session_file
        .as_deref()
        .filter(|file| !file.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| sessions_dir().join(format!("{}.jsonl", record.session_id)));
    SessionMeta {
        id: record.session_id.clone(),
        path,
        cwd: Some(record.cwd.clone()).filter(|cwd| !cwd.trim().is_empty()),
        name: Some(super::subagents::personal_display_name().into()),
        first_user: None,
        parent_session_id: None,
        updated_at_ms: record.updated_at_ms,
        bytes: 0,
    }
}

/// Add the live Personal session when its file is missing. A real file always
/// wins: once pi writes it the disk metadata is authoritative.
fn include_live_personal(
    sessions: &mut Vec<SessionMeta>,
    record: Option<super::projects::PersonalRecord>,
    live: Option<&str>,
) {
    let (Some(record), Some(live)) = (record, live) else {
        return;
    };
    if record.session_id != live {
        return;
    }
    if sessions.iter().any(|meta| meta.id == record.session_id) {
        return;
    }
    sessions.push(personal_meta(&record));
}

/// Stored sessions from `root` plus the live fileless Personal session.
fn catalog_at(root: &Path, personal_dir: &Path, live: Option<&str>) -> Vec<SessionMeta> {
    let mut sessions: Vec<SessionMeta> = Vec::new();
    for path in session_files(root) {
        if let Some(meta) = session_meta(&path) {
            sessions.push(meta);
        }
    }
    include_live_personal(
        &mut sessions,
        super::projects::load_personal_at(personal_dir),
        live,
    );
    sessions.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    sessions
}

/// List every stored pi session, newest first, including the Personal Agent
/// session the Bridge created before pi wrote its file.
pub fn list_sessions() -> Vec<SessionInfo> {
    let live = live_personal()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    catalog_at(
        &sessions_dir(),
        &super::subagents::state_dir(),
        live.as_deref(),
    )
    .iter()
    .map(|meta| meta.info("idle"))
    .collect()
}

/// Find one session's metadata by pi session id.
pub fn find_session(session_id: &str) -> Option<SessionMeta> {
    find_session_at(&sessions_dir(), session_id)
}

/// Find one stored session file under `root`. Disk only: a session that has
/// no file yet cannot be resumed.
fn find_session_at(root: &Path, session_id: &str) -> Option<SessionMeta> {
    for path in session_files(root) {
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
                let tool_row = match tool_rows.get(&call_id) {
                    Some(&index) => {
                        rows[index].content = content;
                        index
                    }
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
                        index
                    }
                };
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
                        // Insert after this tool row, before any later message.
                        history_message_index: Some(tool_row + 1),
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

/// Route identity in pi sessions: serving provider, model id, and API kind.
pub(super) type ModelUsageKey = (String, String, String);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RouteUsage {
    pub count: u64,
    pub last_used_unix_secs: Option<u64>,
}

/// Aggregated tracked turns from pi session files, shared by every model picker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ModelUsageSummary {
    entries: HashMap<ModelUsageKey, RouteUsage>,
    started_unix_secs: Option<u64>,
}

impl ModelUsageSummary {
    pub fn usage(&self, provider: &str, model: &str, api: &str) -> ModelUsage {
        let key = (
            provider.trim().to_string(),
            model.trim().to_string(),
            api.trim().to_string(),
        );
        let route = self.entries.get(&key);
        ModelUsage {
            count: route.map_or(0, |route| route.count),
            last_used_unix_secs: route.and_then(|route| route.last_used_unix_secs),
            tracking_started_unix_secs: Some(self.started_unix_secs.unwrap_or_else(now_unix_secs)),
            selection_count: 0,
            last_selected_unix_secs: None,
        }
    }

    fn merge(&mut self, other: &Self) {
        for (key, usage) in &other.entries {
            let entry = self.entries.entry(key.clone()).or_default();
            entry.count = entry.count.saturating_add(usage.count);
            entry.last_used_unix_secs = max_timestamp(entry.last_used_unix_secs, usage.last_used_unix_secs);
        }
        if let Some(started) = other.started_unix_secs {
            self.started_unix_secs = Some(
                self.started_unix_secs.map_or(started, |current| current.min(started)),
            );
        }
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn max_timestamp(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

type UsageFileCache = Mutex<HashMap<PathBuf, (u64, Option<SystemTime>, ModelUsageSummary)>>;

fn usage_cache() -> &'static UsageFileCache {
    static CACHE: OnceLock<UsageFileCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Usage aggregated across every stored pi session. Files are parsed once per
/// size/mtime change so a live picker refresh only rereads the active session.
pub fn model_usage_at(root: &Path) -> ModelUsageSummary {
    let files = session_files(root);
    let mut cache = usage_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut summary = ModelUsageSummary::default();
    let mut live_paths = HashSet::with_capacity(files.len());
    for path in files {
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        let (bytes, modified) = (metadata.len(), metadata.modified().ok());
        let usage = match cache.get(&path) {
            Some((cached_bytes, cached_modified, cached))
                if (*cached_bytes, *cached_modified) == (bytes, modified) =>
            {
                cached.clone()
            }
            _ => {
                let parsed = parse_session_usage(&path).unwrap_or_default();
                cache.insert(path.clone(), (bytes, modified, parsed.clone()));
                parsed
            }
        };
        summary.merge(&usage);
        live_paths.insert(path);
    }
    cache.retain(|path, _| live_paths.contains(path));
    summary
}

pub fn model_usage() -> ModelUsageSummary {
    model_usage_at(&sessions_dir())
}

fn parse_session_usage(path: &Path) -> Option<ModelUsageSummary> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut summary = ModelUsageSummary::default();
    let mut turn_routes: HashMap<ModelUsageKey, Option<u64>> = HashMap::new();
    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let Ok(entry) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if entry.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let message = entry.get("message").unwrap_or(&Value::Null);
        match message.get("role").and_then(Value::as_str) {
            Some("user") => flush_turn_usage(&mut summary, &mut turn_routes),
            Some("assistant") => {
                let Some(key) = response_route(message) else {
                    continue;
                };
                let timestamp = entry_timestamp_secs(&entry, message);
                if let Some(timestamp) = timestamp {
                    summary.started_unix_secs = Some(
                        summary
                            .started_unix_secs
                            .map_or(timestamp, |current| current.min(timestamp)),
                    );
                }
                let slot = turn_routes.entry(key).or_default();
                *slot = max_timestamp(*slot, timestamp);
            }
            _ => {}
        }
    }
    flush_turn_usage(&mut summary, &mut turn_routes);
    Some(summary)
}

fn flush_turn_usage(
    summary: &mut ModelUsageSummary,
    turn_routes: &mut HashMap<ModelUsageKey, Option<u64>>,
) {
    for (key, timestamp) in turn_routes.drain() {
        let entry = summary.entries.entry(key).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.last_used_unix_secs = max_timestamp(entry.last_used_unix_secs, timestamp);
    }
}

/// A persisted response-bearing assistant message. Failed and aborted requests
/// with no recorded tokens are not a served turn.
fn response_route(message: &Value) -> Option<ModelUsageKey> {
    let provider = message
        .get("provider")
        .and_then(Value::as_str)?
        .trim();
    let model = message.get("model").and_then(Value::as_str)?.trim();
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    let api = message
        .get("api")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let stop = message
        .get("stopReason")
        .and_then(Value::as_str)
        .unwrap_or("");
    if matches!(stop, "error" | "aborted") {
        let usage = message.get("usage").unwrap_or(&Value::Null);
        let (input, output, cache_read, cache_write) = usage_counters(usage);
        if input + output + cache_read + cache_write == 0 {
            return None;
        }
    }
    Some((
        provider.to_string(),
        model.to_string(),
        api.to_string(),
    ))
}

fn entry_timestamp_secs(entry: &Value, message: &Value) -> Option<u64> {
    entry
        .get("timestamp")
        .and_then(timestamp_secs)
        .or_else(|| message.get("timestamp").and_then(timestamp_secs))
}

fn timestamp_secs(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return Some(if number > 10_000_000_000 {
            number / 1000
        } else {
            number
        });
    }
    let text = value.as_str()?.trim();
    if text.len() < 19 {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let minute: i64 = text.get(14..16)?.parse().ok()?;
    let second: i64 = text.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let mut secs = days * 86_400 + hour * 3_600 + minute * 60 + second;
    // Ignore fractional seconds and apply a numeric UTC offset when present.
    let zone = text
        .get(19..)
        .unwrap_or("")
        .trim_start_matches(|character: char| character == '.' || character.is_ascii_digit());
    if !zone.is_empty() && !zone.eq_ignore_ascii_case("Z") {
        let sign = match zone.as_bytes().first() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => return None,
        };
        let raw = &zone[1..];
        let (hours, minutes) = raw
            .split_once(':')
            .or_else(|| (raw.len() == 4).then(|| raw.split_at(2)))?;
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        secs -= sign * (hours * 3_600 + minutes * 60);
    }
    Some(secs.max(0) as u64)
}

/// Days since 1970-01-01 for a proleptic Gregorian civil date.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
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
    fn tool_result_images_anchor_after_their_tool_row() {
        let messages = vec![
            json!({"role":"user","content":"Look at the chart"}),
            json!({"role":"assistant","content":[
                {"type":"toolCall","id":"call_1","name":"read","arguments":{"path":"chart.png"}}
            ]}),
            json!({"role":"toolResult","toolCallId":"call_1","toolName":"read","content":[
                {"type":"text","text":"Read image file chart.png [image/png]"},
                {"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}
            ],"isError":false}),
            json!({"role":"assistant","content":[{"type":"text","text":"It shows three bars."}]}),
        ];
        let (rows, images) = history_from_messages(&messages, &[]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].role, "tool");
        assert_eq!(rows[1].content, "Read image file chart.png [image/png]");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].media_type, "image/png");
        assert_eq!(images[0].data, "iVBORw0KGgo=");
        assert_eq!(images[0].history_message_index, Some(2));
        assert_eq!(
            images[0].anchor,
            Some(RenderedImageAnchor::ToolCall { id: "call_1".into() })
        );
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

    fn personal_record(session_id: &str, session_file: Option<&str>) -> super::super::projects::PersonalRecord {
        super::super::projects::PersonalRecord {
            session_id: session_id.into(),
            session_file: session_file.map(str::to_owned),
            cwd: "/home/user".into(),
            previous_session_ids: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 42,
        }
    }

    #[test]
    fn live_personal_session_is_listed_before_its_file_exists() {
        // The old-user layout: personal.json recorded a session, pi never
        // wrote its file (it only flushes a file once there is a message),
        // and the config has no [agents] section.
        let sessions_root = tempfile::tempdir().unwrap();
        let personal_dir = tempfile::tempdir().unwrap();
        let missing = sessions_root.path().join("2026-12-31T01-02-31-313Z_personal-1.jsonl");
        assert!(!missing.exists());
        let record = personal_record("personal-1", Some(&missing.to_string_lossy()));
        super::super::projects::save_personal_at(personal_dir.path(), &record).unwrap();

        let catalog = catalog_at(sessions_root.path(), personal_dir.path(), Some("personal-1"));
        assert_eq!(catalog.len(), 1);
        let meta = &catalog[0];
        assert_eq!(meta.id, "personal-1");
        assert_eq!(meta.cwd.as_deref(), Some("/home/user"));
        assert_eq!(
            meta.name.as_deref(),
            Some(super::super::subagents::personal_display_name())
        );
        assert_eq!(meta.path, missing);
        assert_eq!(meta.bytes, 0);
        assert_eq!(meta.updated_at_ms, 42);
        let info = meta.info_with_personal("idle", None, None, true);
        assert_eq!(info.role.as_deref(), Some("personal"));
        assert_eq!(
            info.title.as_deref(),
            Some(super::super::subagents::personal_display_name())
        );
        assert_eq!(info.working_dir.as_deref(), Some("/home/user"));
        assert_eq!(info.parent_session_id, None);
    }

    #[test]
    fn fileless_personal_record_without_a_live_worker_is_not_listed() {
        // A dead or replaced session must not be offered to the UI: clicking it
        // could only fail to resume. The Bridge creates a new one at startup.
        let sessions_root = tempfile::tempdir().unwrap();
        let personal_dir = tempfile::tempdir().unwrap();
        let record = personal_record("personal-1", None);
        super::super::projects::save_personal_at(personal_dir.path(), &record).unwrap();
        assert!(catalog_at(sessions_root.path(), personal_dir.path(), None).is_empty());
        assert!(
            catalog_at(sessions_root.path(), personal_dir.path(), Some("another-session")).is_empty()
        );
        // No personal record at all: a live marker alone invents nothing.
        let empty_dir = tempfile::tempdir().unwrap();
        assert!(
            catalog_at(sessions_root.path(), empty_dir.path(), Some("personal-1")).is_empty()
        );
    }

    #[test]
    fn real_session_file_wins_over_the_live_personal_record() {
        let sessions_root = tempfile::tempdir().unwrap();
        let personal_dir = tempfile::tempdir().unwrap();
        let file = sessions_root.path().join("2026-12-31T02-00-00-000Z_personal-1.jsonl");
        std::fs::write(
            &file,
            format!(
                "{}\n{}\n",
                json!({"type": "session", "id": "personal-1", "cwd": "/home/user"}),
                json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]}})
            ),
        )
        .unwrap();
        let record = personal_record("personal-1", Some(&file.to_string_lossy()));
        super::super::projects::save_personal_at(personal_dir.path(), &record).unwrap();
        let catalog = catalog_at(sessions_root.path(), personal_dir.path(), Some("personal-1"));
        assert_eq!(catalog.len(), 1, "the file and the record describe one session");
        assert!(catalog[0].bytes > 0, "the disk metadata is authoritative");
        assert_eq!(catalog[0].path, file);
    }

    #[test]
    fn find_session_only_matches_stored_files() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("2026_personal-1.jsonl");
        std::fs::write(
            &file,
            format!("{}\n", json!({"type": "session", "id": "personal-1", "cwd": "/home/user"})),
        )
        .unwrap();
        assert!(find_session_at(root.path(), "personal-1").is_some());
        std::fs::remove_file(&file).unwrap();
        assert!(
            find_session_at(root.path(), "personal-1").is_none(),
            "a fileless session cannot be resumed"
        );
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

    #[test]
    fn session_usage_counts_one_turn_per_route_and_skips_unserved_errors() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let entries = [
            json!({"type":"session","id":"s1","timestamp":"2026-12-31T00:00:00.000Z"}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"one"}]}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:02.000Z","message":{"role":"assistant","provider":"p","model":"m1","api":"a1","stopReason":"toolUse","usage":{"input":1}}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:03.000Z","message":{"role":"assistant","provider":"p","model":"m1","api":"a1","stopReason":"toolUse","usage":{"input":1}}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:04.000Z","message":{"role":"assistant","provider":"p","model":"m2","api":"a1","stopReason":"stop","usage":{"input":1}}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:05.000Z","message":{"role":"user","content":[{"type":"text","text":"two"}]}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:06.000Z","message":{"role":"assistant","provider":"p","model":"m1","api":"a1","stopReason":"stop","usage":{"input":1}}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:07.000Z","message":{"role":"assistant","provider":"p","model":"m1","api":"a1","stopReason":"error","usage":{"input":0}}}),
        ];
        let file = root.join("s1.jsonl");
        std::fs::write(
            &file,
            entries
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let summary = model_usage_at(root);
        let m1 = summary.usage("p", "m1", "a1");
        let m2 = summary.usage("p", "m2", "a1");
        let unused = summary.usage("p", "m3", "a1");
        assert_eq!(m1.count, 2);
        assert_eq!(m2.count, 1);
        assert_eq!(unused.count, 0);
        assert!(m1.tracking_started_unix_secs.is_some());
        assert!(m1.last_used_unix_secs > m2.last_used_unix_secs);

        // Appending another served turn is picked up after the file changes.
        let mut updated = entries.to_vec();
        updated.push(json!({"type":"message","timestamp":"2026-12-31T00:00:08.000Z","message":{"role":"user","content":[{"type":"text","text":"three"}]}}));
        updated.push(json!({"type":"message","timestamp":"2026-12-31T00:00:09.000Z","message":{"role":"assistant","provider":"p","model":"m2","api":"a1","stopReason":"stop","usage":{"input":1}}}));
        std::fs::write(
            &file,
            updated
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        assert_eq!(model_usage_at(root).usage("p", "m2", "a1").count, 2);
    }

    #[test]
    fn timestamp_parses_pi_iso_dates_and_offsets() {
        assert_eq!(
            timestamp_secs(&json!("1970-01-01T00:00:00Z")),
            Some(0)
        );
        assert_eq!(
            timestamp_secs(&json!("2026-12-31T08:00:00.000Z")),
            timestamp_secs(&json!("2026-12-31T08:00:00+00:00"))
        );
        assert_eq!(
            timestamp_secs(&json!("2026-12-31T16:00:00+08:00")),
            timestamp_secs(&json!("2026-12-31T08:00:00Z"))
        );
        assert_eq!(timestamp_secs(&json!(1_798_707_302_422u64)), Some(1_798_707_302));
    }
}
