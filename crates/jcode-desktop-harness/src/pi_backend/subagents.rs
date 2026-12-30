//! Built-in pi-gui subagents.
//!
//! The extension in `assets/pi-gui-subagents.js` talks to this module over a
//! loopback HTTP control channel. Child sessions are real pi sessions whose
//! header points at their parent (`parentSession`), so they appear in the
//! sidebar and can be opened, resumed, and messaged like any other session.

use super::rpc::PiSpawnOptions;
use super::*;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) const EXTENSION_SOURCE: &str = include_str!("../../assets/pi-gui-subagents.js");
const BASH_EXTENSION_SOURCE: &str = include_str!("../../assets/pi-gui-bash.js");
static EXTENSION_LOCK: Mutex<()> = Mutex::new(());

const CHILD_SYSTEM_PROMPT: &str = "You are a subagent launched by another pi session in pi-gui. \
Work on the task you were given. Your session is visible under the parent session in the sidebar. \
Use the subagent_report tool to send progress updates or questions to the parent session at any time. \
When you finish, reply with a concise final result; it will be delivered to the parent automatically. \
Communicate with the parent session instead of asking the user directly.";

const MAX_LABEL_CHARS: usize = 60;
const MAX_OUTPUT_CHARS: usize = 12_000;
const MAX_REPORT_CHARS: usize = 4_000;
const MAX_CHILDREN_PER_PARENT: usize = 4;
const MAX_CHILDREN_GLOBAL: usize = 6;
const SWARM_MAX_TASKS: usize = 4;
const SESSION_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
const ABORT_CONVERGE_TIMEOUT: Duration = Duration::from_secs(3);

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

/// Materialize the embedded extensions and return their paths for `--extension`.
pub(super) fn ensure_extensions() -> Result<Vec<PathBuf>, String> {
    // Swarm workers start concurrently, and several sessions can launch at
    // once. Serialize the check/write so no pi process reads a partial file.
    let _guard = EXTENSION_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let directory = state_dir().join("extensions");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("could not create extension directory: {error}"))?;
    let mut paths = Vec::new();
    for (name, source) in [
        ("pi-gui-subagents.js", EXTENSION_SOURCE),
        ("pi-gui-bash.js", BASH_EXTENSION_SOURCE),
    ] {
        let path = directory.join(name);
        let current = fs::read_to_string(&path).ok();
        if current.as_deref() != Some(source) {
            fs::write(&path, source)
                .map_err(|error| format!("could not write built-in extension {name}: {error}"))?;
        }
        paths.push(path);
    }
    Ok(paths)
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
#[serde(default)]
pub struct SubagentRecord {
    pub session_id: String,
    pub parent_session_id: String,
    pub label: String,
    pub task: String,
    /// `running`, `idle`, `blocked`, `done`, `error`, `aborted`, `stopped`, or `crashed`.
    pub status: String,
    pub last_output: String,
    pub session_file: Option<String>,
    pub cwd: Option<String>,
    pub updated_at_ms: i64,
    /// The swarm board this worker belongs to, when it was started by `swarm`.
    pub swarm_id: Option<String>,
    /// The board task id for this worker.
    pub task_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SwarmRecord {
    pub swarm_id: String,
    pub parent_session_id: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub tasks: Vec<SwarmTask>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SwarmTask {
    pub id: String,
    pub label: String,
    pub task: String,
    /// `pending`, `running`, `blocked`, `done`, `error`, `aborted`, `stopped`, or `crashed`.
    pub status: String,
    pub owner: Option<String>,
    pub session_id: Option<String>,
    pub dependencies: Vec<String>,
    pub messages: Vec<SwarmMessage>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SwarmMessage {
    pub session_id: String,
    pub label: String,
    pub kind: String,
    pub message: String,
    pub at_ms: i64,
}

pub(super) fn is_terminal_status(status: &str) -> bool {
    matches!(status, "done" | "error" | "aborted" | "stopped" | "crashed")
}

fn is_active_status(status: &str) -> bool {
    !is_terminal_status(status)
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
    all_records_from(&metadata_dir())
}

fn all_records_from(directory: &Path) -> Vec<SubagentRecord> {
    let Ok(entries) = fs::read_dir(directory) else {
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

fn swarm_path(directory: &Path, id: &str) -> PathBuf {
    directory
        .join("swarms")
        .join(format!("{}.json", safe_id(id)))
}

fn read_swarm_from(directory: &Path, id: &str) -> Option<SwarmRecord> {
    let text = fs::read_to_string(swarm_path(directory, id)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_swarm_to(directory: &Path, record: &SwarmRecord) -> Result<(), String> {
    let path = swarm_path(directory, &record.swarm_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create swarm board directory: {error}"))?;
    }
    let text = serde_json::to_string_pretty(record)
        .map_err(|error| format!("could not serialize swarm board: {error}"))?;
    fs::write(path, text).map_err(|error| format!("could not write swarm board: {error}"))
}

fn all_swarms_from(directory: &Path) -> Vec<SwarmRecord> {
    let Ok(entries) = fs::read_dir(directory.join("swarms")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                return None;
            }
            let text = fs::read_to_string(path).ok()?;
            serde_json::from_str::<SwarmRecord>(&text).ok()
        })
        .collect()
}

fn pending_path(directory: &Path, parent_session_id: &str) -> PathBuf {
    directory
        .join("pending")
        .join(format!("{}.json", safe_id(parent_session_id)))
}

fn read_pending_from(directory: &Path, parent_session_id: &str) -> VecDeque<String> {
    fs::read_to_string(pending_path(directory, parent_session_id))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .map(VecDeque::from)
        .unwrap_or_default()
}

fn write_pending_to(
    directory: &Path,
    parent_session_id: &str,
    queue: &VecDeque<String>,
) -> Result<(), String> {
    let path = pending_path(directory, parent_session_id);
    if queue.is_empty() {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("could not remove pending reports: {error}")),
        };
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create pending report directory: {error}"))?;
    }
    let text = serde_json::to_string_pretty(&queue.iter().collect::<Vec<_>>())
        .map_err(|error| format!("could not serialize pending reports: {error}"))?;
    fs::write(path, text).map_err(|error| format!("could not write pending reports: {error}"))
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

pub(super) struct SubagentStore {
    directory: PathBuf,
    entries: Mutex<HashMap<String, SubagentRecord>>,
    pending: Mutex<HashMap<String, VecDeque<String>>>,
    swarms: Mutex<HashMap<String, SwarmRecord>>,
    refresh_gate: RefreshGate,
    spawn_gate: Mutex<()>,
}

impl Default for SubagentStore {
    fn default() -> Self {
        Self::with_directory(metadata_dir())
    }
}

impl SubagentStore {
    pub(super) fn with_directory(directory: PathBuf) -> Self {
        Self {
            directory,
            entries: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            swarms: Mutex::new(HashMap::new()),
            refresh_gate: RefreshGate::default(),
            spawn_gate: Mutex::new(()),
        }
    }

    pub(super) fn lock_spawn(&self) -> std::sync::MutexGuard<'_, ()> {
        self.spawn_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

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
        let record = read_meta_from(&self.directory, session_id)?;
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(session_id.to_string(), record.clone());
        Some(record)
    }

    pub(super) fn put(&self, record: SubagentRecord) {
        let _ = write_meta_to(&self.directory, &record);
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
            .or_else(|| read_meta_from(&self.directory, session_id))?;
        // A blocked worker is still inside the same turn; a late agent_start
        // event from that turn must not clear the blocked state.
        record.status = if status == "running" && record.status == "blocked" {
            "blocked".to_string()
        } else {
            status.to_string()
        };
        if let Some(output) = last_output {
            record.last_output = truncate_output(&output);
        }
        record.updated_at_ms = now_ms();
        let _ = write_meta_to(&self.directory, &record);
        entries.insert(session_id.to_string(), record.clone());
        Some(record)
    }

    pub(super) fn update_child_status(
        &self,
        session_id: &str,
        status: &str,
        last_output: Option<String>,
    ) -> Option<SubagentRecord> {
        let record = self.update_status(session_id, status, last_output)?;
        let record_status = record.status.clone();
        if let (Some(swarm_id), Some(task_id)) =
            (record.swarm_id.as_deref(), record.task_id.as_deref())
        {
            self.update_swarm(swarm_id, |swarm| {
                if let Some(task) = swarm.tasks.iter_mut().find(|task| task.id == task_id) {
                    task.status = record_status;
                    if task.owner.is_none() {
                        task.owner = Some(session_id.to_string());
                    }
                }
            });
        }
        Some(record)
    }

    pub(super) fn children_of(&self, parent_session_id: &str) -> Vec<SubagentRecord> {
        let mut records = all_records_from(&self.directory)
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

    fn all_records_merged(&self) -> Vec<SubagentRecord> {
        let mut records = all_records_from(&self.directory)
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
        records.into_values().collect()
    }

    pub(super) fn ensure_spawn_allowed(&self, parent_session_id: &str) -> Result<(), String> {
        let active_parent = self
            .children_of(parent_session_id)
            .into_iter()
            .filter(|record| is_active_status(&record.status))
            .count();
        if active_parent >= MAX_CHILDREN_PER_PARENT {
            return Err(format!(
                "subagent limit reached: this session already has {active_parent} active subagents (max {MAX_CHILDREN_PER_PARENT})"
            ));
        }
        let active_total = self
            .all_records_merged()
            .into_iter()
            .filter(|record| is_active_status(&record.status))
            .count();
        if active_total >= MAX_CHILDREN_GLOBAL {
            return Err(format!(
                "global subagent limit reached: {active_total} active subagents (max {MAX_CHILDREN_GLOBAL})"
            ));
        }
        Ok(())
    }

    pub(super) fn refresh_sessions(self: &Arc<Self>, updates: UpdateSender) {
        match self.refresh_gate.plan(Instant::now()) {
            RefreshPlan::Now => send_sessions(&updates),
            RefreshPlan::Coalesced => {}
            RefreshPlan::Later => {
                let store = self.clone();
                let _ = std::thread::Builder::new()
                    .name("pi-gui-sessions-refresh".into())
                    .spawn(move || {
                        loop {
                            match store.refresh_gate.take_scheduled(Instant::now()) {
                                None => {
                                    send_sessions(&updates);
                                    break;
                                }
                                Some(wait) => std::thread::sleep(wait),
                            }
                        }
                        store.refresh_gate.clear_scheduled();
                    });
            }
        }
    }

    pub(super) fn put_swarm(&self, record: SwarmRecord) {
        let _ = write_swarm_to(&self.directory, &record);
        self.swarms
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(record.swarm_id.clone(), record);
    }

    pub(super) fn get_swarm(&self, swarm_id: &str) -> Option<SwarmRecord> {
        if let Some(record) = self
            .swarms
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(swarm_id)
            .cloned()
        {
            return Some(record);
        }
        let record = read_swarm_from(&self.directory, swarm_id)?;
        self.swarms
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(swarm_id.to_string(), record.clone());
        Some(record)
    }

    pub(super) fn update_swarm(
        &self,
        swarm_id: &str,
        update: impl FnOnce(&mut SwarmRecord),
    ) -> Option<SwarmRecord> {
        let mut swarms = self
            .swarms
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut record = swarms
            .get(swarm_id)
            .cloned()
            .or_else(|| read_swarm_from(&self.directory, swarm_id))?;
        update(&mut record);
        record.updated_at_ms = now_ms();
        let _ = write_swarm_to(&self.directory, &record);
        swarms.insert(swarm_id.to_string(), record.clone());
        Some(record)
    }

    pub(super) fn swarms_for(&self, parent_session_id: &str) -> Vec<SwarmRecord> {
        let mut records = all_swarms_from(&self.directory)
            .into_iter()
            .map(|record| (record.swarm_id.clone(), record))
            .collect::<HashMap<_, _>>();
        for (id, record) in self
            .swarms
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
        {
            records.insert(id.clone(), record.clone());
        }
        let mut boards = records
            .into_values()
            .filter(|record| record.parent_session_id == parent_session_id)
            .collect::<Vec<_>>();
        boards.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.swarm_id.cmp(&b.swarm_id))
        });
        boards
    }

    pub(super) fn push_pending(&self, parent_session_id: &str, content: String) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let queue = pending
            .entry(parent_session_id.to_string())
            .or_insert_with(|| read_pending_from(&self.directory, parent_session_id));
        queue.push_back(content);
        let _ = write_pending_to(&self.directory, parent_session_id, queue);
    }

    pub(super) fn take_pending(&self, session_id: &str) -> Vec<String> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let queue = pending.remove(session_id).or_else(|| {
            let queue = read_pending_from(&self.directory, session_id);
            (!queue.is_empty()).then_some(queue)
        });
        let Some(queue) = queue else {
            return Vec::new();
        };
        let _ = write_pending_to(&self.directory, session_id, &VecDeque::new());
        queue.into_iter().collect()
    }
}

enum RefreshPlan {
    Now,
    Later,
    Coalesced,
}

#[derive(Default)]
struct RefreshGate {
    last: Mutex<Option<Instant>>,
    scheduled: AtomicBool,
}

impl RefreshGate {
    fn plan(&self, now: Instant) -> RefreshPlan {
        let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
        let due = last.map_or(now, |last| last + SESSION_REFRESH_INTERVAL);
        if due <= now {
            *last = Some(now);
            return RefreshPlan::Now;
        }
        if self.scheduled.swap(true, Ordering::SeqCst) {
            return RefreshPlan::Coalesced;
        }
        RefreshPlan::Later
    }

    fn take_scheduled(&self, now: Instant) -> Option<Duration> {
        let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
        let due = last.map_or(now, |last| last + SESSION_REFRESH_INTERVAL);
        if due <= now {
            *last = Some(now);
            None
        } else {
            Some(due.saturating_duration_since(now))
        }
    }

    fn clear_scheduled(&self) {
        self.scheduled.store(false, Ordering::SeqCst);
    }
}

fn send_sessions(updates: &UpdateSender) {
    let _ = updates.send(Update::Sessions {
        sessions: sessions::list_sessions(),
    });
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

fn truncate_report(text: &str) -> String {
    truncate_report_to(text, MAX_REPORT_CHARS)
}

fn truncate_report_to(text: &str, limit: usize) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let tail: String = text.chars().skip(count - limit).collect();
    format!(
        "… (showing the last {limit} characters; use subagent_status for the full content)\n{tail}"
    )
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
    pub watched: SharedWatched,
    pub updates: UpdateSender,
    pub subagents: Arc<SubagentStore>,
    pub control: ControlInfo,
    pub starting: Arc<Mutex<HashSet<String>>>,
}

#[derive(Clone, Debug)]
pub(super) struct ControlInfo {
    pub port: u16,
    tokens: Arc<Mutex<HashMap<String, String>>>,
    next_token: Arc<AtomicU64>,
}

impl ControlInfo {
    fn disabled() -> Self {
        Self {
            port: 0,
            tokens: Arc::new(Mutex::new(HashMap::new())),
            next_token: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(super) fn issue_token(&self) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let sequence = self.next_token.fetch_add(1, Ordering::Relaxed);
        let token = format!("{:x}-{:x}-{:x}", nanos, std::process::id(), sequence);
        self.tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(token.clone(), String::new());
        token
    }

    pub(super) fn bind_token(&self, token: &str, session_id: &str) {
        self.tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(token.to_string(), session_id.to_string());
    }

    pub(super) fn revoke_token(&self, token: &str) {
        self.tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(token);
    }

    pub(super) fn revoke_session(&self, session_id: &str) {
        self.tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, bound| bound != session_id);
    }

    pub(super) fn session_for_token(&self, token: &str) -> Option<String> {
        self.tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(token)
            .cloned()
    }
}

pub(super) struct SessionStartGuard {
    starting: Arc<Mutex<HashSet<String>>>,
    session_id: String,
}

impl Drop for SessionStartGuard {
    fn drop(&mut self) {
        self.starting
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.session_id);
    }
}

pub(super) fn begin_session_start(
    ctx: &BridgeContext,
    session_id: &str,
) -> Option<SessionStartGuard> {
    let mut starting = ctx
        .starting
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !starting.insert(session_id.to_string()) {
        return None;
    }
    Some(SessionStartGuard {
        starting: ctx.starting.clone(),
        session_id: session_id.to_string(),
    })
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
        self.store.refresh_sessions(self.updates.clone());
    }

    pub(super) fn set_status(&self, status: &str, last_output: Option<String>) {
        self.store
            .update_child_status(&self.child_id, status, last_output);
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

    pub(super) fn deliver_report(&self, status: &str, detail: &str) {
        self.deliver(tr_fmt(
            "[subagent \"{}\" {}]\n{}",
            &[&self.label, status, &truncate_report(detail)],
        ));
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
            swarm_id: None,
            task_id: None,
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
    session_token: &str,
) -> PiSpawnOptions {
    let mut options = PiSpawnOptions::default();
    // pi must read and write only pi-gui's own agent directory, never the
    // stock `~/.pi/agent`. Setting the variables also overrides any inherited
    // values from the shell that launched the desktop.
    options.env.push((
        "PI_CODING_AGENT_DIR".into(),
        jcode_desktop_model::providers::agent_dir()
            .to_string_lossy()
            .into_owned(),
    ));
    options.env.push((
        "PI_CODING_AGENT_SESSION_DIR".into(),
        super::sessions::sessions_dir()
            .to_string_lossy()
            .into_owned(),
    ));
    match ensure_extensions() {
        Ok(paths) => options.extensions = paths,
        Err(error) => eprintln!("pi-gui: {error}"),
    }
    if ctx.control.port != 0 {
        options.env.push((
            "PI_GUI_CONTROL_PORT".into(),
            ctx.control.port.to_string(),
        ));
        options.env.push((
            "PI_GUI_SESSION_TOKEN".into(),
            session_token.to_string(),
        ));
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
    Ok((
        listener,
        ControlInfo {
            port,
            tokens: Arc::new(Mutex::new(HashMap::new())),
            next_token: Arc::new(AtomicU64::new(0)),
        },
    ))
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
    let Some(caller_session_id) = token
        .as_deref()
        .and_then(|token| ctx.control.session_for_token(token))
    else {
        respond_json(&mut stream, 401, json!({"error": "unauthorized"}));
        return Ok(());
    };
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
    match handle_rpc(ctx, &caller_session_id, method, &params) {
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

fn handle_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    match method {
        "config" => {
            let config = config();
            Ok(json!({"subagents": config.subagents, "swarm": config.swarm}))
        }
        "spawn" => spawn_child(ctx, caller_session_id, params),
        "swarm" => swarm_spawn(ctx, caller_session_id, params),
        "send" => send_to_child(ctx, caller_session_id, params),
        "status" => child_status(ctx, caller_session_id, params),
        "abort" => abort_child(ctx, caller_session_id, params),
        "report" => report_to_parent(ctx, caller_session_id, params),
        "swarm_post" => post_to_swarm(ctx, caller_session_id, params),
        other => Err(format!("unknown subagent control method: {other}")),
    }
}

fn require_caller(caller_session_id: &str) -> Result<&str, String> {
    if caller_session_id.trim().is_empty() {
        Err("control token is not bound to a session".into())
    } else {
        Ok(caller_session_id)
    }
}

fn require_parent_caller<'a>(
    caller_session_id: &'a str,
    params: &Value,
) -> Result<&'a str, String> {
    let caller = require_caller(caller_session_id)?;
    if let Some(reported) = param_string(params, "parent_session_id")
        && reported != caller
    {
        return Err("parent_session_id does not match the calling session".into());
    }
    Ok(caller)
}

fn require_session_param_matches(caller_session_id: &str, params: &Value) -> Result<(), String> {
    if let Some(reported) = param_string(params, "session_id")
        && reported != caller_session_id
    {
        return Err("session_id does not match the calling session".into());
    }
    Ok(())
}

fn validate_root_parent(
    meta: &sessions::SessionMeta,
    record: Option<&SubagentRecord>,
) -> Result<(), String> {
    if meta.parent_session_id.is_some() || record.is_some() {
        Err("subagents can only be started by a root session".into())
    } else {
        Ok(())
    }
}

fn ensure_root_parent(
    ctx: &BridgeContext,
    parent_id: &str,
) -> Result<sessions::SessionMeta, String> {
    let meta = sessions::find_session(parent_id)
        .ok_or_else(|| format!("parent session file not found for {parent_id}"))?;
    validate_root_parent(&meta, ctx.subagents.get(parent_id).as_ref())?;
    Ok(meta)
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

fn spawn_child(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let parent_id = require_parent_caller(caller_session_id, params)?;
    let record = spawn_child_inner(ctx, parent_id, params, None)?;
    Ok(json!({
        "session_id": record.session_id,
        "label": record.label,
        "status": record.status,
        "swarm_id": record.swarm_id,
        "task_id": record.task_id,
    }))
}

fn spawn_child_inner(
    ctx: &BridgeContext,
    parent_id: &str,
    params: &Value,
    swarm_link: Option<(&str, &str)>,
) -> Result<SubagentRecord, String> {
    let task = param_string(params, "task").ok_or_else(|| "task is required".to_string())?;
    let label = param_string(params, "label")
        .map(|label| truncate_label(&label))
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| default_label(&task));
    let parent_meta = ensure_root_parent(ctx, parent_id)?;
    let parent_file = parent_meta.path.clone();
    let _spawn_guard = ctx.subagents.lock_spawn();
    ctx.subagents.ensure_spawn_allowed(parent_id)?;
    let cwd = param_string(params, "cwd")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| {
            parent_meta
                .cwd
                .as_deref()
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
        })
        .unwrap_or_else(default_cwd);
    let launch = PiLaunch::resolve()?;
    let extensions = ensure_extensions()?;
    let session_token = ctx.control.issue_token();
    let mut options = base_options(ctx, None, &session_token);
    options.extensions = extensions;
    options.env.push((
        "PI_GUI_PARENT_SESSION_ID".into(),
        parent_id.to_string(),
    ));
    options.env.push(("PI_GUI_AGENT_LABEL".into(), label.clone()));
    if let Some((swarm_id, task_id)) = swarm_link {
        options
            .env
            .push(("PI_GUI_SWARM_ID".into(), swarm_id.to_string()));
        options
            .env
            .push(("PI_GUI_SWARM_TASK_ID".into(), task_id.to_string()));
    }
    options.append_system_prompt = Some(CHILD_SYSTEM_PROMPT.to_string());
    options.model = param_string(params, "model");
    options.thinking = param_string(params, "thinking");
    let rpc = match PiRpc::spawn_with(&launch, &cwd, None, &options) {
        Ok(rpc) => rpc,
        Err(error) => {
            ctx.control.revoke_token(&session_token);
            return Err(error);
        }
    };
    let initial = match fetch_state(&rpc) {
        Ok(state) => state,
        Err(error) => {
            rpc.shutdown();
            ctx.control.revoke_token(&session_token);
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
            ctx.control.revoke_token(&session_token);
            return Err(error);
        }
    };
    if created.get("cancelled").and_then(Value::as_bool) == Some(true) {
        rpc.shutdown();
        ctx.control.revoke_token(&session_token);
        return Err("pi cancelled the new child session".into());
    }
    let state = match fetch_state(&rpc) {
        Ok(state) => state,
        Err(error) => {
            rpc.shutdown();
            ctx.control.revoke_token(&session_token);
            return Err(error);
        }
    };
    let Some(child_id) = state.get("sessionId").and_then(Value::as_str).map(str::to_string) else {
        rpc.shutdown();
        ctx.control.revoke_token(&session_token);
        return Err("pi did not report a child session id".into());
    };
    ctx.control.bind_token(&session_token, &child_id);
    let child_file = state
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Err(error) = rpc.request_default(json!({"type": "set_session_name", "name": label})) {
        eprintln!("pi-gui: could not name subagent {child_id}: {error}");
    }
    let record = SubagentRecord {
        session_id: child_id.clone(),
        parent_session_id: parent_id.to_string(),
        label: label.clone(),
        task: task.clone(),
        status: "running".into(),
        last_output: String::new(),
        session_file: child_file,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        updated_at_ms: now_ms(),
        swarm_id: swarm_link.map(|(swarm_id, _)| swarm_id.to_string()),
        task_id: swarm_link.map(|(_, task_id)| task_id.to_string()),
    };
    ctx.subagents.put(record.clone());
    let (tx, rx) = channel();
    let binding = SubagentBinding {
        parent_session_id: parent_id.to_string(),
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
        let reason = format!("worker failed to start: {error}");
        ctx.subagents
            .update_child_status(&child_id, "error", Some(reason.clone()));
        binding.deliver_report("error", &reason);
        ctx.control.revoke_session(&child_id);
        return Err(format!("could not start subagent worker: {error}"));
    }
    lock_workers(&ctx.workers).insert(child_id.clone(), tx.clone());
    let prompt = format!("Task from the parent session:\n\n{task}");
    let (reply_tx, reply_rx) = channel();
    if tx
        .send(PiSessionCommand::Inject {
            content: prompt,
            mode: InjectMode::Auto,
            display: true,
            reply: Some(reply_tx),
            trigger: RunTrigger::Task,
        })
        .is_err()
    {
        let reason = "subagent worker stopped before accepting the task";
        let _ = terminate_child(ctx, &child_id, reason);
        return Err(reason.into());
    }
    match reply_rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            let reason = format!("subagent could not accept the task: {error}");
            let _ = terminate_child(ctx, &child_id, &reason);
            return Err(reason);
        }
        Err(_) => {
            let reason = "timed out waiting for the subagent to accept the task";
            let _ = terminate_child(ctx, &child_id, reason);
            return Err(reason.into());
        }
    }
    binding.refresh_sessions();
    Ok(ctx.subagents.get(&child_id).unwrap_or(record))
}

/// Start a worker for an existing session file. Returns once the worker
/// thread owns the pi process; the worker itself announces connection state.
pub(super) fn start_resume(ctx: &BridgeContext, session_id: &str) -> Result<(), String> {
    let Some(_start_guard) = begin_session_start(ctx, session_id) else {
        return Ok(());
    };
    if lock_workers(&ctx.workers).contains_key(session_id) {
        return Ok(());
    }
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
    let session_token = ctx.control.issue_token();
    ctx.control.bind_token(&session_token, session_id);
    let mut options = base_options(ctx, binding.as_ref(), &session_token);
    if let Some(record) = ctx.subagents.get(session_id) {
        if let Some(swarm_id) = record.swarm_id {
            options
                .env
                .push(("PI_GUI_SWARM_ID".into(), swarm_id));
        }
        if let Some(task_id) = record.task_id {
            options
                .env
                .push(("PI_GUI_SWARM_TASK_ID".into(), task_id));
        }
    }
    let rpc = match PiRpc::spawn_with(&launch, &cwd, Some(&meta.path), &options) {
        Ok(rpc) => rpc,
        Err(error) => {
            ctx.control.revoke_token(&session_token);
            return Err(error);
        }
    };
    let (tx, rx) = channel();
    let ctx_thread = ctx.clone();
    let worker_id = session_id.to_string();
    let spawned = std::thread::Builder::new()
        .name(format!("pi-session-{session_id}"))
        .spawn(move || {
            session_worker(&worker_id, rpc, None, rx, ctx_thread, binding);
        })
        .map_err(|error| format!("could not start session worker: {error}"));
    if let Err(error) = spawned {
        ctx.control.revoke_token(&session_token);
        return Err(error);
    }
    lock_workers(&ctx.workers).insert(session_id.to_string(), tx);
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
            trigger: RunTrigger::ParentMessage,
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
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match send(content.clone()) {
                    Ok(()) => return Ok(()),
                    Err(error)
                        if error == "session is not connected" && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Err(error) => Err(error),
    }
}

fn send_to_child(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let parent_id = require_parent_caller(caller_session_id, params)?;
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

fn abort_child(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let parent_id = require_parent_caller(caller_session_id, params)?;
    let child_id = param_string(params, "session_id")
        .ok_or_else(|| "session_id is required".to_string())?;
    let record = require_child_of(ctx, &child_id, parent_id)?;
    abort_child_with_timeout(ctx, &record, ABORT_CONVERGE_TIMEOUT)
}

fn abort_child_with_timeout(
    ctx: &BridgeContext,
    record: &SubagentRecord,
    timeout: Duration,
) -> Result<Value, String> {
    let child_id = &record.session_id;
    if record.status != "running" {
        return Ok(json!({
            "session_id": child_id,
            "status": "not_running",
            "detail": format!("subagent status is {}", record.status),
        }));
    }
    if route(&ctx.workers, child_id, PiSessionCommand::Cancel) {
        let deadline = Instant::now() + timeout;
        loop {
            let status = ctx
                .subagents
                .get(child_id)
                .map(|record| record.status)
                .unwrap_or_default();
            if status != "running" {
                release_child_worker(ctx, child_id);
                ctx.subagents.refresh_sessions(ctx.updates.clone());
                let status = if status.is_empty() {
                    "aborted".to_string()
                } else {
                    status
                };
                return Ok(json!({"session_id": child_id, "status": status}));
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        terminate_child(ctx, child_id, "abort timed out; process terminated")?;
        return Ok(json!({"session_id": child_id, "status": "stopped"}));
    }
    terminate_child(ctx, child_id, "abort requested but no live worker was running")?;
    Ok(json!({"session_id": child_id, "status": "stopped"}))
}

fn terminate_child(
    ctx: &BridgeContext,
    child_id: &str,
    reason: &str,
) -> Result<SubagentRecord, String> {
    let record = ctx
        .subagents
        .get(child_id)
        .ok_or_else(|| format!("unknown subagent session {child_id}"))?;
    release_child_worker(ctx, child_id);
    let updated = ctx
        .subagents
        .update_child_status(child_id, "stopped", Some(reason.to_string()))
        .unwrap_or_else(|| record.clone());
    ctx.subagents.refresh_sessions(ctx.updates.clone());
    deliver_to_parent(
        &ctx.workers,
        &ctx.subagents,
        &record.parent_session_id,
        tr_fmt(
            "[subagent \"{}\" stopped]\n{}",
            &[&record.label, &truncate_report(reason)],
        ),
    );
    Ok(updated)
}

/// Detach a child's worker so the loop shuts down and terminates its pi
/// process, and revoke its control token.
fn release_child_worker(ctx: &BridgeContext, child_id: &str) {
    if let Some(worker) = lock_workers(&ctx.workers).remove(child_id) {
        let _ = worker.send(PiSessionCommand::Stop);
    }
    ctx.control.revoke_session(child_id);
}

fn report_to_parent(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let child_id = require_caller(caller_session_id)?.to_string();
    require_session_param_matches(&child_id, params)?;
    let message =
        param_string(params, "message").ok_or_else(|| "message is required".to_string())?;
    let record = ctx
        .subagents
        .get(&child_id)
        .ok_or_else(|| "parent session is unknown for this subagent".to_string())?;
    if let Some(reported_parent) = param_string(params, "parent_session_id")
        && reported_parent != record.parent_session_id
    {
        return Err("parent_session_id does not match this subagent's parent".into());
    }
    let parent_id = record.parent_session_id.clone();
    let label = if record.label.trim().is_empty() {
        "subagent".to_string()
    } else {
        record.label.clone()
    };
    let kind = param_string(params, "kind").unwrap_or_else(|| "progress".into());
    let next_status = if matches!(kind.as_str(), "question" | "blocked") {
        "blocked"
    } else {
        record.status.as_str()
    };
    ctx.subagents
        .update_child_status(&child_id, next_status, Some(message.clone()));
    ctx.subagents.refresh_sessions(ctx.updates.clone());
    let content = format!("[subagent \"{label}\" {kind}]\n{}", truncate_report(&message));
    deliver_to_parent(&ctx.workers, &ctx.subagents, &parent_id, content);
    Ok(json!({"delivered": true, "parent_session_id": parent_id}))
}

fn child_status(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let parent_id = require_parent_caller(caller_session_id, params)?;
    if let Some(session_id) = param_string(params, "session_id") {
        let record = require_child_of(ctx, &session_id, parent_id)?;
        let board = record
            .swarm_id
            .as_deref()
            .and_then(|swarm_id| ctx.subagents.get_swarm(swarm_id));
        return Ok(json!({"child": record, "board": board}));
    }
    let children = ctx.subagents.children_of(parent_id);
    let boards = ctx.subagents.swarms_for(parent_id);
    Ok(json!({"children": children, "boards": boards}))
}

#[derive(Debug)]
struct SwarmTaskInput {
    task: String,
    label: String,
    dependencies: Vec<String>,
}

fn parse_swarm_tasks(params: &Value) -> Result<Vec<SwarmTaskInput>, String> {
    let raw = params
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or_else(|| "tasks is required".to_string())?;
    if raw.is_empty() {
        return Err("swarm requires at least one task".into());
    }
    if raw.len() > SWARM_MAX_TASKS {
        return Err(format!(
            "swarm supports at most {SWARM_MAX_TASKS} tasks per call"
        ));
    }
    let mut tasks = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let (task, label, dependencies) = if let Some(task) = item.as_str() {
            (task.to_string(), None, Vec::new())
        } else {
            let task = item
                .get("task")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|task| !task.is_empty())
                .ok_or_else(|| format!("swarm task {} is missing task text", index + 1))?
                .to_string();
            let label = item
                .get("label")
                .and_then(Value::as_str)
                .map(truncate_label)
                .filter(|label| !label.is_empty());
            let dependencies = item
                .get("depends_on")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            (task, label, dependencies)
        };
        let label = label.unwrap_or_else(|| default_label(&task));
        tasks.push(SwarmTaskInput {
            task,
            label,
            dependencies,
        });
    }
    Ok(tasks)
}

fn new_swarm_id() -> String {
    static SWARM_SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let sequence = SWARM_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("swarm-{:x}-{:x}-{:x}", nanos, std::process::id(), sequence)
}

fn swarm_spawn(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let parent_id = require_parent_caller(caller_session_id, params)?;
    ensure_root_parent(ctx, parent_id)?;
    let inputs = parse_swarm_tasks(params)?;
    let swarm_id = new_swarm_id();
    let now = now_ms();
    let record = SwarmRecord {
        swarm_id: swarm_id.clone(),
        parent_session_id: parent_id.to_string(),
        created_at_ms: now,
        updated_at_ms: now,
        tasks: inputs
            .iter()
            .enumerate()
            .map(|(index, input)| SwarmTask {
                id: format!("task-{}", index + 1),
                label: input.label.clone(),
                task: input.task.clone(),
                status: "pending".into(),
                owner: None,
                session_id: None,
                dependencies: input.dependencies.clone(),
                messages: Vec::new(),
            })
            .collect(),
    };
    ctx.subagents.put_swarm(record.clone());
    let mut spawned = Vec::new();
    let mut failed = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let task_id = record.tasks[index].id.clone();
        let mut task_params = params.clone();
        task_params["task"] = json!(input.task);
        task_params["label"] = json!(input.label);
        match spawn_child_inner(ctx, parent_id, &task_params, Some((&swarm_id, &task_id))) {
            Ok(child) => {
                ctx.subagents.update_swarm(&swarm_id, |board| {
                    if let Some(task) = board.tasks.iter_mut().find(|task| task.id == task_id) {
                        task.status = child.status.clone();
                        task.owner = Some(child.session_id.clone());
                        task.session_id = Some(child.session_id.clone());
                    }
                });
                spawned.push(json!({
                    "task_id": task_id,
                    "session_id": child.session_id,
                    "label": child.label,
                    "status": child.status,
                }));
            }
            Err(error) => {
                ctx.subagents.update_swarm(&swarm_id, |board| {
                    if let Some(task) = board.tasks.iter_mut().find(|task| task.id == task_id) {
                        task.status = "error".into();
                        task.messages.push(SwarmMessage {
                            session_id: String::new(),
                            label: "system".into(),
                            kind: "error".into(),
                            message: truncate_output(&error),
                            at_ms: now_ms(),
                        });
                    }
                });
                failed.push(json!({
                    "task_id": task_id,
                    "label": input.label,
                    "error": error,
                }));
            }
        }
    }
    let board = ctx.subagents.get_swarm(&swarm_id).unwrap_or(record);
    Ok(json!({
        "swarm_id": swarm_id,
        "spawned": spawned,
        "failed": failed,
        "board": board,
    }))
}

fn post_to_swarm(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let child_id = require_caller(caller_session_id)?.to_string();
    require_session_param_matches(&child_id, params)?;
    let message =
        param_string(params, "message").ok_or_else(|| "message is required".to_string())?;
    let kind = param_string(params, "kind").unwrap_or_else(|| "progress".into());
    let record = ctx
        .subagents
        .get(&child_id)
        .ok_or_else(|| "this session is not a subagent".to_string())?;
    if let Some(reported_parent) = param_string(params, "parent_session_id")
        && reported_parent != record.parent_session_id
    {
        return Err("parent_session_id does not match this subagent's parent".into());
    }
    let swarm_id = record
        .swarm_id
        .clone()
        .ok_or_else(|| "this subagent is not part of a swarm".to_string())?;
    let task_id = record
        .task_id
        .clone()
        .ok_or_else(|| "this subagent has no swarm task".to_string())?;
    let blocked = matches!(kind.as_str(), "question" | "blocked");
    let board = ctx
        .subagents
        .update_swarm(&swarm_id, |board| {
            if let Some(task) = board.tasks.iter_mut().find(|task| task.id == task_id) {
                if task.owner.is_none() {
                    task.owner = Some(child_id.clone());
                }
                if task.session_id.is_none() {
                    task.session_id = Some(child_id.clone());
                }
                if blocked {
                    task.status = "blocked".into();
                } else if task.status == "pending" || task.status.is_empty() {
                    task.status = "running".into();
                }
                task.messages.push(SwarmMessage {
                    session_id: child_id.clone(),
                    label: record.label.clone(),
                    kind: kind.clone(),
                    message: truncate_output(&message),
                    at_ms: now_ms(),
                });
            }
        })
        .ok_or_else(|| "swarm board was not found".to_string())?;
    if blocked {
        ctx.subagents
            .update_child_status(&child_id, "blocked", Some(message.clone()));
        ctx.subagents.refresh_sessions(ctx.updates.clone());
    }
    Ok(json!({
        "swarm_id": swarm_id,
        "task_id": task_id,
        "posted": true,
        "board": board,
    }))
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
        trigger: RunTrigger::ParentMessage,
    };
    if route(workers, parent_session_id, command) {
        return;
    }
    store.push_pending(parent_session_id, content);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_context(directory: &Path) -> BridgeContext {
        let updates = crate::harness::test_update_sender();
        BridgeContext {
            workers: Arc::new(Mutex::new(HashMap::new())),
            watched: Arc::new(Mutex::new(HashSet::new())),
            updates,
            subagents: Arc::new(SubagentStore::with_directory(directory.to_path_buf())),
            control: ControlInfo::disabled(),
            starting: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn record(id: &str, parent: &str, status: &str) -> SubagentRecord {
        SubagentRecord {
            session_id: id.into(),
            parent_session_id: parent.into(),
            label: format!("label-{id}"),
            task: "do work".into(),
            status: status.into(),
            last_output: String::new(),
            session_file: None,
            cwd: None,
            updated_at_ms: 1,
            swarm_id: None,
            task_id: None,
        }
    }

    #[test]
    fn spawn_options_pin_the_desktop_agent_and_session_dirs() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let options = base_options(&ctx, None, "token");
        let value = |key: &str| {
            options
                .env
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        let agent_dir = jcode_desktop_model::providers::agent_dir();
        assert_eq!(
            value("PI_CODING_AGENT_DIR"),
            Some(agent_dir.to_string_lossy().into_owned())
        );
        assert_eq!(
            value("PI_CODING_AGENT_SESSION_DIR"),
            Some(agent_dir.join("sessions").to_string_lossy().into_owned())
        );
    }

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
            swarm_id: None,
            task_id: None,
        };
        write_meta_to(directory.path(), &record).unwrap();
        let read = read_meta_from(directory.path(), "child-1").unwrap();
        assert_eq!(read.session_id, "child-1");
        assert_eq!(read.label, "Check tests");
        assert_eq!(read.status, "running");
    }

    #[test]
    fn blocked_status_is_not_cleared_by_stale_running_event() {
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        store.put(record("child", "parent-a", "running"));
        store
            .update_child_status("child", "blocked", Some("need input".into()))
            .unwrap();
        let updated = store.update_child_status("child", "running", None).unwrap();
        assert_eq!(updated.status, "blocked");
        assert_eq!(store.get("child").unwrap().status, "blocked");
        assert_eq!(updated.last_output, "need input");
        let done = store
            .update_child_status("child", "done", Some("finished".into()))
            .unwrap();
        assert_eq!(done.status, "done");
    }

    #[test]
    fn labels_are_compact_and_bounded() {
        assert_eq!(default_label("  fix\n the   tests  "), "fix the tests");
        assert_eq!(truncate_label(&"a".repeat(100)).chars().count(), MAX_LABEL_CHARS);
        assert_eq!(default_label("   "), "subagent");
    }

    #[test]
    fn pending_reports_queue_until_the_parent_is_ready() {
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        store.push_pending("parent", "one".into());
        store.push_pending("parent", "two".into());
        assert_eq!(store.take_pending("parent"), vec!["one", "two"]);
        assert!(store.take_pending("parent").is_empty());
    }

    #[test]
    fn pending_reports_survive_store_restart() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = SubagentStore::with_directory(directory.path().to_path_buf());
            store.push_pending("parent", "one".into());
            store.push_pending("parent", "two".into());
        }
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        assert_eq!(store.take_pending("parent"), vec!["one", "two"]);
        assert!(store.take_pending("parent").is_empty());
    }

    #[test]
    fn auto_reports_keep_the_tail_and_point_at_subagent_status() {
        let text = format!("HEAD{}TAIL", "a".repeat(200));
        let truncated = truncate_report_to(&text, 12);
        assert!(truncated.contains("TAIL"));
        assert!(truncated.contains("subagent_status"));
        assert!(!truncated.contains("HEAD"));
        assert_eq!(truncate_report_to("short", 12), "short");
    }

    #[test]
    fn subagent_reports_are_truncated_but_stored_for_status() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        ctx.subagents.put(record("child", "parent-a", "running"));
        let message = format!("HEAD{}TAIL", "z".repeat(5000));
        handle_rpc(&ctx, "child", "report", &json!({"message": message})).unwrap();
        let pending = ctx.subagents.take_pending("parent-a");
        assert_eq!(pending.len(), 1);
        assert!(pending[0].contains("TAIL"));
        assert!(pending[0].contains("subagent_status"));
        assert!(!pending[0].contains("HEAD"));
        assert!(ctx.subagents.get("child").unwrap().last_output.contains("HEAD"));
    }

    #[test]
    fn refresh_gate_debounces_session_scans() {
        let gate = RefreshGate::default();
        let t0 = Instant::now();
        assert!(matches!(gate.plan(t0), RefreshPlan::Now));
        assert!(matches!(
            gate.plan(t0 + Duration::from_millis(100)),
            RefreshPlan::Later
        ));
        assert!(matches!(
            gate.plan(t0 + Duration::from_millis(200)),
            RefreshPlan::Coalesced
        ));
        assert!(gate.take_scheduled(t0 + Duration::from_millis(500)).is_none());
        gate.clear_scheduled();
        assert!(matches!(
            gate.plan(t0 + Duration::from_millis(1000)),
            RefreshPlan::Now
        ));
    }

    #[test]
    fn rejects_spawning_from_a_subagent() {
        let root = sessions::SessionMeta {
            id: "root".into(),
            path: PathBuf::from("/tmp/root.jsonl"),
            cwd: None,
            name: None,
            first_user: None,
            parent_session_id: None,
            updated_at_ms: 0,
            bytes: 0,
        };
        let mut child = root.clone();
        child.id = "child".into();
        child.parent_session_id = Some("root".into());
        assert!(validate_root_parent(&root, None).is_ok());
        assert!(validate_root_parent(&child, None).is_err());
        assert!(validate_root_parent(&root, Some(&record("root", "other", "done"))).is_err());
    }

    #[test]
    fn enforces_per_parent_and_global_concurrency_limits() {
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        for index in 0..4 {
            store.put(record(&format!("a{index}"), "parent-a", "running"));
        }
        let error = store.ensure_spawn_allowed("parent-a").unwrap_err();
        assert!(error.contains("max 4"), "{error}");
        assert!(store.ensure_spawn_allowed("parent-b").is_ok());
        store.put(record("b0", "parent-b", "running"));
        store.put(record("b1", "parent-b", "running"));
        let error = store.ensure_spawn_allowed("parent-c").unwrap_err();
        assert!(error.contains("global") && error.contains("max 6"), "{error}");

        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        for index in 0..4 {
            store.put(record(&format!("done{index}"), "parent-a", "done"));
        }
        assert!(store.ensure_spawn_allowed("parent-a").is_ok());
    }

    #[test]
    fn control_tokens_resolve_to_the_calling_session() {
        let ctx = test_context(tempfile::tempdir().unwrap().path());
        let first = ctx.control.issue_token();
        let second = ctx.control.issue_token();
        assert_ne!(first, second);
        ctx.control.bind_token(&first, "parent-a");
        assert_eq!(ctx.control.session_for_token(&first).as_deref(), Some("parent-a"));
        assert_eq!(ctx.control.session_for_token(&second).as_deref(), Some(""));
        assert_eq!(ctx.control.session_for_token("unknown"), None);
        ctx.control.revoke_token(&first);
        assert_eq!(ctx.control.session_for_token(&first), None);
    }

    #[test]
    fn identity_mismatches_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        ctx.subagents.put(record("child", "parent-a", "running"));
        let error = handle_rpc(
            &ctx,
            "parent-a",
            "status",
            &json!({"parent_session_id": "parent-b"}),
        )
        .unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert!(handle_rpc(
            &ctx,
            "parent-a",
            "status",
            &json!({"parent_session_id": "parent-a"})
        )
        .is_ok());
        let error = handle_rpc(
            &ctx,
            "parent-b",
            "send",
            &json!({"session_id": "child", "message": "hi"}),
        )
        .unwrap_err();
        assert!(error.contains("not a subagent"), "{error}");
        let error = handle_rpc(
            &ctx,
            "child",
            "report",
            &json!({"parent_session_id": "other", "message": "hi"}),
        )
        .unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert!(handle_rpc(
            &ctx,
            "child",
            "report",
            &json!({"parent_session_id": "parent-a", "message": "hi"})
        )
        .is_ok());
        assert_eq!(ctx.subagents.take_pending("parent-a").len(), 1);
    }

    #[test]
    fn idle_abort_does_not_report_success() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let record = record("child", "parent-a", "idle");
        ctx.subagents.put(record.clone());
        let (tx, rx) = channel();
        lock_workers(&ctx.workers).insert("child".into(), tx);
        let result = abort_child_with_timeout(&ctx, &record, Duration::from_millis(50)).unwrap();
        assert_eq!(result["status"], "not_running");
        assert_eq!(ctx.subagents.get("child").unwrap().status, "idle");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn abort_converges_and_terminates_worker() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let record = record("child", "parent-a", "running");
        ctx.subagents.put(record.clone());
        let (tx, rx) = channel();
        lock_workers(&ctx.workers).insert("child".into(), tx);
        let store = ctx.subagents.clone();
        let worker = std::thread::spawn(move || {
            if let Ok(PiSessionCommand::Cancel) = rx.recv() {
                std::thread::sleep(Duration::from_millis(10));
                store.update_child_status("child", "aborted", None);
            }
            let stopped = matches!(
                rx.recv_timeout(Duration::from_millis(500)),
                Ok(PiSessionCommand::Stop)
            );
            (stopped, rx)
        });
        let result = abort_child_with_timeout(&ctx, &record, Duration::from_millis(500)).unwrap();
        let (stopped, _rx) = worker.join().unwrap();
        assert_eq!(result["status"], "aborted");
        assert_eq!(ctx.subagents.get("child").unwrap().status, "aborted");
        assert!(!lock_workers(&ctx.workers).contains_key("child"));
        assert!(stopped, "aborted child worker was not told to stop");
    }

    #[test]
    fn abort_timeout_terminates_child_and_notifies_parent() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let record = record("child", "parent-a", "running");
        ctx.subagents.put(record.clone());
        let (child_tx, child_rx) = channel();
        lock_workers(&ctx.workers).insert("child".into(), child_tx);
        let (parent_tx, parent_rx) = channel();
        lock_workers(&ctx.workers).insert("parent-a".into(), parent_tx);
        let result = abort_child_with_timeout(&ctx, &record, Duration::from_millis(50)).unwrap();
        assert_eq!(result["status"], "stopped");
        assert_eq!(ctx.subagents.get("child").unwrap().status, "stopped");
        assert!(!lock_workers(&ctx.workers).contains_key("child"));
        let mut commands = Vec::new();
        while let Ok(command) = child_rx.try_recv() {
            commands.push(command);
        }
        assert!(commands.iter().any(|c| matches!(c, PiSessionCommand::Cancel)));
        assert!(commands.iter().any(|c| matches!(c, PiSessionCommand::Stop)));
        let notice = parent_rx.recv().unwrap();
        let PiSessionCommand::Inject { content, .. } = notice else {
            panic!("expected parent notification");
        };
        assert!(content.contains("stopped"), "{content}");
    }

    #[test]
    fn crashed_child_reports_to_parent() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        ctx.subagents.put(record("child", "parent-a", "running"));
        let (parent_tx, parent_rx) = channel();
        lock_workers(&ctx.workers).insert("parent-a".into(), parent_tx);
        let binding = SubagentBinding {
            parent_session_id: "parent-a".into(),
            label: "probe".into(),
            child_id: "child".into(),
            workers: ctx.workers.clone(),
            updates: ctx.updates.clone(),
            store: ctx.subagents.clone(),
        };
        binding.set_status("crashed", Some("process exited".into()));
        binding.deliver_report("crashed", "process exited");
        assert_eq!(ctx.subagents.get("child").unwrap().status, "crashed");
        let PiSessionCommand::Inject { content, .. } = parent_rx.recv().unwrap() else {
            panic!("expected parent notification");
        };
        assert!(content.contains("crashed") && content.contains("process exited"), "{content}");
    }

    #[test]
    fn swarm_board_persists_worker_posts_and_status_outputs_it() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let mut child = record("child", "parent-a", "running");
        child.swarm_id = Some("swarm-1".into());
        child.task_id = Some("task-1".into());
        ctx.subagents.put(child);
        ctx.subagents.put_swarm(SwarmRecord {
            swarm_id: "swarm-1".into(),
            parent_session_id: "parent-a".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            tasks: vec![SwarmTask {
                id: "task-1".into(),
                label: "alpha".into(),
                task: "do alpha".into(),
                status: "running".into(),
                owner: Some("child".into()),
                session_id: Some("child".into()),
                dependencies: vec![],
                messages: vec![],
            }],
        });
        let result = handle_rpc(
            &ctx,
            "child",
            "swarm_post",
            &json!({"message": "halfway", "kind": "progress"}),
        )
        .unwrap();
        assert_eq!(result["task_id"], "task-1");
        let board = handle_rpc(
            &ctx,
            "parent-a",
            "status",
            &json!({"parent_session_id": "parent-a"}),
        )
        .unwrap();
        assert_eq!(board["boards"][0]["tasks"][0]["messages"][0]["message"], "halfway");
        handle_rpc(
            &ctx,
            "child",
            "swarm_post",
            &json!({"message": "need input", "kind": "blocked"}),
        )
        .unwrap();
        assert_eq!(ctx.subagents.get("child").unwrap().status, "blocked");
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        let board = store.get_swarm("swarm-1").unwrap();
        assert_eq!(board.tasks[0].status, "blocked");
        assert_eq!(board.tasks[0].messages.len(), 2);
    }

    #[test]
    fn swarm_task_limit_is_four() {
        let tasks = (0..5)
            .map(|index| json!({"task": format!("task {index}")}))
            .collect::<Vec<_>>();
        let error = parse_swarm_tasks(&json!({"tasks": tasks})).unwrap_err();
        assert!(error.contains("at most 4"), "{error}");
        let tasks = (0..4)
            .map(|index| json!({"task": format!("task {index}")}))
            .collect::<Vec<_>>();
        assert_eq!(parse_swarm_tasks(&json!({"tasks": tasks})).unwrap().len(), 4);
        assert!(parse_swarm_tasks(&json!({"tasks": []})).is_err());
    }

    #[test]
    fn extension_declares_root_only_matrix_and_limits() {
        assert!(EXTENSION_SOURCE.contains("const SWARM_MAX_TASKS = 4;"));
        assert!(EXTENSION_SOURCE.contains("PI_GUI_SESSION_TOKEN"));
        assert!(!EXTENSION_SOURCE.contains("PI_GUI_CONTROL_TOKEN"));
        assert!(EXTENSION_SOURCE.contains("if (PARENT_SESSION_ID)"));
        assert!(EXTENSION_SOURCE.contains("\"swarm_post\""));
    }

    #[test]
    fn session_start_gate_allows_one_worker_start() {
        let ctx = test_context(tempfile::tempdir().unwrap().path());
        let first = begin_session_start(&ctx, "session-a").unwrap();
        assert!(begin_session_start(&ctx, "session-a").is_none());
        assert!(begin_session_start(&ctx, "session-b").is_some());
        drop(first);
        assert!(begin_session_start(&ctx, "session-a").is_some());
    }

    #[test]
    fn old_subagent_metadata_defaults_new_fields() {
        let old = json!({
            "session_id": "child",
            "parent_session_id": "parent",
            "label": "old",
            "task": "work",
            "status": "done",
            "last_output": "ok",
            "updated_at_ms": 1
        });
        let record: SubagentRecord = serde_json::from_value(old).unwrap();
        assert_eq!(record.session_id, "child");
        assert_eq!(record.swarm_id, None);
        assert_eq!(record.task_id, None);
    }
}
