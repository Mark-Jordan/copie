//! Built-in pi-gui subagents.
//!
//! The extension in `assets/pi-gui-subagents.js` talks to this module over a
//! loopback HTTP control channel. Child sessions are real pi sessions whose
//! header points at their parent (`parentSession`), so they appear in the
//! sidebar and can be opened, resumed, and messaged like any other session.

use super::rpc::PiSpawnOptions;
use super::*;

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) const EXTENSION_SOURCE: &str = include_str!("../../assets/pi-gui-subagents.js");
static EXTENSION_LOCK: Mutex<()> = Mutex::new(());

const CHILD_SYSTEM_PROMPT: &str = "You are a subagent launched by another pi session in pi-gui. \
Work on the task you were given. Your session is visible under the parent session in the sidebar. \
Use the subagent_report tool to send progress updates or questions to the parent session at any time. \
When you finish, reply with a concise final result; it will be delivered to the parent automatically. \
Communicate with the parent session instead of asking the user directly.";

const MAX_LABEL_CHARS: usize = 60;
const MAX_OUTPUT_CHARS: usize = 12_000;

/// Built-in pi agent switches, read from the same config file as Desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentsConfig {
    pub subagents: bool,
    pub swarm: bool,
}

pub(super) fn config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("PI_GUI_CONFIG")
        .or_else(|| std::env::var_os("JCODE_DESKTOP_CONFIG"))
    {
        return PathBuf::from(path);
    }
    state_dir().join("config.toml")
}

pub(super) fn config() -> AgentsConfig {
    config_at(&config_path())
}

fn config_at(path: &Path) -> AgentsConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return AgentsConfig::default();
    };
    let Ok(value) = text.parse::<toml::Value>() else {
        return AgentsConfig::default();
    };
    let table = value
        .get("agents")
        .filter(|value| value.is_table())
        .or_else(|| {
            value
                .get("desktop")
                .and_then(|desktop| desktop.get("agents"))
                .filter(|value| value.is_table())
        });
    let Some(table) = table else {
        return AgentsConfig::default();
    };
    let flag = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_bool)
            .unwrap_or(false)
    };
    AgentsConfig {
        subagents: flag("subagents"),
        swarm: flag("swarm"),
    }
}

pub(super) fn state_dir() -> PathBuf {
    jcode_desktop_model::platform_dirs::state_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("pi-gui"))
}

/// Materialize the embedded extension and return its path for `--extension`.
pub(super) fn ensure_extension() -> Result<PathBuf, String> {
    // Swarm workers start concurrently, and several sessions can launch at
    // once. Serialize the check/write so no pi process reads a partial file.
    let _guard = EXTENSION_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let directory = state_dir().join("extensions");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("could not create extension directory: {error}"))?;
    let path = directory.join("pi-gui-subagents.js");
    let current = fs::read_to_string(&path).ok();
    if current.as_deref() != Some(EXTENSION_SOURCE) {
        fs::write(&path, EXTENSION_SOURCE)
            .map_err(|error| format!("could not write built-in subagent extension: {error}"))?;
    }
    Ok(path)
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}

fn safe_id(id: &str) -> String {
    id.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn metadata_dir() -> PathBuf {
    state_dir().join("subagents")
}

fn meta_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{}.json", safe_id(id)))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SubagentRecord {
    pub session_id: String,
    pub parent_session_id: String,
    pub label: String,
    pub task: String,
    /// `running`, `idle`, `done`, `error`, or `aborted`.
    pub status: String,
    pub last_output: String,
    pub session_file: Option<String>,
    pub cwd: Option<String>,
    pub updated_at_ms: i64,
}

pub(super) fn read_meta_from(directory: &Path, id: &str) -> Option<SubagentRecord> {
    let text = fs::read_to_string(meta_path(directory, id)).ok()?;
    serde_json::from_str(&text).ok()
}

pub(super) fn write_meta_to(directory: &Path, record: &SubagentRecord) -> Result<(), String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("could not create subagent metadata directory: {error}"))?;
    let text = serde_json::to_string_pretty(record)
        .map_err(|error| format!("could not serialize subagent metadata: {error}"))?;
    fs::write(meta_path(directory, &record.session_id), text)
        .map_err(|error| format!("could not write subagent metadata: {error}"))
}

/// Read a child's persisted metadata by session id.
pub(super) fn meta_for(id: &str) -> Option<SubagentRecord> {
    read_meta_from(&metadata_dir(), id)
}

pub(super) fn all_records() -> Vec<SubagentRecord> {
    let Ok(entries) = fs::read_dir(metadata_dir()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                return None;
            }
            let text = fs::read_to_string(&path).ok()?;
            serde_json::from_str::<SubagentRecord>(&text).ok()
        })
        .collect()
}

/// A restarted app has no live child workers. Do not show stale "running".
pub(super) fn reset_stale_running() {
    let directory = metadata_dir();
    for mut record in all_records() {
        if record.status == "running" {
            record.status = "idle".into();
            record.updated_at_ms = now_ms();
            let _ = write_meta_to(&directory, &record);
        }
    }
}

#[derive(Default)]
pub(super) struct SubagentStore {
    entries: Mutex<HashMap<String, SubagentRecord>>,
    pending: Mutex<HashMap<String, VecDeque<String>>>,
}

impl SubagentStore {
    pub(super) fn get(&self, session_id: &str) -> Option<SubagentRecord> {
        if let Some(record) = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(session_id)
            .cloned()
        {
            return Some(record);
        }
        let record = meta_for(session_id)?;
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(session_id.to_string(), record.clone());
        Some(record)
    }

    pub(super) fn put(&self, record: SubagentRecord) {
        let _ = write_meta_to(&metadata_dir(), &record);
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(record.session_id.clone(), record);
    }

    pub(super) fn update_status(
        &self,
        session_id: &str,
        status: &str,
        last_output: Option<String>,
    ) -> Option<SubagentRecord> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut record = entries
            .get(session_id)
            .cloned()
            .or_else(|| meta_for(session_id))?;
        record.status = status.to_string();
        if let Some(output) = last_output {
            record.last_output = truncate_output(&output);
        }
        record.updated_at_ms = now_ms();
        let _ = write_meta_to(&metadata_dir(), &record);
        entries.insert(session_id.to_string(), record.clone());
        Some(record)
    }

    pub(super) fn children_of(&self, parent_session_id: &str) -> Vec<SubagentRecord> {
        let mut records = all_records()
            .into_iter()
            .map(|record| (record.session_id.clone(), record))
            .collect::<HashMap<_, _>>();
        for (id, record) in self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
        {
            records.insert(id.clone(), record.clone());
        }
        let mut children = records
            .into_values()
            .filter(|record| record.parent_session_id == parent_session_id)
            .collect::<Vec<_>>();
        children.sort_by(|a, b| {
            a.updated_at_ms
                .cmp(&b.updated_at_ms)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        children
    }

    pub(super) fn push_pending(&self, parent_session_id: &str, content: String) {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entry(parent_session_id.to_string())
            .or_default()
            .push_back(content);
    }

    pub(super) fn take_pending(&self, session_id: &str) -> Vec<String> {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(session_id)
            .map(|queue| queue.into_iter().collect())
            .unwrap_or_default()
    }
}

fn truncate_output(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text.to_string();
    }
    let mut short = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>();
    short.push_str("\n… (truncated)");
    short
}

fn truncate_label(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_LABEL_CHARS {
        return collapsed;
    }
    collapsed.chars().take(MAX_LABEL_CHARS).collect()
}

fn default_label(task: &str) -> String {
    let collapsed = task.split_whitespace().collect::<Vec<_>>().join(" ");
    let label = truncate_label(&collapsed);
    if label.is_empty() {
        "subagent".into()
    } else {
        label
    }
}

fn param_string(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// State shared by the bridge command loop, worker threads, and control server.
#[derive(Clone)]
pub(super) struct BridgeContext {
    pub workers: SharedWorkers,
    pub updates: UpdateSender,
    pub subagents: Arc<SubagentStore>,
    pub control: ControlInfo,
}

#[derive(Clone, Debug)]
pub(super) struct ControlInfo {
    pub port: u16,
    pub token: String,
}

impl ControlInfo {
    fn disabled() -> Self {
        Self {
            port: 0,
            token: String::new(),
        }
    }
}

#[derive(Clone)]
pub(super) struct SubagentBinding {
    pub parent_session_id: String,
    pub label: String,
    pub child_id: String,
    pub workers: SharedWorkers,
    pub updates: UpdateSender,
    pub store: Arc<SubagentStore>,
}

impl SubagentBinding {
    pub(super) fn refresh_sessions(&self) {
        let _ = self.updates.send(Update::Sessions {
            sessions: sessions::list_sessions(),
        });
    }

    pub(super) fn set_status(&self, status: &str, last_output: Option<String>) {
        self.store
            .update_status(&self.child_id, status, last_output);
        self.refresh_sessions();
    }

    pub(super) fn deliver(&self, content: String) {
        deliver_to_parent(
            &self.workers,
            &self.store,
            &self.parent_session_id,
            content,
        );
    }
}

pub(super) fn binding_for_meta(
    ctx: &BridgeContext,
    meta: &sessions::SessionMeta,
) -> Option<SubagentBinding> {
    let parent_session_id = meta.parent_session_id.clone()?;
    let record = ctx.subagents.get(&meta.id);
    let label = record
        .as_ref()
        .map(|record| record.label.clone())
        .filter(|label| !label.trim().is_empty())
        .or_else(|| meta.name.clone())
        .map(|label| truncate_label(&label))
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| "subagent".into());
    if record.is_none() {
        ctx.subagents.put(SubagentRecord {
            session_id: meta.id.clone(),
            parent_session_id: parent_session_id.clone(),
            label: label.clone(),
            task: String::new(),
            status: "idle".into(),
            last_output: String::new(),
            session_file: Some(meta.path.to_string_lossy().into_owned()),
            cwd: meta.cwd.clone(),
            updated_at_ms: now_ms(),
        });
    }
    Some(SubagentBinding {
        parent_session_id,
        label,
        child_id: meta.id.clone(),
        workers: ctx.workers.clone(),
        updates: ctx.updates.clone(),
        store: ctx.subagents.clone(),
    })
}

/// Common pi options: built-in extension plus the loopback control channel.
/// Child sessions also receive parent identity and their subagent instructions.
pub(super) fn base_options(
    ctx: &BridgeContext,
    binding: Option<&SubagentBinding>,
) -> PiSpawnOptions {
    let mut options = PiSpawnOptions::default();
    match ensure_extension() {
        Ok(path) => options.extension = Some(path),
        Err(error) => eprintln!("pi-gui: {error}"),
    }
    if ctx.control.port != 0 {
        options.env.push((
            "PI_GUI_CONTROL_PORT".into(),
            ctx.control.port.to_string(),
        ));
        options
            .env
            .push(("PI_GUI_CONTROL_TOKEN".into(), ctx.control.token.clone()));
    }
    if let Some(binding) = binding {
        options.env.push((
            "PI_GUI_PARENT_SESSION_ID".into(),
            binding.parent_session_id.clone(),
        ));
        options
            .env
            .push(("PI_GUI_AGENT_LABEL".into(), binding.label.clone()));
        options.append_system_prompt = Some(CHILD_SYSTEM_PROMPT.to_string());
    }
    options
}

pub(super) fn bind_control() -> Result<(TcpListener, ControlInfo), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|error| format!("could not bind subagent control channel: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("could not read subagent control port: {error}"))?
        .port();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let token = format!("{:x}{:x}", nanos, std::process::id());
    Ok((listener, ControlInfo { port, token }))
}

pub(super) fn disabled_control() -> ControlInfo {
    ControlInfo::disabled()
}

pub(super) struct ControlServer {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ControlServer {
    pub(super) fn shutdown(self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle {
            let _ = handle.join();
        }
    }
}

pub(super) fn serve_control(listener: TcpListener, ctx: BridgeContext) -> ControlServer {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let handle = std::thread::Builder::new()
        .name("pi-gui-subagents".into())
        .spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let ctx = ctx.clone();
                        let _ = std::thread::Builder::new()
                            .name("pi-gui-subagent-rpc".into())
                            .spawn(move || {
                                let _ = handle_http(stream, &ctx);
                            });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        })
        .ok();
    ControlServer {
        stop,
        handle,
    }
}

fn handle_http(mut stream: TcpStream, ctx: &BridgeContext) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = stream
            .read(&mut chunk)
            .map_err(|error| format!("control read failed: {error}"))?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break index;
        }
        if buffer.len() > 1024 * 1024 {
            return Ok(());
        }
    };
    let header = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = header.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or_default();
    let path = request_parts.next().unwrap_or_default();
    let mut content_length = 0usize;
    let mut token = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name == "content-length" {
            content_length = value.parse().unwrap_or(0);
        } else if name == "x-pi-gui-token" {
            token = Some(value.to_string());
        }
    }
    if method != "POST" || path != "/rpc" {
        respond_json(&mut stream, 404, json!({"error": "not found"}));
        return Ok(());
    }
    if token.as_deref() != Some(ctx.control.token.as_str()) {
        respond_json(&mut stream, 401, json!({"error": "unauthorized"}));
        return Ok(());
    }
    let body_start = header_end + 4;
    let mut body = buffer[body_start..].to_vec();
    while body.len() < content_length {
        let read = stream
            .read(&mut chunk)
            .map_err(|error| format!("control body read failed: {error}"))?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    let body = &body[..content_length.min(body.len())];
    let request: Value = match serde_json::from_slice(body) {
        Ok(request) => request,
        Err(error) => {
            respond_json(&mut stream, 400, json!({"error": format!("invalid json: {error}")}));
            return Ok(());
        }
    };
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    match handle_rpc(ctx, method, &params) {
        Ok(result) => respond_json(&mut stream, 200, json!({"result": result})),
        Err(error) => respond_json(&mut stream, 400, json!({"error": error})),
    }
    Ok(())
}

fn respond_json(stream: &mut TcpStream, status: u16, payload: Value) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn handle_rpc(ctx: &BridgeContext, method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "config" => {
            let config = config();
            Ok(json!({"subagents": config.subagents, "swarm": config.swarm}))
        }
        "spawn" => spawn_child(ctx, params),
        "send" => send_to_child(ctx, params),
        "status" => child_status(ctx, params),
        "abort" => abort_child(ctx, params),
        "report" => report_to_parent(ctx, params),
        other => Err(format!("unknown subagent control method: {other}")),
    }
}

fn require_child_of(
    ctx: &BridgeContext,
    child_id: &str,
    parent_id: &str,
) -> Result<SubagentRecord, String> {
    let record = ctx
        .subagents
        .get(child_id)
        .ok_or_else(|| format!("unknown subagent session {child_id}"))?;
    if record.parent_session_id != parent_id {
        return Err("that session is not a subagent of this session".into());
    }
    Ok(record)
}

fn spawn_child(ctx: &BridgeContext, params: &Value) -> Result<Value, String> {
    let parent_id = param_string(params, "parent_session_id")
        .ok_or_else(|| "parent_session_id is required".to_string())?;
    let task = param_string(params, "task").ok_or_else(|| "task is required".to_string())?;
    let label = param_string(params, "label")
        .map(|label| truncate_label(&label))
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| default_label(&task));
    let parent_file = param_string(params, "parent_session_file")
        .map(PathBuf::from)
        .or_else(|| sessions::find_session(&parent_id).map(|meta| meta.path))
        .ok_or_else(|| "parent session file is required".to_string())?;
    if !parent_file.is_file() {
        return Err(format!(
            "parent session file is not on disk yet: {}",
            parent_file.display()
        ));
    }
    let parent_meta = sessions::find_session(&parent_id);
    let cwd = param_string(params, "cwd")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| {
            parent_meta
                .as_ref()
                .and_then(|meta| meta.cwd.as_deref())
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
        })
        .unwrap_or_else(default_cwd);
    let launch = PiLaunch::resolve()?;
    let extension = ensure_extension()?;
    let mut options = base_options(ctx, None);
    options.extension = Some(extension);
    options.env.push(("PI_GUI_PARENT_SESSION_ID".into(), parent_id.clone()));
    options.env.push(("PI_GUI_AGENT_LABEL".into(), label.clone()));
    options.append_system_prompt = Some(CHILD_SYSTEM_PROMPT.to_string());
    options.model = param_string(params, "model");
    options.thinking = param_string(params, "thinking");
    let rpc = PiRpc::spawn_with(&launch, &cwd, None, &options)?;
    let initial = match fetch_state(&rpc) {
        Ok(state) => state,
        Err(error) => {
            rpc.shutdown();
            return Err(error);
        }
    };
    let _ = initial;
    let parent_path = parent_file.to_string_lossy().into_owned();
    let created = match rpc.request(
        json!({"type": "new_session", "parentSession": parent_path}),
        Duration::from_secs(20),
    ) {
        Ok(result) => result,
        Err(error) => {
            rpc.shutdown();
            return Err(error);
        }
    };
    if created.get("cancelled").and_then(Value::as_bool) == Some(true) {
        rpc.shutdown();
        return Err("pi cancelled the new child session".into());
    }
    let state = match fetch_state(&rpc) {
        Ok(state) => state,
        Err(error) => {
            rpc.shutdown();
            return Err(error);
        }
    };
    let Some(child_id) = state.get("sessionId").and_then(Value::as_str).map(str::to_string) else {
        rpc.shutdown();
        return Err("pi did not report a child session id".into());
    };
    let child_file = state
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Err(error) = rpc.request_default(json!({"type": "set_session_name", "name": label})) {
        eprintln!("pi-gui: could not name subagent {child_id}: {error}");
    }
    let record = SubagentRecord {
        session_id: child_id.clone(),
        parent_session_id: parent_id.clone(),
        label: label.clone(),
        task: task.clone(),
        status: "running".into(),
        last_output: String::new(),
        session_file: child_file,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        updated_at_ms: now_ms(),
    };
    ctx.subagents.put(record);
    let (tx, rx) = channel();
    lock_workers(&ctx.workers).insert(child_id.clone(), tx.clone());
    let binding = SubagentBinding {
        parent_session_id: parent_id.clone(),
        label: label.clone(),
        child_id: child_id.clone(),
        workers: ctx.workers.clone(),
        updates: ctx.updates.clone(),
        store: ctx.subagents.clone(),
    };
    let worker_id = child_id.clone();
    let worker_ctx = ctx.clone();
    let worker_binding = binding.clone();
    if let Err(error) = std::thread::Builder::new()
        .name(format!("pi-session-{child_id}"))
        .spawn(move || {
            session_worker(
                &worker_id,
                rpc,
                Some(state),
                rx,
                worker_ctx,
                Some(worker_binding),
            );
        })
    {
        lock_workers(&ctx.workers).remove(&child_id);
        ctx.subagents.update_status(&child_id, "error", Some(format!("worker failed: {error}")));
        return Err(format!("could not start subagent worker: {error}"));
    }
    let prompt = format!("Task from the parent session:\n\n{task}");
    let (reply_tx, reply_rx) = channel();
    if tx
        .send(PiSessionCommand::Inject {
            content: prompt,
            mode: InjectMode::Auto,
            display: true,
            reply: Some(reply_tx),
        })
        .is_err()
    {
        return Err("subagent worker stopped before accepting the task".into());
    }
    match reply_rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(format!("subagent could not accept the task: {error}")),
        Err(_) => return Err("timed out waiting for the subagent to accept the task".into()),
    }
    binding.refresh_sessions();
    Ok(json!({"session_id": child_id, "label": label, "status": "running"}))
}

/// Start a worker for an existing session file. Returns once the worker
/// thread owns the pi process; the worker itself announces connection state.
pub(super) fn start_resume(ctx: &BridgeContext, session_id: &str) -> Result<(), String> {
    let launch = PiLaunch::resolve()?;
    let meta = sessions::find_session(session_id)
        .ok_or_else(|| format!("session file not found for {session_id}"))?;
    let cwd = meta
        .cwd
        .as_deref()
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(default_cwd);
    let binding = binding_for_meta(ctx, &meta);
    let options = base_options(ctx, binding.as_ref());
    let rpc = PiRpc::spawn_with(&launch, &cwd, Some(&meta.path), &options)?;
    let (tx, rx) = channel();
    lock_workers(&ctx.workers).insert(session_id.to_string(), tx);
    let ctx_thread = ctx.clone();
    let worker_id = session_id.to_string();
    std::thread::Builder::new()
        .name(format!("pi-session-{session_id}"))
        .spawn(move || {
            session_worker(&worker_id, rpc, None, rx, ctx_thread, binding);
        })
        .map_err(|error| format!("could not start session worker: {error}"))?;
    Ok(())
}

fn inject_to_worker(
    ctx: &BridgeContext,
    session_id: &str,
    content: String,
    mode: InjectMode,
    display: bool,
) -> Result<(), String> {
    let send = |content: String| -> Result<(), String> {
        let (reply_tx, reply_rx) = channel();
        let command = PiSessionCommand::Inject {
            content,
            mode,
            display,
            reply: Some(reply_tx),
        };
        if !route(&ctx.workers, session_id, command) {
            return Err("session is not connected".into());
        }
        reply_rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| "timed out waiting for pi to accept the message".to_string())?
    };
    match send(content.clone()) {
        Ok(()) => Ok(()),
        Err(error) if error == "session is not connected" => {
            start_resume(ctx, session_id)?;
            send(content)
        }
        Err(error) => Err(error),
    }
}

fn send_to_child(ctx: &BridgeContext, params: &Value) -> Result<Value, String> {
    let parent_id = param_string(params, "parent_session_id")
        .ok_or_else(|| "parent_session_id is required".to_string())?;
    let child_id = param_string(params, "session_id")
        .ok_or_else(|| "session_id is required".to_string())?;
    let message =
        param_string(params, "message").ok_or_else(|| "message is required".to_string())?;
    require_child_of(ctx, &child_id, &parent_id)?;
    let mode = match param_string(params, "mode").as_deref() {
        Some("followUp" | "followup" | "follow_up") => InjectMode::FollowUp,
        Some("steer") | None => InjectMode::Steer,
        Some(other) => return Err(format!("unknown delivery mode: {other}")),
    };
    let content = format!("[Message from parent session]\n{message}");
    inject_to_worker(ctx, &child_id, content, mode, true)?;
    Ok(json!({"session_id": child_id, "status": "accepted"}))
}

fn abort_child(ctx: &BridgeContext, params: &Value) -> Result<Value, String> {
    let parent_id = param_string(params, "parent_session_id")
        .ok_or_else(|| "parent_session_id is required".to_string())?;
    let child_id = param_string(params, "session_id")
        .ok_or_else(|| "session_id is required".to_string())?;
    require_child_of(ctx, &child_id, &parent_id)?;
    if route(&ctx.workers, &child_id, PiSessionCommand::Cancel) {
        return Ok(json!({"session_id": child_id, "status": "abort_requested"}));
    }
    ctx.subagents
        .update_status(&child_id, "aborted", None);
    let _ = ctx.updates.send(Update::Sessions {
        sessions: sessions::list_sessions(),
    });
    Ok(json!({"session_id": child_id, "status": "not_running"}))
}

fn report_to_parent(ctx: &BridgeContext, params: &Value) -> Result<Value, String> {
    let child_id = param_string(params, "session_id")
        .ok_or_else(|| "session_id is required".to_string())?;
    let message =
        param_string(params, "message").ok_or_else(|| "message is required".to_string())?;
    let record = ctx.subagents.get(&child_id);
    let parent_id = record
        .as_ref()
        .map(|record| record.parent_session_id.clone())
        .or_else(|| param_string(params, "parent_session_id"))
        .ok_or_else(|| "parent session is unknown for this subagent".to_string())?;
    let label = record
        .as_ref()
        .map(|record| record.label.clone())
        .filter(|label| !label.trim().is_empty())
        .or_else(|| param_string(params, "label"))
        .unwrap_or_else(|| "subagent".into());
    let kind = param_string(params, "kind").unwrap_or_else(|| "progress".into());
    let content = format!("[subagent \"{label}\" {kind}]\n{message}");
    if let Some(record) = record.as_ref() {
        let _ = ctx
            .subagents
            .update_status(&child_id, &record.status, Some(message.clone()));
        let _ = ctx.updates.send(Update::Sessions {
            sessions: sessions::list_sessions(),
        });
    }
    deliver_to_parent(&ctx.workers, &ctx.subagents, &parent_id, content);
    Ok(json!({"delivered": true, "parent_session_id": parent_id}))
}

fn child_status(ctx: &BridgeContext, params: &Value) -> Result<Value, String> {
    let parent_id = param_string(params, "parent_session_id");
    if let Some(session_id) = param_string(params, "session_id") {
        let record = ctx
            .subagents
            .get(&session_id)
            .ok_or_else(|| format!("unknown subagent session {session_id}"))?;
        if let Some(parent) = parent_id
            && record.parent_session_id != parent
        {
            return Err("that session is not a subagent of this session".into());
        }
        return Ok(json!({"child": record}));
    }
    let parent_id = parent_id.ok_or_else(|| "parent_session_id is required".to_string())?;
    let children = ctx.subagents.children_of(&parent_id);
    Ok(json!({"children": children}))
}

pub(super) fn deliver_to_parent(
    workers: &SharedWorkers,
    store: &Arc<SubagentStore>,
    parent_session_id: &str,
    content: String,
) {
    let command = PiSessionCommand::Inject {
        content: content.clone(),
        mode: InjectMode::FollowUp,
        display: true,
        reply: None,
    };
    if route(workers, parent_session_id, command) {
        return;
    }
    store.push_pending(parent_session_id, content);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_off_and_reads_both_layouts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        assert_eq!(config_at(&path), AgentsConfig::default());
        fs::write(&path, "[agents]\nsubagents = true\nswarm = false\n").unwrap();
        assert_eq!(
            config_at(&path),
            AgentsConfig {
                subagents: true,
                swarm: false
            }
        );
        fs::write(
            &path,
            "[desktop.agents]\nsubagents = false\nswarm = true\n",
        )
        .unwrap();
        assert_eq!(
            config_at(&path),
            AgentsConfig {
                subagents: false,
                swarm: true
            }
        );
        fs::write(&path, "not toml = [").unwrap();
        assert_eq!(config_at(&path), AgentsConfig::default());
    }

    #[test]
    fn metadata_round_trips_and_lists_children() {
        let directory = tempfile::tempdir().unwrap();
        let record = SubagentRecord {
            session_id: "child-1".into(),
            parent_session_id: "parent".into(),
            label: "Check tests".into(),
            task: "Run tests".into(),
            status: "running".into(),
            last_output: "starting".into(),
            session_file: Some("/tmp/child.jsonl".into()),
            cwd: Some("/tmp".into()),
            updated_at_ms: 10,
        };
        write_meta_to(directory.path(), &record).unwrap();
        let read = read_meta_from(directory.path(), "child-1").unwrap();
        assert_eq!(read.session_id, "child-1");
        assert_eq!(read.label, "Check tests");
        assert_eq!(read.status, "running");
    }

    #[test]
    fn labels_are_compact_and_bounded() {
        assert_eq!(default_label("  fix\n the   tests  "), "fix the tests");
        assert_eq!(truncate_label(&"a".repeat(100)).chars().count(), MAX_LABEL_CHARS);
        assert_eq!(default_label("   "), "subagent");
    }

    #[test]
    fn pending_reports_queue_until_the_parent_is_ready() {
        let store = SubagentStore::default();
        store.push_pending("parent", "one".into());
        store.push_pending("parent", "two".into());
        assert_eq!(store.take_pending("parent"), vec!["one", "two"]);
        assert!(store.take_pending("parent").is_empty());
    }
}
