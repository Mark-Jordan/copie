//! Built-in copie subagents.
//!
//! The extension in `assets/copie-subagents.js` talks to this module over a
//! loopback HTTP control channel. Child sessions are real pi sessions whose
//! header points at their parent (`parentSession`), so they appear in the
//! sidebar and can be opened, resumed, and messaged like any other session.

use super::rpc::PiSpawnOptions;
use super::{
    coordination, grants, messages, projects, prompts, questions, usage,
};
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

pub(super) const EXTENSION_SOURCE: &str = include_str!("../../assets/copie-subagents.js");
const BASH_EXTENSION_SOURCE: &str = include_str!("../../assets/copie-bash.js");
const TOOLS_EXTENSION_SOURCE: &str = include_str!("../../assets/copie-tools.js");
static EXTENSION_LOCK: Mutex<()> = Mutex::new(());

const CHILD_SYSTEM_PROMPT: &str = "You are a subagent launched by another pi session in copie. \
Work on the task you were given. Your session is visible under the parent session in the sidebar. \
Use the subagent_report tool to send progress updates or questions to the parent session at any time. \
When you finish, reply with a concise final result; it will be delivered to the parent automatically. \
Communicate with the parent session instead of asking the user directly.";

const MAX_LABEL_CHARS: usize = 60;
const MAX_OUTPUT_CHARS: usize = 12_000;
const MAX_REPORT_CHARS: usize = 4_000;
/// Largest configurable active Task Lead count per Personal Assistant; 0 in
/// config means no limit.
const MAX_TASK_LEADS_PER_PERSONAL: u32 = 32;
/// Active direct workers one Personal Assistant may run (`task_dispatch`).
const DEFAULT_DIRECT_WORKERS_PER_PERSONAL: u32 = 4;
const MAX_DIRECT_WORKERS_PER_PERSONAL: u32 = 4;
/// Root sessions outside the Personal Assistant keep a fixed child budget.
const MAX_ROOT_CHILDREN: usize = 8;
/// Default active workers per Task Lead (configurable 1..=4).
const DEFAULT_PROJECT_WORKERS: usize = 3;
/// Hard cap on active workers per Task Lead.
const MAX_PROJECT_WORKERS: usize = 4;
/// Global cap on active workers across every project.
const MAX_WORKERS_GLOBAL: usize = 12;
const SWARM_MAX_TASKS: usize = 4;
const SESSION_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
const ABORT_CONVERGE_TIMEOUT: Duration = Duration::from_secs(3);

/// Built-in pi agent switches, read from the same config file as Desktop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentsConfig {
    pub subagents: bool,
    pub swarm: bool,
    /// Personal Agent enabled (default on).
    pub personal: bool,
    /// Self-wake an idle parent for terminal/question messages.
    pub background_wake: bool,
    /// Active workers per Task Lead, clamped to 1..=4.
    pub project_workers: u32,
    /// Active Task Leads per Personal Assistant; 0 means no limit.
    pub task_leads_per_personal: u32,
    /// Active direct workers per Personal Assistant, clamped to 1..=4.
    pub direct_workers_per_personal: u32,
    /// Context percentage at which copie triggers compaction.
    pub compact_percent: u32,
    /// Clarify rounds allowed per question.
    pub clarify_rounds: u32,
    /// Minutes before a waiting question is treated as timed out.
    pub clarify_timeout_min: u32,
    /// Daily token budget for one project; 0 disables the budget guard.
    pub project_daily_budget: u64,
    /// Token budget for one dispatched task; 0 disables the task guard.
    pub task_token_budget: u64,
    /// Compaction strategy: `summary` (default, LLM summary) or `fresh`
    /// (deterministic handoff into a new context window without an LLM call).
    pub compact_strategy: String,
    /// Advisory file-touch notices across sessions sharing a project root.
    pub coordination: bool,
    /// Serve the read-only search tools (ls/find/grep) from Rust instead of
    /// pi's built-ins. Off by default while the output parity is verified.
    pub rust_tools: bool,
    /// Inject a small per-turn automatic recall section for the current prompt.
    pub memory_auto_recall: bool,
    /// Optional model route (`provider/id`) bound to the Personal Assistant.
    pub personal_model: String,
    /// Optional model route bound to Project Leads.
    pub project_model: String,
    /// Optional model route bound to Workers.
    pub worker_model: String,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            subagents: false,
            swarm: false,
            personal: true,
            background_wake: true,
            project_workers: DEFAULT_PROJECT_WORKERS as u32,
            task_leads_per_personal: 0,
            direct_workers_per_personal: DEFAULT_DIRECT_WORKERS_PER_PERSONAL,
            compact_percent: 70,
            clarify_rounds: questions::CLARIFY_ROUND_MAX,
            clarify_timeout_min: 30,
            project_daily_budget: 0,
            task_token_budget: 0,
            compact_strategy: "summary".into(),
            coordination: true,
            rust_tools: false,
            memory_auto_recall: true,
            personal_model: String::new(),
            project_model: String::new(),
            worker_model: String::new(),
        }
    }
}

pub(super) fn config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("COPIE_CONFIG")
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
    let number = |key: &str, default: u32| {
        table
            .get(key)
            .and_then(toml::Value::as_integer)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(default)
    };
    let number_u64 = |key: &str, default: u64| {
        table
            .get(key)
            .and_then(toml::Value::as_integer)
            .and_then(|value| u64::try_from(value).ok())
            .unwrap_or(default)
    };
    let text = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let default = AgentsConfig::default();
    let has = |key: &str| table.get(key).is_some();
    AgentsConfig {
        subagents: flag("subagents"),
        swarm: flag("swarm"),
        personal: if has("personal") {
            flag("personal")
        } else {
            default.personal
        },
        background_wake: if has("background_wake") {
            flag("background_wake")
        } else {
            default.background_wake
        },
        project_workers: number("project_workers", default.project_workers)
            .clamp(1, MAX_PROJECT_WORKERS as u32),
        task_leads_per_personal: number("task_leads_per_personal", default.task_leads_per_personal)
            .min(MAX_TASK_LEADS_PER_PERSONAL),
        direct_workers_per_personal: number(
            "direct_workers_per_personal",
            default.direct_workers_per_personal,
        )
        .clamp(1, MAX_DIRECT_WORKERS_PER_PERSONAL),
        compact_percent: number("compact_percent", default.compact_percent).clamp(50, 95),
        clarify_rounds: number("clarify_rounds", default.clarify_rounds)
            .clamp(1, questions::CLARIFY_ROUND_MAX),
        clarify_timeout_min: number("clarify_timeout_min", default.clarify_timeout_min).clamp(
            questions::CLARIFY_TIMEOUT_MIN,
            questions::CLARIFY_TIMEOUT_MAX,
        ),
        project_daily_budget: number_u64(
            "project_daily_budget",
            default.project_daily_budget,
        ),
        task_token_budget: number_u64("task_token_budget", default.task_token_budget)
            .min(1_000_000_000),
        compact_strategy: {
            let value = text("compact_strategy");
            match value.to_ascii_lowercase().as_str() {
                "fresh" | "fresh_window" | "fresh-window" => "fresh".to_string(),
                "summary" | "" => "summary".to_string(),
                _ => default.compact_strategy,
            }
        },
        coordination: if has("coordination") {
            flag("coordination")
        } else {
            default.coordination
        },
        rust_tools: if has("rust_tools") {
            flag("rust_tools")
        } else {
            default.rust_tools
        },
        memory_auto_recall: if has("memory_auto_recall") {
            flag("memory_auto_recall")
        } else {
            default.memory_auto_recall
        },
        personal_model: text("personal_model"),
        project_model: text("project_model"),
        worker_model: text("worker_model"),
    }
}

/// The configured model route for a role, ignoring an empty setting.
fn configured_model_for_role(config: &AgentsConfig, role: &str) -> Option<String> {
    let raw = match role {
        "personal" => &config.personal_model,
        "project" => &config.project_model,
        "worker" => &config.worker_model,
        _ => return None,
    };
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Only apply a tier model that is still enabled in Providers; a stale or
/// disabled route falls back to the current model instead of breaking spawn.
fn model_route_available(route: &str) -> bool {
    let Some((provider_id, model_id)) = route.split_once('/') else {
        return false;
    };
    let filter = copie_desktop_model::providers::ProviderFilter::load();
    if !filter.allows(provider_id, model_id) {
        return false;
    }
    let settings = copie_desktop_model::providers::load();
    settings.providers.iter().any(|provider| {
        provider.id == provider_id
            && provider.enabled
            && provider.configured
            && provider
                .models
                .iter()
                .any(|model| model.id == model_id && model.enabled)
    })
}

/// Model bound to an agent tier, or `None` to inherit the single current model.
pub(super) fn tier_model_for_role(role: &str) -> Option<String> {
    let config = config();
    let route = configured_model_for_role(&config, role)?;
    if !model_route_available(&route) {
        eprintln!(
            "copie: configured {role} model {route} is not enabled in Providers; using the current model"
        );
        return None;
    }
    Some(route)
}

pub(super) fn state_dir() -> PathBuf {
    copie_desktop_model::platform_dirs::state_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("copie"))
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
        ("copie-subagents.js", EXTENSION_SOURCE),
        ("copie-bash.js", BASH_EXTENSION_SOURCE),
        ("copie-tools.js", TOOLS_EXTENSION_SOURCE),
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

/// Extensions a pi process should load: everything `ensure_extensions`
/// materializes, minus the Rust tool backend while `rust_tools` is off, so an
/// ordinary session pays nothing for it.
pub(super) fn active_extensions() -> Result<Vec<PathBuf>, String> {
    let mut paths = ensure_extensions()?;
    if !config().rust_tools {
        paths.retain(|path| {
            path.file_name() != Some(std::ffi::OsStr::new("copie-tools.js"))
        });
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
    /// `running`, `idle`, `blocked`, `waiting_agent`, `waiting_user`, `done`,
    /// `error`, `aborted`, `stopped`, or `crashed`.
    pub status: String,
    pub last_output: String,
    pub session_file: Option<String>,
    pub cwd: Option<String>,
    pub updated_at_ms: i64,
    /// The swarm board this worker belongs to, when it was started by `swarm`.
    pub swarm_id: Option<String>,
    /// The board task id for this worker.
    pub task_id: Option<String>,
    /// `personal`, `project`, or `worker`; `None` is a legacy worker record.
    pub role: Option<String>,
    pub project_id: Option<String>,
    /// `dev`, `verify`, `review`, `research`, `docs`, or `general`.
    pub worker_function: Option<String>,
    /// The Project Lead's suggestion that the person must decide. A hint only:
    /// Personal still answers, clarifies, or escalates.
    pub needs_user: Option<bool>,
    pub question_id: Option<String>,
    /// `common@v2+personal@v7`-style static prompt identity used at spawn.
    pub prompt_version: Option<String>,
    pub prompt_hash: Option<String>,
    /// The rendered task segment (IntentBrief/TaskBrief) for this session.
    pub task_brief: Option<String>,
    /// The Personal dispatch task this session is working on, for token
    /// attribution and the per-task budget.
    pub project_task_id: Option<String>,
    /// Dispatcher-authored task role overlay for this worker (short identity,
    /// capabilities and task-specific rules). It is appended at spawn after
    /// the fixed role prompt, never replaces it, and is kept here so a resume
    /// rebuilds the same prompt. `None` for records without an overlay.
    pub task_role: Option<String>,
    /// The skills whitelist the dispatcher chose for this worker (names only,
    /// never the skill bodies). `None` keeps the role default skills.
    pub skills: Option<Vec<String>>,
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
    matches!(
        status,
        "done" | "error" | "aborted" | "stopped" | "crashed" | "failed"
    )
}

/// Only a worker that is actually starting or running takes a slot; `idle`
/// and `blocked` project leads must not count against the limit.
fn is_active_status(status: &str) -> bool {
    matches!(status, "running" | "starting")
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

/// The project whose Project Lead session is `session_id`, if any.
pub(super) fn project_for_session(session_id: &str) -> Option<projects::ProjectRecord> {
    projects::ProjectStore::default().find_by_agent_session(session_id)
}

/// Whether this session id is the registered Personal Agent session.
pub(super) fn is_personal_session(session_id: &str) -> bool {
    projects::load_personal().is_some_and(|record| record.session_id == session_id)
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

    pub(super) fn all_records_merged(&self) -> Vec<SubagentRecord> {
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

    /// Enforce the role-aware concurrency limits. A Task Lead may run
    /// `worker_limit` active workers (default 3, hard cap 4); the Personal
    /// Assistant may run up to `task_leads_limit` active Task Leads (0 means
    /// no limit) and `direct_workers_limit` active direct workers; a root
    /// session may run up to 8 active children. Only `running` and `starting`
    /// children take a slot.
    pub(super) fn ensure_spawn_allowed(
        &self,
        parent_session_id: &str,
        parent_role: &str,
        child_role: &str,
        worker_limit: u32,
        task_leads_limit: u32,
        direct_workers_limit: u32,
    ) -> Result<(), String> {
        let spawns_worker = child_role != "project";
        if spawns_worker {
            let records = self.all_records_merged();
            let active_workers = records
                .iter()
                .filter(|record| record.role.as_deref() != Some("project"))
                .filter(|record| is_active_status(&record.status))
                .count();
            if active_workers >= MAX_WORKERS_GLOBAL {
                return Err(format!(
                    "E_LIMIT: global worker limit reached: {active_workers} active workers (max {MAX_WORKERS_GLOBAL})"
                ));
            }
        }
        let children = self.children_of(parent_session_id);
        let active_children = children
            .iter()
            .filter(|record| is_active_status(&record.status))
            .count();
        if parent_role == "project" {
            let limit = worker_limit.clamp(1, MAX_PROJECT_WORKERS as u32) as usize;
            if active_children >= limit {
                return Err(format!(
                    "E_LIMIT: worker limit reached: this project already has {active_children} active workers (max {limit})"
                ));
            }
            return Ok(());
        }
        if parent_role == "personal" {
            let active_projects = children
                .iter()
                .filter(|record| is_active_status(&record.status))
                .filter(|record| record.role.as_deref() == Some("project"))
                .count();
            let active_direct = children
                .iter()
                .filter(|record| is_active_status(&record.status))
                .filter(|record| record.role.as_deref() != Some("project"))
                .count();
            if child_role == "project" {
                let limit = task_leads_limit.min(MAX_TASK_LEADS_PER_PERSONAL) as usize;
                if limit > 0 && active_projects >= limit {
                    return Err(format!(
                        "E_LIMIT: task lead limit reached: this session already has {active_projects} active task leads (max {limit})"
                    ));
                }
                return Ok(());
            }
            let limit = direct_workers_limit.clamp(1, MAX_DIRECT_WORKERS_PER_PERSONAL) as usize;
            if active_direct >= limit {
                return Err(format!(
                    "E_LIMIT: direct worker limit reached: this session already has {active_direct} active workers (max {limit})"
                ));
            }
            return Ok(());
        }
        if active_children >= MAX_ROOT_CHILDREN {
            return Err(format!(
                "E_LIMIT: child limit reached: this session already has {active_children} active children (max {MAX_ROOT_CHILDREN})"
            ));
        }
        Ok(())
    }

    /// Point every child of `old_parent` at `new_parent`. Used when the
    /// Personal Agent forks into a new session; the sidebar grouping and the
    /// pi session files are untouched.
    pub(super) fn reparent_children(&self, old_parent: &str, new_parent: &str) -> usize {
        let mut records = self.all_records_merged();
        let mut moved = 0;
        for record in records.iter_mut() {
            if record.parent_session_id == old_parent {
                record.parent_session_id = new_parent.to_string();
                record.updated_at_ms = now_ms();
                let _ = write_meta_to(&self.directory, record);
                self.entries
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(record.session_id.clone(), record.clone());
                moved += 1;
            }
        }
        moved
    }

    /// Move queued reports from `old_session` to `new_session`.
    pub(super) fn move_pending(&self, old_session: &str, new_session: &str) -> usize {
        let queued = self.take_pending(old_session);
        let count = queued.len();
        for content in queued {
            self.push_pending(new_session, content);
        }
        count
    }

    pub(super) fn refresh_sessions(self: &Arc<Self>, updates: UpdateSender) {
        match self.refresh_gate.plan(Instant::now()) {
            RefreshPlan::Now => send_sessions(&updates),
            RefreshPlan::Coalesced => {}
            RefreshPlan::Later => {
                let store = self.clone();
                let _ = std::thread::Builder::new()
                    .name("copie-sessions-refresh".into())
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

    /// Replace a queued report when the policy merged a newer progress update
    /// into it; if the old report was already delivered, queue the new one.
    pub(super) fn replace_pending(
        &self,
        parent_session_id: &str,
        previous: &str,
        content: String,
    ) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let queue = pending
            .entry(parent_session_id.to_string())
            .or_insert_with(|| read_pending_from(&self.directory, parent_session_id));
        if let Some(index) = queue.iter().rposition(|item| item == previous) {
            queue[index] = content;
        } else {
            queue.push_back(content);
        }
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

/// Bound a report to `limit` characters while keeping both ends: the head
/// carries the conclusion, the tail carries deviations and unverified items.
/// Keeping only one end hides half of what the parent must accept or reject.
fn truncate_report_to(text: &str, limit: usize) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let head_len = limit / 2;
    let tail_len = limit - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(count - tail_len).collect();
    format!(
        "{head}\n… (omitted {} of {count} characters; use subagent_status for the full content)\n{tail}",
        count - limit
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
    pub projects: Arc<projects::ProjectStore>,
    pub questions: Arc<questions::QuestionStore>,
    pub grants: Arc<grants::GrantStore>,
    pub policy: Arc<Mutex<messages::DeliveryPolicy>>,
    /// When a session last sent an explicit `result` report, so `agent_settled`
    /// does not report the same turn twice.
    pub explicit_results: Arc<Mutex<HashMap<String, i64>>>,
    /// Per-turn memory search/read counters, reset by `prompt_dynamic`.
    pub memory_turn: Arc<Mutex<HashMap<String, memory::TurnUsage>>>,
    /// Memory store bound to this Bridge (tests point it at a temp directory).
    pub memory_store: Arc<memory::MemoryStore>,
    /// Advisory file-touch table for sessions sharing a project root.
    pub coordination: Arc<coordination::FileTouches>,
    /// Short write leases so concurrent `edit`/`write` tools run one at a time.
    pub leases: Arc<coordination::FileLeases>,
    /// Where `personal.json` lives (the state directory; tests redirect it).
    pub personal_dir: PathBuf,
    /// Where audit files are appended (tests redirect it).
    pub audit_dir: PathBuf,
}

impl BridgeContext {
    /// The live context used by the bridge; tests swap in temporary stores.
    pub(super) fn new(
        workers: SharedWorkers,
        watched: SharedWatched,
        updates: UpdateSender,
        subagents: Arc<SubagentStore>,
        control: ControlInfo,
        starting: Arc<Mutex<HashSet<String>>>,
    ) -> Self {
        let state = state_dir();
        Self {
            workers,
            watched,
            updates,
            subagents,
            control,
            starting,
            projects: Arc::new(projects::ProjectStore::default()),
            questions: Arc::new(questions::QuestionStore::default()),
            grants: Arc::new(grants::GrantStore::default()),
            policy: Arc::new(Mutex::new(messages::DeliveryPolicy::default())),
            explicit_results: Arc::new(Mutex::new(HashMap::new())),
            memory_turn: Arc::new(Mutex::new(HashMap::new())),
            memory_store: Arc::new(memory::MemoryStore::at_default()),
            coordination: Arc::new(coordination::FileTouches::new()),
            leases: Arc::new(coordination::FileLeases::new()),
            personal_dir: state.clone(),
            audit_dir: state.join("audit"),
        }
    }
}

/// The role identity bound to one session by the Bridge. Never taken from
/// tool parameters.
#[derive(Clone, Debug, Default)]
pub(super) struct Caller {
    pub session_id: String,
    /// `personal`, `project`, `worker`, or `root` for a legacy root session.
    pub role: String,
    pub project_id: Option<String>,
    pub worker_function: Option<String>,
    pub root: Option<String>,
    pub cwd: Option<String>,
    /// Active dispatch task id for a Project Lead or Worker.
    pub task_id: Option<String>,
}

/// Resolve the caller identity of a session from its record, the project
/// registry and the Personal record.
pub(super) fn resolve_caller(ctx: &BridgeContext, session_id: &str) -> Caller {
    let meta = sessions::find_session(session_id);
    let record = ctx.subagents.get(session_id);
    let project = ctx
        .projects
        .find_by_agent_session(session_id)
        .or_else(|| {
            record
                .as_ref()
                .and_then(|record| record.project_id.as_deref())
                .and_then(|project_id| ctx.projects.get(project_id))
        });
    let personal = projects::load_personal_at(&ctx.personal_dir)
        .filter(|record| record.session_id == session_id);
    let role = if personal.is_some() {
        "personal"
    } else {
        match record.as_ref().and_then(|record| record.role.as_deref()) {
            Some("project") => "project",
            Some("personal") => "personal",
            Some("worker") => "worker",
            None if record.is_some() => "worker",
            _ => "root",
        }
    };
    let task_id = if role == "project" {
        project
            .as_ref()
            .and_then(|project| project.active_task_id.clone())
    } else if role == "worker" {
        record
            .as_ref()
            .and_then(|record| record.project_task_id.clone())
            .or_else(|| record.as_ref().and_then(|record| record.task_id.clone()))
    } else {
        None
    };
    Caller {
        session_id: session_id.to_string(),
        role: role.to_string(),
        project_id: project.as_ref().map(|project| project.project_id.clone()),
        worker_function: record
            .as_ref()
            .and_then(|record| record.worker_function.clone()),
        root: project.as_ref().map(|project| project.root.clone()),
        cwd: meta
            .and_then(|meta| meta.cwd)
            .or_else(|| {
                record
                    .as_ref()
                    .and_then(|record| record.cwd.clone())
            })
            .or_else(|| {
                personal
                    .as_ref()
                    .map(|record| record.cwd.clone())
                    .filter(|cwd| !cwd.trim().is_empty())
            }),
        task_id,
    }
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

    /// Keep the tokens that authorize a session valid after it moves to a new
    /// id (pi starts a fresh session on `/clear`) instead of revoking them and
    /// leaving the agent unable to call back.
    pub(super) fn reparent_session(&self, previous: &str, session_id: &str) {
        let mut tokens = self
            .tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for bound in tokens.values_mut() {
            if bound == previous {
                bound.clear();
                bound.push_str(session_id);
            }
        }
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
    pub ctx: BridgeContext,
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
        deliver_to_parent(&self.ctx, &self.parent_session_id, "notice", content);
    }

    pub(super) fn deliver_kind(&self, kind: &str, content: String) {
        deliver_to_parent(&self.ctx, &self.parent_session_id, kind, content);
    }

    pub(super) fn deliver_report(&self, status: &str, detail: &str) {
        let kind = if matches!(status, "question" | "blocked") {
            status
        } else {
            messages::KIND_RESULT
        };
        self.deliver_kind(
            kind,
            tr_fmt(
                "[subagent \"{}\" {}]\n{}",
                &[&self.label, status, &truncate_report(detail)],
            ),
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
            swarm_id: None,
            task_id: None,
            ..Default::default()
        });
    }
    Some(SubagentBinding {
        parent_session_id,
        label,
        child_id: meta.id.clone(),
        workers: ctx.workers.clone(),
        updates: ctx.updates.clone(),
        store: ctx.subagents.clone(),
        ctx: ctx.clone(),
    })
}

/// Role environment handed to a pi process so the extension can pick its
/// tool matrix, dynamic context and task segment.
#[derive(Clone, Debug, Default)]
pub(super) struct AgentEnv {
    pub role: String,
    pub project_id: Option<String>,
    pub worker_function: Option<String>,
    /// Task role overlay authored by the dispatcher for this worker. Appended
    /// to the fixed role prompt at spawn and passed to the extension.
    pub task_role: Option<String>,
    /// Skills whitelist chosen by the dispatcher for this worker.
    pub skills: Option<Vec<String>>,
}

impl AgentEnv {
    pub(super) fn for_caller(caller: &Caller) -> Self {
        if caller.role == "root" {
            return Self::default();
        }
        Self {
            role: caller.role.clone(),
            project_id: caller.project_id.clone(),
            worker_function: if caller.role == "worker" {
                Some(
                    caller
                        .worker_function
                        .clone()
                        .unwrap_or_else(|| "general".into()),
                )
            } else {
                None
            },
            ..Default::default()
        }
    }

    fn profile(&self) -> Option<prompts::PromptProfile> {
        match self.role.as_str() {
            "personal" => Some(prompts::PromptProfile::personal()),
            "project" => Some(prompts::PromptProfile::project_lead()),
            "worker" => {
                let function = prompts::WorkerFunction::parse(
                    self.worker_function.as_deref().unwrap_or("general"),
                )
                .unwrap_or(prompts::WorkerFunction::General);
                Some(prompts::PromptProfile::worker(function))
            }
            _ => None,
        }
    }
}

/// Common pi options: built-in extension plus the loopback control channel.
/// Child sessions also receive parent identity and their role instructions.
/// Localized display name for the Personal Agent. UI-visible strings never
/// say "Personal Agent".
pub(crate) fn personal_display_name() -> &'static str {
    prompts::PromptProfile::personal().role_display()
}

/// Sidebar label for a Personal Agent session that was relocated away.
pub(crate) fn personal_previous_label() -> String {
    personal_previous_label_for(copie_desktop_i18n::language())
}

fn personal_previous_label_for(language: copie_desktop_i18n::Language) -> String {
    match language {
        copie_desktop_i18n::Language::ZhHans => "个人助理（旧）".to_string(),
        copie_desktop_i18n::Language::En => "Personal Assistant (previous)".to_string(),
    }
}

/// Shown when a Personal Agent command reaches a bridge that does not serve it.
pub(crate) fn personal_unavailable_reason() -> &'static str {
    personal_unavailable_reason_for(copie_desktop_i18n::language())
}

fn personal_unavailable_reason_for(language: copie_desktop_i18n::Language) -> &'static str {
    match language {
        copie_desktop_i18n::Language::ZhHans => "个人助理当前不可用",
        copie_desktop_i18n::Language::En => "Personal Assistant is not available",
    }
}

/// The Personal Agent session is not registered in `personal.json`.
pub(crate) fn personal_not_registered_reason() -> &'static str {
    match copie_desktop_i18n::language() {
        copie_desktop_i18n::Language::ZhHans => "个人助理会话未注册",
        copie_desktop_i18n::Language::En => "the Personal Assistant session is not registered",
    }
}

pub(super) fn base_options(
    ctx: &BridgeContext,
    binding: Option<&SubagentBinding>,
    env: &AgentEnv,
    session_token: &str,
) -> PiSpawnOptions {
    let mut options = PiSpawnOptions::default();
    // Every role keeps the normal agent toolset (including MCP): role
    // boundaries are a prompt-level soft constraint, not a tool cutoff.
    // pi must read and write only copie's own agent directory, never the
    // stock `~/.pi/agent`. Setting the variables also overrides any inherited
    // values from the shell that launched the desktop.
    options.env.push((
        "PI_CODING_AGENT_DIR".into(),
        copie_desktop_model::providers::agent_dir()
            .to_string_lossy()
            .into_owned(),
    ));
    options.env.push((
        "PI_CODING_AGENT_SESSION_DIR".into(),
        super::sessions::sessions_dir()
            .to_string_lossy()
            .into_owned(),
    ));
    let agent_shell_spec = copie_desktop_model::terminal_shell::configured_agent_spec();
    let agent_shell = copie_desktop_model::terminal_shell::resolve_agent_configured();
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = copie_desktop_model::terminal_shell::write_agent_shell_state(
        &agent_shell_spec,
        &agent_shell,
    );
    #[cfg(any(test, feature = "test-support"))]
    let _ = &agent_shell_spec;
    options.env.push((
        "COPIE_AGENT_SHELL_KIND".into(),
        agent_shell.kind_id().into(),
    ));
    options.env.push((
        "COPIE_AGENT_SHELL_PROGRAM".into(),
        agent_shell.program.to_string_lossy().into_owned(),
    ));
    let agents_config = config();
    match active_extensions() {
        Ok(paths) => options.extensions = paths,
        Err(error) => eprintln!("copie: {error}"),
    }
    if ctx.control.port != 0 {
        options.env.push((
            "COPIE_CONTROL_PORT".into(),
            ctx.control.port.to_string(),
        ));
        options.env.push((
            "COPIE_SESSION_TOKEN".into(),
            session_token.to_string(),
        ));
    }
    if agents_config.rust_tools {
        options
            .env
            .push(("COPIE_RUST_TOOLS".into(), "1".to_string()));
    }
    if !env.role.is_empty() {
        options
            .env
            .push(("COPIE_AGENT_ROLE".into(), env.role.clone()));
        if let Some(project_id) = &env.project_id {
            options
                .env
                .push(("COPIE_PROJECT_ID".into(), project_id.clone()));
        }
        if let Some(function) = &env.worker_function {
            options
                .env
                .push(("COPIE_WORKER_FUNCTION".into(), function.clone()));
        }
        if let Some(task_role) = env.task_role.as_deref().filter(|role| !role.trim().is_empty()) {
            options
                .env
                .push(("COPIE_TASK_ROLE".into(), task_role.to_string()));
        }
        if let Some(skills) = env.skills.as_ref().filter(|skills| !skills.is_empty()) {
            options.env.push((
                "COPIE_TASK_SKILLS".into(),
                skills.join(","),
            ));
        }
        options.model = tier_model_for_role(&env.role);
    }
    if let Some(binding) = binding {
        options.env.push((
            "COPIE_PARENT_SESSION_ID".into(),
            binding.parent_session_id.clone(),
        ));
        options
            .env
            .push(("COPIE_AGENT_LABEL".into(), binding.label.clone()));
    }
    // Static prompt (L0 common + L1 role + worker function) comes from the
    // prompt assets; legacy child sessions keep the plain subagent prompt.
    options.append_system_prompt = match env.profile() {
        Some(profile) => match prompts::static_system(&profile) {
            Ok((text, _)) => Some(match env.task_role.as_deref().filter(|role| !role.trim().is_empty()) {
                Some(task_role) => format!("{text}\n\n{task_role}"),
                None => text,
            }),
            Err(error) => {
                eprintln!("copie: could not build the role prompt: {error}");
                None
            }
        },
        None if binding.is_some() => Some(CHILD_SYSTEM_PROMPT.to_string()),
        None => None,
    };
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
        .name("copie-subagents".into())
        .spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let ctx = ctx.clone();
                        let _ = std::thread::Builder::new()
                            .name("copie-subagent-rpc".into())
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
        } else if name == "x-copie-token" {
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

pub(super) fn handle_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    expire_questions(ctx);
    match method {
        "config" => {
            let config = config();
            Ok(json!({
                "subagents": config.subagents,
                "swarm": config.swarm,
                "personal": config.personal,
                "background_wake": config.background_wake,
                "project_workers": config.project_workers,
                "task_leads_per_personal": config.task_leads_per_personal,
                "direct_workers_per_personal": config.direct_workers_per_personal,
                "compact_percent": config.compact_percent,
                "clarify_rounds": config.clarify_rounds,
                "clarify_timeout_min": config.clarify_timeout_min,
                "project_daily_budget": config.project_daily_budget,
                "task_token_budget": config.task_token_budget,
                "compact_strategy": config.compact_strategy,
                "coordination": config.coordination,
                "rust_tools": config.rust_tools,
                "memory_auto_recall": config.memory_auto_recall,
                "personal_model": config.personal_model,
                "project_model": config.project_model,
                "worker_model": config.worker_model,
            }))
        }
        "tool_ls" => super::tools::ls_rpc(params),
        "spawn" => spawn_child(ctx, caller_session_id, params),
        "task_dispatch" => task_dispatch_rpc(ctx, caller_session_id, params),
        "swarm" => swarm_spawn(ctx, caller_session_id, params),
        "send" => send_to_child(ctx, caller_session_id, params),
        "status" => child_status(ctx, caller_session_id, params),
        "abort" => abort_child(ctx, caller_session_id, params),
        "report" => report_to_parent(ctx, caller_session_id, params),
        "swarm_post" => post_to_swarm(ctx, caller_session_id, params),
        "project_list" => project_list(ctx, caller_session_id, params),
        "project_create" => project_create(ctx, caller_session_id, params),
        "project_send" => project_send(ctx, caller_session_id, params),
        "project_clarify" => project_clarify(ctx, caller_session_id, params),
        "project_status" => project_status(ctx, caller_session_id, params),
        "ask_user" => ask_user(ctx, caller_session_id, params),
        "question_answer" => question_answer(ctx, caller_session_id, params),
        "request_cross_project_access" => {
            request_cross_project_access(ctx, caller_session_id, params)
        }
        "cross_project_grants" => cross_project_grants(ctx, caller_session_id, params),
        "cross_project_revoke" => cross_project_revoke(ctx, caller_session_id, params),
        // Memory tools: the caller identity comes from the Bridge's session
        // records, never from the tool parameters.
        "memory_search" | "memory_save" | "memory_update" | "memory_forget"
        | "memory_read" | "memory_doctor" | "memory_consolidate" => {
            memory_rpc(ctx, caller_session_id, method, params)
        }
        "memory_candidates" | "memory_promote" | "memory_reject" | "memory_feedback"
        | "memory_demote" => memory_promotion_rpc(ctx, caller_session_id, method, params),
        "memory_topics" => {
            let caller = memory_caller(ctx, caller_session_id)?;
            memory::topics_at(&ctx.memory_store, &caller, params)
        }
        "memory_archive" => {
            let caller = memory_caller(ctx, caller_session_id)?;
            memory::archive_before_compact_at(&ctx.memory_store, &caller, params)?;
            Ok(json!({"ok": true}))
        }
        "memory_summary" => {
            let caller = memory_caller(ctx, caller_session_id)?;
            memory::write_compact_summary_at(&ctx.memory_store, &caller, params)?;
            Ok(json!({"ok": true}))
        }
        "file_check" => file_check_rpc(ctx, caller_session_id, params),
        "file_touch" => file_touch_rpc(ctx, caller_session_id, params),
        "file_seen" => file_seen_rpc(ctx, caller_session_id, params),
        "file_lease" => file_lease_rpc(ctx, caller_session_id, params),
        "file_release" => file_release_rpc(ctx, caller_session_id, params),
        "prompt_dynamic" => prompt_dynamic_rpc(ctx, caller_session_id, params),
        "personal_relocate" => {
            let caller = resolve_caller(ctx, caller_session_id);
            if caller.role != "personal" {
                return Err("E_ROLE_TOOL_DENIED: only the Personal Assistant can relocate itself".into());
            }
            let working_dir = param_string(params, "working_dir")
                .ok_or_else(|| "E_LIMIT: working_dir is required".to_string())?;
            super::relocate_personal(ctx, &working_dir)
        }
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

/// A session may spawn children when it is a root session or a Project Lead.
/// Workers never spawn, and the Personal Agent only creates projects through
/// `project_create`.
pub(super) fn validate_spawn_parent(
    meta: &sessions::SessionMeta,
    record: Option<&SubagentRecord>,
) -> Result<(), String> {
    match record {
        Some(record) => match record.role.as_deref() {
            Some("project") => Ok(()),
            Some("personal") => Err(
                "E_ROLE_TOOL_DENIED: the Personal Assistant creates projects with project_create, not subagents"
                    .into(),
            ),
            _ => Err("E_ROLE_TOOL_DENIED: workers cannot spawn subagents".into()),
        },
        None if meta.parent_session_id.is_some() => Err(
            "E_ROLE_TOOL_DENIED: subagents can only be started by a root session or a project lead"
                .into(),
        ),
        None => Ok(()),
    }
}

fn ensure_root_parent(
    ctx: &BridgeContext,
    parent_id: &str,
) -> Result<sessions::SessionMeta, String> {
    let meta = sessions::find_session(parent_id)
        .ok_or_else(|| format!("parent session file not found for {parent_id}"))?;
    validate_spawn_parent(&meta, ctx.subagents.get(parent_id).as_ref())?;
    Ok(meta)
}

/// The active-worker limit for a parent: the project's override when set,
/// otherwise `[agents] project_workers` (default 3), clamped to 1..=4.
fn worker_limit_for_with_config(
    ctx: &BridgeContext,
    caller: &Caller,
    config: &AgentsConfig,
) -> u32 {
    let configured = config.project_workers;
    caller
        .project_id
        .as_deref()
        .and_then(|project_id| ctx.projects.get(project_id))
        .and_then(|project| project.worker_limit)
        .unwrap_or(configured)
        .clamp(1, MAX_PROJECT_WORKERS as u32)
}

/// The prompt profile a new worker of this function gets.
fn worker_profile(worker_function: &str) -> prompts::PromptProfile {
    let function = prompts::WorkerFunction::parse(worker_function)
        .unwrap_or(prompts::WorkerFunction::General);
    prompts::PromptProfile::worker(function)
}

/// Render a `task_brief` object into the task segment for this worker.
fn render_worker_brief(
    worker_function: &str,
    task_brief: &Value,
) -> Result<String, String> {
    let template = match worker_function {
        "verify" | "review" => prompts::TaskTemplate::ReviewerBrief,
        _ => prompts::TaskTemplate::WorkerBrief,
    };
    prompts::render_task(template, task_brief).map_err(|error| error.to_string())
}

/// Render a structured brief for a worker that is not `task_dispatch`, filling
/// the two template identifiers from the dispatch when the caller omitted them.
/// Everything else (acceptance criteria, refs, diff_refs, test commands) must
/// still come from the caller, so a structured brief cannot silently become a
/// bare one-liner.
fn render_worker_brief_with_defaults(
    worker_function: &str,
    task_brief: &Value,
    task_id: &str,
) -> Result<String, String> {
    let mut fields = task_brief.clone();
    if let Some(object) = fields.as_object_mut() {
        object
            .entry("task_id")
            .or_insert_with(|| json!(task_id.to_string()));
        object
            .entry("worker_function")
            .or_insert_with(|| json!(worker_function.to_string()));
    }
    render_worker_brief(worker_function, &fields)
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

/// What kind of agent `spawn_child_inner` starts.
struct SpawnSpec<'a> {
    /// `project` for a Project Lead, `worker` for everyone else.
    role: &'a str,
    project_id: Option<&'a str>,
    worker_function: Option<&'a str>,
    /// Rendered task segment (IntentBrief/TaskBrief); replaces the raw task
    /// text as the first message when present.
    task_brief: Option<String>,
}

fn spawn_child(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let parent_id = require_parent_caller(caller_session_id, params)?;
    let caller = resolve_caller(ctx, parent_id);
    if caller.role == "personal" {
        return Err(
            "E_ROLE_TOOL_DENIED: the Personal Assistant creates projects with project_create, not subagents"
                .into(),
        );
    }
    let worker_function = param_string(params, "worker_function")
        .unwrap_or_else(|| "general".to_string());
    if prompts::WorkerFunction::parse(&worker_function).is_none() {
        return Err(format!(
            "E_LIMIT: unknown worker_function {worker_function}"
        ));
    }
    let task_brief = match params.get("task_brief").filter(|value| value.is_object()) {
        Some(brief) => Some(render_worker_brief_with_defaults(
            &worker_function,
            brief,
            &projects::new_id("task"),
        )?),
        None => None,
    };
    let spec = SpawnSpec {
        role: "worker",
        project_id: caller.project_id.as_deref(),
        worker_function: Some(&worker_function),
        task_brief,
    };
    let record = spawn_child_inner(ctx, parent_id, params, None, &spec)?;
    Ok(json!({
        "session_id": record.session_id,
        "label": record.label,
        "status": record.status,
        "swarm_id": record.swarm_id,
        "task_id": record.task_id,
        "worker_function": record.worker_function,
        "prompt_version": record.prompt_version,
        "prompt_hash": record.prompt_hash,
    }))
}

/// Start a worker directly under the Personal Assistant for one scoped task,
/// without a Project Lead in between. The caller must be Personal; the brief is
/// the same TaskBrief a Project Lead writes for a worker, so the worker still
/// gets explicit scope, acceptance criteria and refs.
fn task_dispatch_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "task_dispatch")?;
    let worker_function = param_string(params, "worker_function")
        .unwrap_or_else(|| "general".to_string());
    if prompts::WorkerFunction::parse(&worker_function).is_none() {
        return Err(format!("E_LIMIT: unknown worker_function {worker_function}"));
    }
    let mut fields = match params.get("task_brief").or_else(|| params.get("brief")) {
        Some(brief) if brief.is_object() => brief.clone(),
        _ => {
            let mut object = serde_json::Map::new();
            for key in [
                "goal",
                "user_quote",
                "scope_in",
                "scope_out",
                "assumptions",
                "acceptance_criteria",
                "dod",
                "constraints",
                "allowed_paths",
                "ops",
                "budget",
                "refs",
                "diff_refs",
                "focus",
                "risk_level",
                "test_commands",
                "skip_style",
                "output_format",
                "task_prompt",
                "skills",
            ] {
                if let Some(value) = params.get(key) {
                    object.insert(key.to_string(), value.clone());
                }
            }
            Value::Object(object)
        }
    };
    let task_id = projects::new_id("task");
    if let Some(object) = fields.as_object_mut() {
        object.entry("task_id").or_insert_with(|| json!(task_id));
        object
            .entry("worker_function")
            .or_insert_with(|| json!(worker_function));
    }
    let task_brief = render_worker_brief(&worker_function, &fields).map_err(|error| {
        format!(
            "E_INVALID: task_dispatch requires a TaskBrief (goal, scope_in, scope_out, acceptance_criteria and refs) — {error}"
        )
    })?;
    let project_id = param_string(params, "project_id").filter(|id| !id.trim().is_empty());
    let project = match project_id.as_deref() {
        Some(id) => Some(
            ctx.projects
                .get(id)
                .ok_or_else(|| format!("E_LIMIT: unknown project {id}"))?,
        ),
        None => None,
    };
    let cwd = match (&project, param_string(params, "cwd")) {
        (Some(project), _) => PathBuf::from(&project.root),
        (None, Some(raw)) => {
            let path = PathBuf::from(&raw);
            if !path.is_dir() {
                return Err(format!(
                    "E_INVALID: task_dispatch cwd is not a directory: {}",
                    path.display()
                ));
            }
            PathBuf::from(projects::canonical_root(&path))
        }
        (None, None) => {
            return Err(
                "E_INVALID: task_dispatch requires cwd (the worker's working directory) or project_id"
                    .into(),
            )
        }
    };
    let task = param_string(params, "task")
        .or_else(|| param_string(params, "goal"))
        .unwrap_or_else(|| "dispatched task".to_string());
    let mut spawn_params = params.clone();
    if let Some(object) = spawn_params.as_object_mut() {
        object.insert("task".into(), json!(task));
        object.insert("cwd".into(), json!(cwd.to_string_lossy()));
    }
    let spec = SpawnSpec {
        role: "worker",
        project_id: project.as_ref().map(|project| project.project_id.as_str()),
        worker_function: Some(&worker_function),
        task_brief: Some(task_brief),
    };
    let record = spawn_child_inner(ctx, caller_session_id, &spawn_params, None, &spec)?;
    let mut result = json!({
        "session_id": record.session_id,
        "label": record.label,
        "status": record.status,
        "worker_function": worker_function,
        "project_id": record.project_id,
        "cwd": record.cwd,
        "prompt_version": record.prompt_version,
        "prompt_hash": record.prompt_hash,
    });
    if let Some(task_role) = record.task_role.as_deref() {
        result["task_role"] = json!(task_role);
    }
    if let Some(skills) = record.skills.as_ref() {
        result["skills"] = json!(skills);
    }
    Ok(result)
}

/// Dispatcher-authored task role overlay for a dispatched worker, rendered
/// and validated before any process starts. `None` when the dispatcher sent no
/// `task_prompt`; an invalid object is an `E_INVALID` error so a typo cannot
/// silently drop the role the dispatcher intended.
fn task_role_from_params(params: &Value) -> Result<Option<String>, String> {
    let Some(raw) = params.get("task_prompt") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    prompts::render_task_role(raw).map(Some)
}

/// Validate a dispatcher-chosen skills whitelist. Only names are carried; the
/// worker's extension filters its installed skill list down to these names and
/// keeps the progressive-disclosure catalog, never the skill bodies.
fn skills_from_params(params: &Value) -> Result<Option<Vec<String>>, String> {
    let Some(raw) = params.get("skills") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let items = raw
        .as_array()
        .ok_or_else(|| "E_INVALID: skills must be an array of skill names".to_string())?;
    if items.len() > 8 {
        return Err("E_INVALID: skills allows at most 8 entries".into());
    }
    let mut out = Vec::new();
    for item in items {
        let Some(name) = item.as_str() else {
            return Err("E_INVALID: skills entries must be strings".into());
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if name.len() > 80 {
            return Err("E_INVALID: a skill name is longer than 80 characters".into());
        }
        if !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

fn spawn_child_inner(
    ctx: &BridgeContext,
    parent_id: &str,
    params: &Value,
    swarm_link: Option<(&str, &str)>,
    spec: &SpawnSpec<'_>,
) -> Result<SubagentRecord, String> {
    let task = param_string(params, "task").ok_or_else(|| "task is required".to_string())?;
    // Validate the dispatcher's task role overlay and skills whitelist before
    // any process starts, so a malformed value fails fast with E_INVALID.
    let task_role = task_role_from_params(params)?;
    let skills = skills_from_params(params)?;
    let label = param_string(params, "label")
        .map(|label| truncate_label(&label))
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| default_label(&task));
    let parent_meta = ensure_root_parent(ctx, parent_id)?;
    let parent_file = parent_meta.path.clone();
    let parent_caller = resolve_caller(ctx, parent_id);
    let budget_project = parent_caller
        .project_id
        .clone()
        .or_else(|| spec.project_id.map(str::to_string));
    if let Some(project_id) = budget_project.as_deref() {
        let budget = project_budget_status(ctx, project_id);
        if let Some(reason) = budget_block_reason(project_id, &budget) {
            return Err(reason);
        }
    }
    if let Some(reason) = task_budget_block_reason(ctx, &parent_caller) {
        return Err(reason);
    }
    let _spawn_guard = ctx.subagents.lock_spawn();
    let agents_config = config();
    ctx.subagents.ensure_spawn_allowed(
        parent_id,
        &parent_caller.role,
        spec.role,
        worker_limit_for_with_config(ctx, &parent_caller, &agents_config),
        agents_config.task_leads_per_personal,
        agents_config.direct_workers_per_personal,
    )?;
    // A cross-project worker must be handed a narrowed child grant up front;
    // the parent grant has to still be active.
    let parent_grant_id = param_string(params, "grant_id");
    if let Some(grant_id) = &parent_grant_id {
        let parent_grant = ctx
            .grants
            .get(grant_id)
            .ok_or_else(|| format!("E_SCOPE_DENIED: grant {grant_id} does not exist"))?;
        if !parent_grant.is_active() {
            return Err(format!(
                "E_SCOPE_DENIED: grant {grant_id} is {}",
                parent_grant.status
            ));
        }
        if parent_caller.project_id.as_deref() != Some(parent_grant.from_project_id.as_str()) {
            return Err("E_SCOPE_DENIED: that grant does not belong to this project".into());
        }
    }
    let cwd = param_string(params, "cwd")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| {
            parent_caller
                .root
                .as_deref()
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
        })
        .or_else(|| {
            parent_meta
                .cwd
                .as_deref()
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
        })
        .unwrap_or_else(default_cwd);
    let launch = PiLaunch::resolve()?;
    let extensions = active_extensions()?;
    let session_token = ctx.control.issue_token();
    let env = AgentEnv {
        role: spec.role.to_string(),
        project_id: spec.project_id.map(str::to_string),
        worker_function: spec.worker_function.map(str::to_string),
        task_role: task_role.clone(),
        skills: skills.clone(),
    };
    let mut options = base_options(ctx, None, &env, &session_token);
    options.extensions = extensions;
    options.env.push((
        "COPIE_PARENT_SESSION_ID".into(),
        parent_id.to_string(),
    ));
    options.env.push(("COPIE_AGENT_LABEL".into(), label.clone()));
    if let Some((swarm_id, task_id)) = swarm_link {
        options
            .env
            .push(("COPIE_SWARM_ID".into(), swarm_id.to_string()));
        options
            .env
            .push(("COPIE_SWARM_TASK_ID".into(), task_id.to_string()));
    }
    if let Some(model) = param_string(params, "model") {
        options.model = Some(model);
    }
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
        eprintln!("copie: could not name subagent {child_id}: {error}");
    }
    let profile = match spec.role {
        "project" => prompts::PromptProfile::project_lead(),
        "worker" => worker_profile(spec.worker_function.unwrap_or("general")),
        _ => prompts::PromptProfile::worker(prompts::WorkerFunction::General),
    };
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
        role: Some(spec.role.to_string()),
        project_id: spec.project_id.map(str::to_string),
        worker_function: spec.worker_function.map(str::to_string),
        needs_user: None,
        question_id: None,
        prompt_version: Some(prompts::prompt_version(&profile)),
        prompt_hash: Some(prompts::prompt_hash(&profile)),
        task_brief: spec.task_brief.clone(),
        project_task_id: parent_caller.task_id.clone(),
        task_role,
        skills,
    };
    // A cross-project worker gets its own narrowed grant bound to its session;
    // revoking the parent cascades to it.
    if let Some(grant_id) = &parent_grant_id {
        let Some(parent_grant) = ctx.grants.get(grant_id) else {
            let _ = terminate_child(ctx, &child_id, "parent grant vanished");
            return Err(format!("E_SCOPE_DENIED: grant {grant_id} does not exist"));
        };
        let child_grant = grants::CrossProjectGrant {
            grant_id: String::new(),
            parent_grant_id: Some(grant_id.clone()),
            session_id: Some(child_id.clone()),
            task_id: parent_grant.task_id.clone(),
            granted_by: parent_grant.granted_by.clone(),
            evidence: parent_grant.evidence.clone(),
            memory_access: parent_grant.memory_access.clone(),
            ..parent_grant.clone()
        };
        if let Err(error) = ctx.grants.create(child_grant, now_ms()) {
            let _ = terminate_child(ctx, &child_id, "child grant rejected");
            return Err(error);
        }
    }
    ctx.subagents.put(record.clone());
    let (tx, rx) = channel();
    let binding = SubagentBinding {
        parent_session_id: parent_id.to_string(),
        label: label.clone(),
        child_id: child_id.clone(),
        workers: ctx.workers.clone(),
        updates: ctx.updates.clone(),
        store: ctx.subagents.clone(),
        ctx: ctx.clone(),
    };
    let worker_id = child_id.clone();
    let worker_ctx = ctx.clone();
    let worker_binding = binding.clone();
    let worker_tx = tx.clone();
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
                worker_tx,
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
    let task_text = record.task_brief.clone().unwrap_or_else(|| task.clone());
    let prompt = format!("Task from the parent session:\n\n{task_text}");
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
    let caller = resolve_caller(ctx, session_id);
    let mut env = AgentEnv::for_caller(&caller);
    if let Some(record) = ctx.subagents.get(session_id) {
        env.task_role = record.task_role.clone();
        env.skills = record.skills.clone();
    }
    let mut options = base_options(ctx, binding.as_ref(), &env, &session_token);
    if let Some(record) = ctx.subagents.get(session_id) {
        if let Some(swarm_id) = record.swarm_id {
            options
                .env
                .push(("COPIE_SWARM_ID".into(), swarm_id));
        }
        if let Some(task_id) = record.task_id {
            options
                .env
                .push(("COPIE_SWARM_TASK_ID".into(), task_id));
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
    let worker_tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("pi-session-{session_id}"))
        .spawn(move || {
            session_worker(&worker_id, rpc, None, rx, ctx_thread, binding, worker_tx);
        })
        .map_err(|error| format!("could not start session worker: {error}"));
    if let Err(error) = spawned {
        ctx.control.revoke_token(&session_token);
        return Err(error);
    }
    lock_workers(&ctx.workers).insert(session_id.to_string(), tx);
    Ok(())
}

pub(super) fn inject_to_worker(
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
    let record = require_child_of(ctx, &child_id, &parent_id)?;
    let mode = match param_string(params, "mode").as_deref() {
        Some("followUp" | "followup" | "follow_up") => InjectMode::FollowUp,
        Some("steer") | None => InjectMode::Steer,
        Some(other) => return Err(format!("E_LIMIT: unknown delivery mode {other}")),
    };
    // A new task may carry a rendered task segment; the static system prompt is
    // never rebuilt for the same session.
    let segment = match params.get("task_brief").filter(|value| value.is_object()) {
        Some(brief) => {
            let function = param_string(params, "worker_function")
                .or_else(|| record.worker_function.clone())
                .unwrap_or_else(|| "general".to_string());
            if prompts::WorkerFunction::parse(&function).is_none() {
                return Err(format!("E_LIMIT: unknown worker_function {function}"));
            }
            let task_id = record
                .task_id
                .clone()
                .unwrap_or_else(|| projects::new_id("task"));
            Some(render_worker_brief_with_defaults(&function, brief, &task_id)?)
        }
        None => None,
    };
    let message = match segment {
        Some(segment) => format!("{segment}\n\n{message}"),
        None => message,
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
        ctx,
        &record.parent_session_id,
        messages::KIND_RESULT,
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

/// Did this turn change code? This decides whether a `result` owes test
/// evidence, so it comes from facts rather than from the worker's label: an
/// observed edit (the coordination table) or the worker's own `code_changed`
/// declaration. A worker that only read files owes nothing, and a review worker
/// that fixed a bug owes exactly what a dev worker would.
fn worker_changed_code(ctx: &BridgeContext, caller: &Caller, params: &Value) -> bool {
    if caller.role != "worker" {
        return false;
    }
    if params.get("code_changed").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    ctx.coordination.has_writes(&caller.session_id)
}

fn report_to_parent(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let child_id = require_caller(caller_session_id)?.to_string();
    require_session_param_matches(&child_id, params)?;
    let message = param_string(params, "message")
        .or_else(|| param_string(params, "summary"))
        .ok_or_else(|| "message is required".to_string())?;
    let record = ctx
        .subagents
        .get(&child_id)
        .ok_or_else(|| "parent session is unknown for this subagent".to_string())?;
    if let Some(reported_parent) = param_string(params, "parent_session_id")
        && reported_parent != record.parent_session_id
    {
        return Err("parent_session_id does not match this subagent's parent".into());
    }
    let caller = resolve_caller(ctx, &child_id);
    let parent_id = record.parent_session_id.clone();
    let label = if record.label.trim().is_empty() {
        "subagent".to_string()
    } else {
        record.label.clone()
    };
    let kind = param_string(params, "kind").unwrap_or_else(|| messages::KIND_PROGRESS.into());
    if !messages::is_known_kind(&kind) {
        return Err(format!("E_LIMIT: unknown report kind {kind}"));
    }
    let now = now_ms();
    let audit = |decision: &str, extra: Value| {
        let mut entry = json!({
            "ts": now,
            "decision": decision,
            "session_id": child_id,
            "role": caller.role,
            "worker_function": caller.worker_function,
            "project_id": caller.project_id,
            "kind": kind,
        });
        if let (Some(target), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        memory::audit_test_integrity_at(&ctx.audit_dir, &entry);
    };
    // A result that changed code must carry real test evidence and a no-gaming
    // declaration; rejections are audited. What counts as "changed code" is
    // observed, not inferred from the worker's function label.
    if kind == messages::KIND_RESULT {
        let code_writing = worker_changed_code(ctx, &caller, params);
        match messages::validate_result_evidence(&caller.role, code_writing, params) {
            Ok(evidence) => {
                let changes = params
                    .get("test_changes")
                    .and_then(Value::as_array)
                    .filter(|changes| !changes.is_empty());
                if let Some(changes) = changes {
                    audit("test_changes", json!({"test_changes": changes}));
                }
                if evidence.verification_level.as_deref() == Some("high") {
                    audit(
                        "high_risk",
                        json!({
                            "acceptance_evidence": evidence.acceptance_evidence,
                            "independent_verification": evidence.independent_verification,
                        }),
                    );
                }
            }
            Err(error) => {
                let code = error.split(':').next().unwrap_or_default().to_string();
                audit("reject", json!({"code": code, "reason": error}));
                return Err(error);
            }
        }
    }
    let needs_user = params.get("needs_user").and_then(Value::as_bool);
    let options = questions::parse_options(params)?;
    let mut question_id = param_string(params, "question_id");
    let mut next_status = record.status.clone();
    let mut project_name = String::new();
    if caller.role == "project" {
        // A Project Lead's question or block waits on Personal, never directly
        // on the person: `needs_user` is a hint, and only ask_user reaches
        // waiting_user.
        if let Some(project_id) = caller.project_id.clone() {
            let project = ctx.projects.get(&project_id);
            project_name = project
                .as_ref()
                .map(|project| project.name.clone())
                .unwrap_or_else(|| label.clone());
            match kind.as_str() {
                messages::KIND_QUESTION | messages::KIND_BLOCKED => {
                    next_status = projects::STATUS_WAITING_AGENT.to_string();
                    let record = ctx.questions.record_question(
                        &project_id,
                        &child_id,
                        &message,
                        "",
                        options.clone(),
                        &param_string(params, "recommendation").unwrap_or_default(),
                        needs_user.unwrap_or(false),
                        now,
                    );
                    let record = ctx
                        .questions
                        .set_timeout(&record.question_id, config().clarify_timeout_min, now)
                        .unwrap_or(record);
                    question_id = Some(record.question_id.clone());
                    ctx.projects.update(&project_id, |project| {
                        project.status = projects::STATUS_WAITING_AGENT.into();
                        project.last_summary = messages::bound_summary(&kind, &message);
                    });
                }
                messages::KIND_RESULT => {
                    let status = if matches!(record.status.as_str(), "error" | "failed" | "crashed") {
                        projects::STATUS_FAILED
                    } else {
                        projects::STATUS_DONE
                    };
                    next_status = status.to_string();
                    ctx.projects.update(&project_id, |project| {
                        project.status = status.to_string();
                        project.last_summary = messages::bound_summary(&kind, &message);
                    });
                    // A finished task ends its task-bound grants.
                    ctx.grants
                        .invalidate_session(&child_id, grants::REASON_TASK_END, now);
                }
                _ => {
                    ctx.projects.update(&project_id, |project| {
                        project.last_summary = messages::bound_summary(&kind, &message);
                    });
                }
            }
        }
    } else if matches!(kind.as_str(), messages::KIND_QUESTION | messages::KIND_BLOCKED) {
        next_status = "blocked".into();
    }
    let mut updated = record.clone();
    if kind == messages::KIND_RESULT {
        ctx.explicit_results
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(child_id.clone(), now);
    }
    ctx.subagents
        .update_child_status(&child_id, &next_status, Some(message.clone()));
    updated = ctx.subagents.get(&child_id).unwrap_or(updated);
    if updated.question_id != question_id || updated.needs_user != needs_user {
        updated.question_id = question_id.clone();
        updated.needs_user = needs_user;
        ctx.subagents.put(updated);
    }
    ctx.subagents.refresh_sessions(ctx.updates.clone());
    let mut content = if caller.role == "project" {
        format!(
            "[project \"{project_name}\" {kind}]\n{}",
            truncate_report(&message)
        )
    } else {
        format!("[subagent \"{label}\" {kind}]\n{}", truncate_report(&message))
    };
    let suggestions = memory_suggestion_lines(params);
    if !suggestions.is_empty() {
        content.push_str("\n[memory_suggestions]\n");
        content.push_str(&suggestions);
    }
    deliver_to_parent(ctx, &parent_id, &kind, content);
    Ok(json!({
        "delivered": true,
        "parent_session_id": parent_id,
        "question_id": question_id,
        "kind": kind,
    }))
}

/// Optional worker memory suggestions: at most two short, non-secret lines
/// forwarded to the parent so a Project Lead or Personal can decide whether to
/// persist them. Suggestions never write long-term memory by themselves.
fn memory_suggestion_lines(params: &Value) -> String {
    let Some(items) = params.get("memory_suggestions").and_then(Value::as_array) else {
        return String::new();
    };
    let mut lines = Vec::new();
    for item in items.iter().take(2) {
        let raw = item
            .get("text")
            .and_then(Value::as_str)
            .or_else(|| item.as_str())
            .unwrap_or("")
            .trim();
        if raw.is_empty() || raw.chars().count() > 240 || memory::looks_like_secret(raw) {
            continue;
        }
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|kind| {
                matches!(
                    *kind,
                    "preference" | "decision" | "rule" | "lesson" | "pattern" | "fact" | "note"
                )
            })
            .unwrap_or("note");
        let text: String = raw
            .replace(['\n', '\r'], " ")
            .chars()
            .take(200)
            .collect();
        let why = item
            .get("why")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|why| !why.is_empty())
            .map(|why| {
                let value: String = why.replace(['\n', '\r'], " ").chars().take(80).collect();
                format!("（依据：{value}）")
            })
            .unwrap_or_default();
        lines.push(format!("- [{kind}] {text}{why}"));
    }
    lines.join("\n")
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

fn require_personal(caller: &Caller, method: &str) -> Result<(), String> {
    if caller.role == "personal" {
        Ok(())
    } else {
        Err(format!(
            "E_ROLE_TOOL_DENIED: {method} is only available to the Personal Assistant"
        ))
    }
}

/// The memory caller bound by the Bridge for this session.
fn memory_caller(ctx: &BridgeContext, session_id: &str) -> Result<memory::Caller, String> {
    let caller = resolve_caller(ctx, session_id);
    if !matches!(caller.role.as_str(), "personal" | "project" | "worker") {
        return Err("E_SCOPE_DENIED: memory tools require an agent role".into());
    }
    Ok(memory::Caller {
        role: caller.role,
        session_id: caller.session_id,
        project_id: caller.project_id,
        root: caller.root,
    })
}

fn memory_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = memory_caller(ctx, caller_session_id)?;
    let params = match method {
        "memory_search" | "memory_read" => resolve_memory_grant(ctx, &caller, params)?,
        _ => params.clone(),
    };
    if method == "memory_search" || method == "memory_read" {
        let limit = if method == "memory_search" {
            memory::MEMORY_SEARCH_MAX_PER_TURN
        } else {
            memory::MEMORY_READ_MAX_PER_TURN
        };
        let mut guard = ctx
            .memory_turn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let usage = guard.entry(caller_session_id.to_string()).or_default();
        let used = if method == "memory_search" {
            usage.search
        } else {
            usage.read
        };
        if used >= limit as u32 {
            return Err(format!(
                "E_BUDGET: {method} limit reached for this turn ({limit})"
            ));
        }
    }
    let store = &ctx.memory_store;
    let result = match method {
        "memory_search" => memory::search_at(store, &caller, &params),
        "memory_save" => memory::save_at(store, &caller, &params),
        "memory_update" => memory::update_at(store, &caller, &params),
        "memory_forget" => memory::forget_at(store, &caller, &params),
        "memory_read" => memory::read_at(store, &caller, &params),
        "memory_doctor" => memory::doctor_at(store, &caller, &params),
        "memory_consolidate" => memory::consolidate_at(store, &caller, &params),
        other => Err(format!("E_LIMIT: unknown memory method {other}")),
    };
    if result.is_ok() && (method == "memory_search" || method == "memory_read") {
        let mut guard = ctx
            .memory_turn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let usage = guard.entry(caller_session_id.to_string()).or_default();
        if method == "memory_search" {
            usage.search = usage.search.saturating_add(1);
        } else {
            usage.read = usage.read.saturating_add(1);
        }
    }
    result
}

/// Resolve a `grant_id` from the Bridge's grant store into the read-only grant
/// object `memory.rs` consumes. The caller's own project and session must own
/// the grant; a revoked or expired grant is passed through with `active: false`
/// so memory.rs reports `E_SCOPE_AUTH_REQUIRED`.
fn resolve_memory_grant(
    ctx: &BridgeContext,
    caller: &memory::Caller,
    params: &Value,
) -> Result<Value, String> {
    let Some(grant_id) = param_string(params, "grant_id") else {
        return Ok(params.clone());
    };
    if params.get("grant").is_some_and(Value::is_object) {
        return Ok(params.clone());
    }
    ctx.grants.expire(now_ms());
    let grant = ctx
        .grants
        .get(&grant_id)
        .ok_or_else(|| format!("E_SCOPE_DENIED: grant {grant_id} does not exist"))?;
    if caller.role != "personal"
        && caller.project_id.as_deref() != Some(grant.from_project_id.as_str())
    {
        return Err("E_SCOPE_DENIED: that grant does not belong to this project".into());
    }
    if let Some(bound) = grant.session_id.as_deref()
        && caller.role != "personal"
        && bound != caller.session_id
    {
        return Err("E_SCOPE_DENIED: that grant is bound to another session".into());
    }
    let Some(access) = grant.memory_access.as_ref() else {
        return Err(format!(
            "E_SCOPE_AUTH_REQUIRED: grant {grant_id} does not include project memory access"
        ));
    };
    let Some(target_project_id) = grant.target_project_id.clone() else {
        return Err(format!(
            "E_SCOPE_AUTH_REQUIRED: grant {grant_id} does not name a target project"
        ));
    };
    let mut resolved = params.clone();
    if let Some(object) = resolved.as_object_mut() {
        let mut grant_object = json!({
            "grant_id": grant.grant_id,
            "from_project_id": grant.from_project_id,
            "target_project_id": target_project_id,
            "active": grant.is_active(),
            "include": access.include,
            "include_sessions": false,
            "include_daily": false,
        });
        if !access.topics.is_empty() {
            grant_object["topics"] = json!(access.topics);
        }
        object.insert("grant".into(), grant_object);
    }
    Ok(resolved)
}

/// `before_agent_start` dynamic context (`copie_memory`, `copie_memory_recall`,
/// `copie_projects`). The stable core section stays unchanged; automatic recall
/// is emitted as a separate section so the prompt-cache prefix is preserved.
fn prompt_dynamic_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let config = config();
    prompt_dynamic_with_config(ctx, caller_session_id, params, &config)
}

fn prompt_dynamic_with_config(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
    config: &AgentsConfig,
) -> Result<Value, String> {
    // Each new turn gets a fresh memory tool budget.
    ctx.memory_turn
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(caller_session_id);
    let caller = resolve_caller(ctx, caller_session_id);
    let mut sections = serde_json::Map::new();
    if matches!(caller.role.as_str(), "personal" | "project") {
        if let Ok(memory_caller) = memory_caller(ctx, caller_session_id) {
            let memory = memory::inject_block_at(&ctx.memory_store, &memory_caller);
            if !memory.trim().is_empty() {
                sections.insert("copie_memory".into(), json!(memory));
            }
            let prompt = params.get("prompt").and_then(Value::as_str).unwrap_or("");
            if config.memory_auto_recall && !prompt.trim().is_empty() {
                if let Ok(recall_caller) = memory_caller.to_memory_caller() {
                    if let Ok(recall) = ctx.memory_store.auto_recall(&recall_caller, prompt) {
                        if !recall.trim().is_empty() {
                            sections.insert("copie_memory_recall".into(), json!(recall));
                        }
                    }
                }
            }
        }
    }
    if let Some(budget) = budget_section(ctx, &caller) {
        sections.insert("copie_budget".into(), json!(budget));
    }
    if let Some(parallel) = parallel_section(ctx, &caller) {
        sections.insert("copie_parallel".into(), json!(parallel));
    }
    if caller.role == "personal" {
        let active_projects: Vec<projects::ProjectRecord> = ctx
            .projects
            .list()
            .into_iter()
            .filter(|project| !project.archived)
            .collect();
        let total_active = active_projects.len();
        let mut lines = Vec::new();
        for project in active_projects.into_iter().take(8) {
            let goal: String = project.goal.trim().chars().take(80).collect();
            let summary: String = project.last_summary.trim().chars().take(120).collect();
            let mut parts = vec![format!(
                "- {} ({}) [{}]",
                project.name, project.project_id, project.status
            )];
            if !goal.is_empty() {
                parts.push(format!("目标：{goal}"));
            }
            if !summary.is_empty() {
                parts.push(format!("最近：{summary}"));
            }
            if !project.root.trim().is_empty() {
                parts.push(format!("路径：{}", project.root));
            }
            lines.push(parts.join("；"));
        }
        if total_active > 8 {
            lines.push(format!(
                "- …另有 {} 个活跃项目，可用 project_status 查看",
                total_active - 8
            ));
        }
        if !lines.is_empty() {
            sections.insert("copie_projects".into(), json!(lines.join("\n")));
        }
    }
    Ok(json!({"sections": Value::Object(sections)}))
}

/// Record one assistant message's full usage sample (input/output/cache split)
/// in the durable daily meter.
pub(super) fn record_message_usage(
    ctx: &BridgeContext,
    session_id: &str,
    sample: usage::UsageSample,
) {
    if sample.raw_tokens() == 0 && sample.reasoning == 0 && sample.cost_micros() == 0 {
        return;
    }
    let caller = resolve_caller(ctx, session_id);
    usage::record_sample_at(
        &ctx.personal_dir,
        now_ms(),
        caller.project_id.as_deref(),
        caller.task_id.as_deref(),
        session_id,
        &caller.role,
        sample,
    );
}

/// Record only a raw token count (kept for legacy callers and tests).
pub(super) fn record_token_usage(ctx: &BridgeContext, session_id: &str, tokens: u64) {
    record_message_usage(
        ctx,
        session_id,
        usage::UsageSample {
            input: tokens,
            ..Default::default()
        },
    );
}

fn project_budget_status(ctx: &BridgeContext, project_id: &str) -> usage::BudgetState {
    let budget = config().project_daily_budget;
    let used =
        usage::load_day_at(&ctx.personal_dir, now_ms()).billable_project_tokens(project_id);
    usage::budget_state(used, budget)
}

fn budget_block_reason(project_id: &str, state: &usage::BudgetState) -> Option<String> {
    (state.level == usage::BudgetLevel::Hard).then(|| {
        format!(
            "E_BUDGET: project {project_id} reached its daily token budget ({} / {}); stop automatic dispatch and new workers, then ask the user",
            state.used, state.hard
        )
    })
}

fn task_budget_block_reason(ctx: &BridgeContext, caller: &Caller) -> Option<String> {
    task_budget_block_reason_with(ctx, caller, config().task_token_budget)
}

fn task_budget_block_reason_with(
    ctx: &BridgeContext,
    caller: &Caller,
    budget: u64,
) -> Option<String> {
    if budget == 0 {
        return None;
    }
    let task_id = caller.task_id.as_deref()?;
    let used =
        usage::load_day_at(&ctx.personal_dir, now_ms()).billable_task_tokens(task_id);
    let state = usage::budget_state(used, budget);
    (state.level == usage::BudgetLevel::Hard).then(|| {
        format!(
            "E_BUDGET: task {task_id} reached its token budget ({} / {}); stop spawning workers, wrap up with a concise result, and ask the user before continuing",
            state.used, state.hard
        )
    })
}

fn caller_root(caller: &Caller) -> Option<String> {
    caller.root.clone().or_else(|| {
        caller
            .cwd
            .as_deref()
            .map(|cwd| projects::canonical_root(Path::new(cwd)))
    })
}

fn caller_label(ctx: &BridgeContext, caller: &Caller) -> String {
    if caller.role == "personal" {
        return personal_display_name().to_string();
    }
    ctx.subagents
        .get(&caller.session_id)
        .map(|record| record.label)
        .filter(|label| !label.trim().is_empty())
        .unwrap_or_else(|| caller.role.clone())
}

fn deliver_file_notice(ctx: &BridgeContext, peer_session_id: &str, content: String) {
    let running = ctx
        .subagents
        .get(peer_session_id)
        .map(|record| matches!(record.status.as_str(), "running" | "starting"))
        .unwrap_or(false);
    if running {
        let command = PiSessionCommand::Inject {
            content: content.clone(),
            mode: InjectMode::Steer,
            display: true,
            reply: None,
            trigger: RunTrigger::ParentMessage,
        };
        if route(&ctx.workers, peer_session_id, command) {
            return;
        }
    }
    ctx.subagents.push_pending(peer_session_id, content);
}

fn file_check_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    if !config().coordination {
        return Ok(json!({"notice": null}));
    }
    let caller = resolve_caller(ctx, caller_session_id);
    let Some(root) = caller_root(&caller) else {
        return Ok(json!({"notice": null}));
    };
    let Some(raw_path) = param_string(params, "path") else {
        return Ok(json!({"notice": null}));
    };
    let op = param_string(params, "op")
        .and_then(|raw| coordination::TouchOp::parse(&raw))
        .unwrap_or(coordination::TouchOp::Edit);
    let Some((path_key, display_path)) = coordination::normalize_touch_path(&root, &raw_path) else {
        return Ok(json!({"notice": null}));
    };
    let now = now_ms();
    let peers = ctx
        .coordination
        .peer_touches(caller_session_id, &root, &path_key, now);
    let notice = coordination::format_precheck_notice(&peers, now);
    Ok(json!({
        "notice": notice,
        "path": display_path,
        "op": op.verb(),
        "peers": peers.iter().map(|peer| json!({
            "session_id": peer.session_id,
            "label": peer.label,
            "op": peer.op.verb(),
            "path": peer.display_path,
        })).collect::<Vec<_>>(),
    }))
}

fn file_touch_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    if !config().coordination {
        return Ok(json!({"ok": true, "notified": 0, "notice": null}));
    }
    let caller = resolve_caller(ctx, caller_session_id);
    let Some(root) = caller_root(&caller) else {
        return Ok(json!({"ok": true, "notified": 0, "notice": null}));
    };
    let Some(raw_path) = param_string(params, "path") else {
        return Ok(json!({"ok": true, "notified": 0, "notice": null}));
    };
    let op = match param_string(params, "op") {
        Some(raw) => match coordination::TouchOp::parse(&raw) {
            Some(op) => op,
            None => return Ok(json!({"ok": true, "notified": 0, "notice": null})),
        },
        None => coordination::TouchOp::Edit,
    };
    let now = now_ms();
    let label = caller_label(ctx, &caller);
    let Some(touch) = coordination::FileTouch::new(
        caller_session_id,
        &label,
        &root,
        &raw_path,
        op,
        now,
    ) else {
        return Ok(json!({"ok": true, "notified": 0, "notice": null}));
    };
    let peers = ctx
        .coordination
        .peer_touches(caller_session_id, &root, &touch.path_key, now);
    let notice = coordination::format_precheck_notice(&peers, now);
    ctx.coordination.record(touch.clone(), now);
    let mut notified = 0;
    for peer in &peers {
        let content = coordination::format_peer_notice(&label, &touch);
        deliver_file_notice(ctx, &peer.session_id, content);
        notified += 1;
    }
    Ok(json!({
        "ok": true,
        "notified": notified,
        "notice": notice,
        "path": touch.display_path,
    }))
}

/// Record that a session read a file, so a later write can tell whether a peer
/// changed it in between. Only a successful `read` tool reports this.
fn file_seen_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    if !config().coordination {
        return Ok(json!({"ok": true}));
    }
    let caller = resolve_caller(ctx, caller_session_id);
    let Some(root) = caller_root(&caller) else {
        return Ok(json!({"ok": true}));
    };
    let Some(raw_path) = param_string(params, "path") else {
        return Ok(json!({"ok": true}));
    };
    let Some((path_key, _)) = coordination::normalize_touch_path(&root, &raw_path) else {
        return Ok(json!({"ok": true}));
    };
    ctx.coordination.mark_seen(caller_session_id, &path_key, now_ms());
    Ok(json!({"ok": true}))
}

/// Take the short exclusive write lease for one file. The call blocks until an
/// earlier session releases it, the wait window runs out, or the session ends.
/// The caller identity always comes from the token, never from `params`.
fn file_lease_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let noop = || {
        json!({
            "granted": true,
            "lease_id": null,
            "stale": false,
            "waited_ms": 0,
        })
    };
    if !config().coordination {
        return Ok(noop());
    }
    let caller = resolve_caller(ctx, caller_session_id);
    let Some(root) = caller_root(&caller) else {
        return Ok(noop());
    };
    let Some(raw_path) = param_string(params, "path") else {
        return Ok(noop());
    };
    let Some((path_key, display_path)) = coordination::normalize_touch_path(&root, &raw_path)
    else {
        return Ok(noop());
    };
    let wait_ms = params
        .get("wait_ms")
        .and_then(Value::as_u64)
        .unwrap_or(coordination::DEFAULT_LEASE_WAIT_MS);
    let now = now_ms();
    match ctx
        .leases
        .acquire(caller_session_id, &path_key, wait_ms, now)
    {
        coordination::LeaseOutcome::Granted {
            lease_id,
            waited_ms,
        } => {
            let peer = ctx
                .coordination
                .stale_peer(caller_session_id, &root, &path_key, now);
            let reason = peer
                .as_ref()
                .map(|peer| coordination::format_stale_notice(peer, now));
            let mut value = json!({
                "granted": true,
                "lease_id": lease_id,
                "waited_ms": waited_ms,
                "stale": reason.is_some(),
                "path": display_path,
            });
            if let Some(reason) = reason {
                value["reason"] = json!(reason);
            }
            Ok(value)
        }
        coordination::LeaseOutcome::TimedOut {
            holder,
            waiters_ahead,
        } => {
            let holder_label = holder
                .as_deref()
                .map(|session_id| session_label(ctx, session_id))
                .filter(|label| !label.trim().is_empty());
            let notice = coordination::format_lease_timeout_notice(
                holder_label.as_deref(),
                &display_path,
            );
            Ok(json!({
                "granted": false,
                "timeout": true,
                "holder": holder_label,
                "waiters_ahead": waiters_ahead,
                "path": display_path,
                "notice": notice,
            }))
        }
    }
}

/// Release a lease by id. A repeated or foreign release is ignored.
fn file_release_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let lease_id = param_string(params, "lease_id").unwrap_or_default();
    let released = ctx.leases.release(caller_session_id, &lease_id);
    Ok(json!({"ok": true, "released": released}))
}

fn session_label(ctx: &BridgeContext, session_id: &str) -> String {
    let caller = resolve_caller(ctx, session_id);
    caller_label(ctx, &caller)
}

/// Tell each session which peers share its working tree and what they last
/// edited. Omitted when alone so the prompt prefix stays stable.
fn parallel_section(ctx: &BridgeContext, caller: &Caller) -> Option<String> {
    if !config().coordination {
        return None;
    }
    let root = caller_root(caller)?;
    let now = now_ms();
    let mut seen = HashSet::new();
    seen.insert(caller.session_id.clone());
    let mut candidates: Vec<(String, String, String)> = Vec::new();
    if let Some(personal) = projects::load_personal_at(&ctx.personal_dir) {
        if seen.insert(personal.session_id.clone()) && !personal.cwd.trim().is_empty() {
            let personal_root = projects::canonical_root(Path::new(&personal.cwd));
            if coordination::roots_equal(&root, &personal_root) {
                candidates.push((
                    personal.session_id.clone(),
                    personal_display_name().to_string(),
                    "active".to_string(),
                ));
            }
        }
    }
    for record in ctx.subagents.all_records_merged() {
        if !seen.insert(record.session_id.clone()) {
            continue;
        }
        if !matches!(
            record.status.as_str(),
            "running" | "starting" | "idle" | "blocked" | "waiting_agent" | "waiting_user"
        ) {
            continue;
        }
        let record_root = record
            .project_id
            .as_deref()
            .and_then(|project_id| ctx.projects.get(project_id))
            .map(|project| project.root)
            .or_else(|| {
                record
                    .cwd
                    .as_deref()
                    .map(|cwd| projects::canonical_root(Path::new(cwd)))
            });
        let Some(record_root) = record_root else {
            continue;
        };
        if !coordination::roots_equal(&root, &record_root) {
            continue;
        }
        candidates.push((record.session_id, record.label, record.status));
    }
    if candidates.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    for (session_id, label, status) in candidates.into_iter().take(8) {
        let last = ctx
            .coordination
            .latest_display_path(&session_id, now)
            .map(|path| format!(" — last edit: {path}"))
            .unwrap_or_default();
        lines.push(format!("- {label} ({status}){last}"));
    }
    Some(format!(
        "# Parallel sessions in this project\nOther sessions share this working tree:\n{}\nBefore editing a shared file, read the latest content and coordinate. Writes to one file are serialized by a short lease (first come, first served); a write after a peer changed the file is refused until you re-read it.",
        lines.join("\n")
    ))
}

/// Short L3 section telling each role what today cost and whether the
/// configured project daily / per-task budget is near or over its limit.
fn budget_section(ctx: &BridgeContext, caller: &Caller) -> Option<String> {
    budget_section_with(ctx, caller, &config())
}

fn budget_section_with(
    ctx: &BridgeContext,
    caller: &Caller,
    cfg: &AgentsConfig,
) -> Option<String> {
    let day = usage::load_day_at(&ctx.personal_dir, now_ms());
    let project_id = caller.project_id.as_deref();
    let project_used = project_id
        .map(|id| day.billable_project_tokens(id))
        .unwrap_or(0);
    let project_raw = project_id.map(|id| day.project_tokens(id)).unwrap_or(0);
    let project_state = usage::budget_state(project_used, cfg.project_daily_budget);
    let task_used = caller
        .task_id
        .as_deref()
        .map(|id| day.billable_task_tokens(id))
        .unwrap_or(0);
    let task_raw = caller
        .task_id
        .as_deref()
        .map(|id| day.task_tokens(id))
        .unwrap_or(0);
    let task_state = usage::budget_state(task_used, cfg.task_token_budget);
    let relevant = match caller.role.as_str() {
        "personal" => {
            day.total_tokens > 0
                || day.billable_tokens > 0
                || project_state.enabled
                || task_state.enabled
        }
        "project" | "worker" => {
            project_used > 0
                || task_used > 0
                || project_state.enabled
                || task_state.enabled
        }
        _ => false,
    };
    if !relevant {
        return None;
    }
    let mut line = match caller.role.as_str() {
        "personal" => format!(
            "今日 token：总计 {}（计费当量 {}，缓存命中 {}%；Personal {} / 任务负责人 {} / Worker {}）",
            day.total_tokens,
            day.billable_tokens,
            day.cache_hit_percent(),
            day.role_tokens("personal"),
            day.role_tokens("project"),
            day.role_tokens("worker"),
        ),
        "project" => format!("今日 token：{project_used}（计费当量，原始 {project_raw}）"),
        "worker" => format!("今日任务 token：{task_used}（计费当量，原始 {task_raw}）"),
        _ => return None,
    };
    if project_state.enabled {
        let level = match project_state.level {
            usage::BudgetLevel::Ok => "正常",
            usage::BudgetLevel::Soft => "soft 80%：减少非必要派发/唤醒",
            usage::BudgetLevel::Hard => "hard 100%：停止自动派发/新 worker，等待用户",
        };
        if caller.role == "personal" {
            line.push_str(&format!(
                "；每项目日预算 {}（soft {} / hard {}）",
                project_state.budget, project_state.soft, project_state.hard
            ));
        } else {
            line.push_str(&format!(
                "；项目日预算 {}/{}（剩余 {}，{}）",
                project_state.used, project_state.hard, project_state.remaining, level
            ));
        }
    }
    if task_state.enabled {
        if caller.role == "personal" {
            line.push_str(&format!(
                "；每任务预算 {}（soft {} / hard {}）",
                task_state.budget, task_state.soft, task_state.hard
            ));
        } else {
            let level = match task_state.level {
                usage::BudgetLevel::Ok => "正常",
                usage::BudgetLevel::Soft => "soft 80%：收敛范围，少开 worker/少重试",
                usage::BudgetLevel::Hard => "hard 100%：停止新 worker，尽快汇总结果并询问用户",
            };
            line.push_str(&format!(
                "；当前任务 {}/{}（剩余 {}，{}）",
                task_state.used, task_state.hard, task_state.remaining, level
            ));
        }
    } else if matches!(caller.role.as_str(), "project" | "worker") && task_used > 0 {
        line.push_str(&format!("；当前任务 {task_used}"));
    }
    Some(line)
}

fn memory_promotion_rpc(
    ctx: &BridgeContext,
    caller_session_id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = memory_caller(ctx, caller_session_id)?;
    let mut args = params.clone();
    if let Some(object) = args.as_object_mut() {
        let action = method.strip_prefix("memory_").unwrap_or(method);
        object.insert("action".into(), json!(action));
    }
    memory::promote_candidates_at(&ctx.memory_store, &caller, &args)
}

/// Where new projects are created: the Personal Agent's current directory.
fn personal_cwd(ctx: &BridgeContext) -> PathBuf {
    projects::load_personal_at(&ctx.personal_dir)
        .map(|record| PathBuf::from(record.cwd))
        .filter(|path| path.is_dir())
        .unwrap_or_else(sessions::home_dir)
}

fn string_list(params: &Value, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn project_list(
    ctx: &BridgeContext,
    caller_session_id: &str,
    _params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "project_list")?;
    let projects: Vec<Value> = ctx
        .projects
        .list()
        .iter()
        .filter(|project| !project.archived)
        .map(|project| project.summary())
        .collect();
    Ok(json!({"projects": projects}))
}

fn project_create(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    if !matches!(caller.role.as_str(), "personal" | "project") {
        return Err(
            "E_ROLE_TOOL_DENIED: only the Personal Assistant or a project lead can create projects"
                .into(),
        );
    }
    let name = param_string(params, "name").ok_or_else(|| "E_LIMIT: name is required".to_string())?;
    let goal = param_string(params, "goal").unwrap_or_default();
    let (root_path, created_dir) = projects::resolve_project_root(
        &personal_cwd(ctx),
        &name,
        param_string(params, "root").as_deref(),
    )?;
    let root = projects::canonical_root(&root_path);
    if let Some(existing) = ctx.projects.find_by_root(&root) {
        return Ok(json!({
            "project_id": existing.project_id,
            "agent_session_id": existing.agent_session_id,
            "status": existing.status,
            "created_dir": existing.created_dir,
            "existing": true,
        }));
    }
    let project_id = projects::new_id("proj");
    let now = now_ms();
    let record = projects::ProjectRecord {
        project_id: project_id.clone(),
        name: name.clone(),
        goal: goal.clone(),
        root: root.clone(),
        // A project registered by Personal (or a project lead) is agent-created;
        // user projects are registered elsewhere.
        origin: projects::ORIGIN_AGENT.into(),
        created_dir,
        created_by_session_id: Some(caller.session_id.clone()),
        status: projects::STATUS_STARTING.into(),
        created_at_ms: now,
        updated_at_ms: now,
        ..Default::default()
    };
    ctx.projects.put(record)?;
    let mut spawn_params = json!({
        "task": if goal.trim().is_empty() { name.clone() } else { goal.clone() },
        "label": name,
        "cwd": root_path.to_string_lossy(),
    });
    if let Some(model) = param_string(params, "model") {
        spawn_params["model"] = json!(model);
    }
    let spec = SpawnSpec {
        role: "project",
        project_id: Some(&project_id),
        worker_function: None,
        task_brief: None,
    };
    match spawn_child_inner(ctx, &caller.session_id, &spawn_params, None, &spec) {
        Ok(child) => {
            ctx.projects.update(&project_id, |project| {
                project.agent_session_id = child.session_id.clone();
                project.agent_session_file = child.session_file.clone();
                project.status = projects::STATUS_IDLE.into();
            });
            Ok(json!({
                "project_id": project_id,
                "agent_session_id": child.session_id,
                "status": projects::STATUS_IDLE,
                "created_dir": created_dir,
            }))
        }
        Err(error) => {
            // A project whose lead could not start must not stay registered.
            ctx.projects.remove(&project_id);
            Err(error)
        }
    }
}

/// Deliver a task, answer or clarify to a project lead.
fn deliver_to_project(
    ctx: &BridgeContext,
    project: &projects::ProjectRecord,
    content: String,
    mode: InjectMode,
) -> Result<&'static str, String> {
    let delivery = match mode {
        InjectMode::Auto => "auto",
        InjectMode::Steer => "steer",
        InjectMode::FollowUp => "followUp",
    };
    inject_to_worker(
        ctx,
        &project.agent_session_id,
        content,
        mode,
        true,
    )?;
    Ok(delivery)
}

fn project_send(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "project_send")?;
    let project_id = param_string(params, "project_id")
        .ok_or_else(|| "E_LIMIT: project_id is required".to_string())?;
    let project = ctx
        .projects
        .get(&project_id)
        .ok_or_else(|| format!("E_LIMIT: unknown project {project_id}"))?;
    if project.agent_session_id.trim().is_empty() {
        return Err(format!("E_LIMIT: project {project_id} has no project lead"));
    }
    let mode = match param_string(params, "mode").as_deref() {
        Some("steer") => InjectMode::Steer,
        Some("followUp" | "followup" | "follow_up") => InjectMode::FollowUp,
        Some("auto") | None => InjectMode::Auto,
        Some(other) => return Err(format!("E_LIMIT: unknown delivery mode {other}")),
    };
    let kind = param_string(params, "kind").unwrap_or_else(|| "dispatch".into());
    let now = now_ms();
    match kind.as_str() {
        "dispatch" => {
            let budget = project_budget_status(ctx, &project_id);
            if let Some(reason) = budget_block_reason(&project_id, &budget) {
                return Err(reason);
            }
            let task_id = projects::new_id("task");
            let message_id = projects::new_id("msg");
            // A dispatch must carry a completed IntentBrief: the project lead
            // cannot see the Personal conversation, so a raw one-line user
            // message is not a usable requirement. The Bridge renders the
            // structured intent into the task segment and reports every
            // missing required field at once.
            let intent = params
                .get("intent")
                .or_else(|| params.get("intent_brief"))
                .filter(|value| value.is_object());
            let Some(intent) = intent else {
                return Err(
                    "E_INVALID: project_dispatch requires a structured intent (IntentBrief) with goal, scope_in, scope_out, acceptance_criteria and refs; fill missing user/project context before dispatching".into(),
                );
            };
            let mut fields = intent.clone();
            if fields
                .get("task_id")
                .and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty())
            {
                if let Some(object) = fields.as_object_mut() {
                    object.insert("task_id".into(), json!(task_id));
                }
            }
            let segment = prompts::render_task(prompts::TaskTemplate::ProjectDispatch, &fields)
                .map_err(|error| error.to_string())?;
            // Cross-project declaration: Personal's dispatch authorizes the
            // target projects/directories for this task only.
            let ops = grants::parse_ops(params)?;
            let memory_topics = string_list(params, "memory_topics");
            let expiry_mode = param_string(params, "expiry_mode");
            let stale_ttl_ms = params.get("stale_ttl").and_then(Value::as_i64);
            let max_lifetime_ms = params.get("max_lifetime").and_then(Value::as_i64);
            let mut targets: Vec<(Option<String>, String)> = Vec::new();
            for involved in string_list(params, "involved_projects") {
                let target = ctx
                    .projects
                    .get(&involved)
                    .ok_or_else(|| format!("E_LIMIT: unknown involved project {involved}"))?;
                targets.push((Some(target.project_id.clone()), target.root.clone()));
            }
            for root in string_list(params, "allowed_roots") {
                let normalized = projects::canonical_root(Path::new(&root));
                if !targets.iter().any(|(_, existing)| existing == &normalized) {
                    targets.push((None, normalized));
                }
            }
            let mut grant_ids = Vec::new();
            for (target_project_id, target_root) in targets {
                let grant = grants::dispatch_grant(
                    &project_id,
                    target_project_id.clone(),
                    target_root,
                    // MVP: a dispatch grant covers the whole target root; finer
                    // paths come from request_cross_project_access(paths).
                    Vec::new(),
                    ops.clone(),
                    memory_topics.clone(),
                    Some(task_id.clone()),
                    Some(project.agent_session_id.clone()),
                    Some(message_id.clone()),
                    expiry_mode.clone(),
                    stale_ttl_ms,
                    max_lifetime_ms,
                );
                let created = ctx.grants.create(grant, now)?;
                grant_ids.push(created.grant_id);
            }
            let content = format!("[Message from {}]\n{segment}", personal_display_name());
            let delivery = deliver_to_project(ctx, &project, content, mode)?;
            ctx.projects.update(&project_id, |project| {
                project.status = projects::STATUS_WORKING.into();
                project.active_task_id = Some(task_id.clone());
            });
            let mut result = json!({"accepted": true, "delivery": delivery});
            if !grant_ids.is_empty() {
                result["grant_ids"] = json!(grant_ids);
            }
            Ok(result)
        }
        "answer" => {
            let answer = param_string(params, "answer")
                .ok_or_else(|| "E_LIMIT: answer is required".to_string())?;
            let basis = param_string(params, "basis");
            let question_id = param_string(params, "question_id");
            let source = param_string(params, "source").unwrap_or_else(|| "personal".into());
            if let Some(question_id) = &question_id {
                ctx.questions
                    .answer(question_id, &answer, &source, basis.as_deref(), now)?;
                ctx.questions.close(question_id, now);
            }
            let header = match &question_id {
                Some(question_id) => format!(
                    "[Message from {}] (answer to {question_id})",
                    personal_display_name()
                ),
                None => format!("[Message from {}]", personal_display_name()),
            };
            let content = format!("{header}\n{answer}");
            let delivery = deliver_to_project(ctx, &project, content, mode)?;
            ctx.projects.update(&project_id, |project| {
                project.status = projects::STATUS_WORKING.into();
            });
            Ok(json!({
                "accepted": true,
                "delivery": delivery,
                "question_id": question_id,
            }))
        }
        other => Err(format!("E_LIMIT: unknown project_send kind {other}")),
    }
}

/// Mark questions past their configured deadline as timed out and release a
/// project that was waiting on them. Called at every control RPC boundary.
fn expire_questions(ctx: &BridgeContext) {
    let expired = ctx.questions.expire_stale(now_ms());
    for record in expired {
        if record.project_id.is_empty() {
            continue;
        }
        ctx.projects.update(&record.project_id, |project| {
            if matches!(
                project.status.as_str(),
                projects::STATUS_WAITING_AGENT | projects::STATUS_WAITING_USER
            ) {
                project.status = projects::STATUS_IDLE.into();
                project.last_summary = format!("question {} timed out", record.question_id);
            }
        });
    }
}

fn project_clarify(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "project_clarify")?;
    let project_id = param_string(params, "project_id")
        .ok_or_else(|| "E_LIMIT: project_id is required".to_string())?;
    let question_id = param_string(params, "question_id")
        .ok_or_else(|| "E_LIMIT: question_id is required".to_string())?;
    let project = ctx
        .projects
        .get(&project_id)
        .ok_or_else(|| format!("E_LIMIT: unknown project {project_id}"))?;
    let asked = questions::parse_clarify_questions(params)?;
    let record = ctx
        .questions
        .get(&question_id)
        .ok_or_else(|| format!("E_LIMIT: unknown question {question_id}"))?;
    if record.project_id != project_id {
        return Err("E_SCOPE_DENIED: that question belongs to another project".into());
    }
    let now = now_ms();
    let (_, round) = ctx.questions.begin_clarify_with_limit(
        &question_id,
        now,
        config().clarify_rounds,
    )?;
    let mut lines = vec![format!(
        "[Message from {}] (clarify round {round})",
        personal_display_name()
    )];
    for (index, question) in asked.iter().enumerate() {
        lines.push(format!(
            "{}. {} (why: {}; impact: {})",
            index + 1,
            question.q,
            question.why,
            question.impact
        ));
    }
    let delivery = deliver_to_project(ctx, &project, lines.join("\n"), InjectMode::FollowUp)?;
    ctx.projects.update(&project_id, |project| {
        project.status = projects::STATUS_WAITING_AGENT.into();
    });
    Ok(json!({
        "accepted": true,
        "delivery": delivery,
        "clarify_round": round,
    }))
}

fn project_status(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    if !matches!(caller.role.as_str(), "personal" | "project") {
        return Err("E_ROLE_TOOL_DENIED: project_status is not available to workers".into());
    }
    let detail = param_string(params, "detail").unwrap_or_else(|| "summary".into());
    let filter = param_string(params, "project_id");
    let mut projects: Vec<projects::ProjectRecord> = ctx
        .projects
        .list()
        .into_iter()
        .filter(|project| !project.archived)
        .filter(|project| filter.as_deref().is_none_or(|id| project.project_id == id))
        .filter(|project| {
            caller.role == "personal"
                || caller.project_id.as_deref() == Some(project.project_id.as_str())
        })
        .collect();
    if let Some(project_id) = &filter
        && projects.is_empty()
    {
        return Err(format!("E_LIMIT: unknown project {project_id}"));
    }
    match detail.as_str() {
        "summary" => Ok(json!({
            "projects": projects.iter().map(|project| project.summary()).collect::<Vec<_>>()
        })),
        "full" => {
            let items: Vec<Value> = projects
                .iter_mut()
                .map(|project| {
                    let lead = ctx.subagents.get(&project.agent_session_id);
                    let workers: Vec<Value> = ctx
                        .subagents
                        .children_of(&project.agent_session_id)
                        .into_iter()
                        .map(|worker| {
                            json!({
                                "session_id": worker.session_id,
                                "label": worker.label,
                                "status": worker.status,
                                "worker_function": worker.worker_function,
                                "last_output": truncate_output(&worker.last_output),
                            })
                        })
                        .collect();
                    json!({
                        "summary": project.summary(),
                        "lead_status": lead.as_ref().map(|record| record.status.clone()),
                        "last_output": lead
                            .as_ref()
                            .map(|record| truncate_output(&record.last_output))
                            .unwrap_or_default(),
                        "workers": workers,
                    })
                })
                .collect();
            Ok(json!({"projects": items}))
        }
        "grants" => {
            let grants: Vec<grants::CrossProjectGrant> = ctx
                .grants
                .list()
                .into_iter()
                .filter(|grant| {
                    projects.iter().any(|project| {
                        grant.from_project_id == project.project_id
                            || grant.target_project_id.as_deref()
                                == Some(project.project_id.as_str())
                    })
                })
                .collect();
            Ok(json!({"grants": grants}))
        }
        other => Err(format!("E_LIMIT: unknown project_status detail {other}")),
    }
}

fn ask_user(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "ask_user")?;
    let background = param_string(params, "background").unwrap_or_default();
    let question = param_string(params, "question")
        .ok_or_else(|| "E_LIMIT: question is required".to_string())?;
    let recommendation = param_string(params, "recommendation").unwrap_or_default();
    let options = questions::parse_options(params)?;
    questions::validate_card(&background, &question, &recommendation, &options)?;
    let now = now_ms();
    let project_id = param_string(params, "project_id");
    let mut record = match param_string(params, "question_id") {
        Some(question_id) => ctx
            .questions
            .get(&question_id)
            .ok_or_else(|| format!("E_LIMIT: unknown question {question_id}"))?,
        None => {
            let existing = project_id.as_deref().and_then(|project_id| {
                ctx.questions
                    .find_mergeable(project_id, &question, now)
                    .or_else(|| {
                        ctx.questions
                            .list()
                            .into_iter()
                            .find(|record| {
                                record.project_id == project_id && record.needs_personal()
                            })
                    })
            });
            match existing {
                Some(record) => record,
                None => ctx.questions.record_question(
                    project_id.as_deref().unwrap_or_default(),
                    "ask_user",
                    &question,
                    &background,
                    options.clone(),
                    &recommendation,
                    true,
                    now,
                ),
            }
        }
    };
    record = ctx.questions.mark_awaiting_user(
        &record.question_id,
        &background,
        &question,
        options,
        &recommendation,
        now,
    )?;
    if let Some(refreshed) = ctx.questions.set_timeout(
        &record.question_id,
        config().clarify_timeout_min,
        now,
    ) {
        record = refreshed;
    }
    if let Some(project_id) = &project_id {
        ctx.projects.update(project_id, |project| {
            project.status = projects::STATUS_WAITING_USER.into();
            project.last_summary = messages::bound_summary(messages::KIND_QUESTION, &question);
        });
    }
    Ok(json!({
        "question_id": record.question_id,
        "state": record.state,
        "project_id": project_id,
    }))
}

fn question_answer(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "question_answer")?;
    let question_id = param_string(params, "question_id")
        .ok_or_else(|| "E_LIMIT: question_id is required".to_string())?;
    let answer = param_string(params, "answer")
        .ok_or_else(|| "E_LIMIT: answer is required".to_string())?;
    let source = param_string(params, "source").unwrap_or_else(|| "user".into());
    let now = now_ms();
    let record = ctx
        .questions
        .get(&question_id)
        .ok_or_else(|| format!("E_LIMIT: unknown question {question_id}"))?;
    ctx.questions
        .answer(&question_id, &answer, &source, None, now)?;
    ctx.questions.close(&question_id, now);
    let mut delivery = "none";
    if !record.project_id.is_empty()
        && let Some(project) = ctx.projects.get(&record.project_id)
        && !project.agent_session_id.trim().is_empty()
    {
        let content = format!(
            "[Message from {}] (answer to {question_id})\n{answer}",
            personal_display_name()
        );
        delivery = deliver_to_project(ctx, &project, content, InjectMode::FollowUp)?;
        ctx.projects.update(&record.project_id, |project| {
            project.status = projects::STATUS_WORKING.into();
        });
    }
    Ok(json!({
        "ok": true,
        "project_id": record.project_id,
        "question_id": question_id,
        "delivery": delivery,
    }))
}

fn request_cross_project_access(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    if caller.role != "project" {
        return Err(
            "E_ROLE_TOOL_DENIED: only a project lead can request cross-project access".into(),
        );
    }
    let from_project_id = caller
        .project_id
        .clone()
        .ok_or_else(|| "E_LIMIT: this session has no project".to_string())?;
    let reason = param_string(params, "reason")
        .ok_or_else(|| "E_LIMIT: reason is required".to_string())?;
    let ops = grants::parse_ops(params)?;
    let paths = string_list(params, "paths");
    for path in &paths {
        grants::normalize_relative_path(path)?;
    }
    let topics = string_list(params, "topics");
    let target_project_id = param_string(params, "target_project_id");
    let target_root = match (&target_project_id, param_string(params, "target_root")) {
        (Some(id), _) => ctx
            .projects
            .get(id)
            .ok_or_else(|| format!("E_LIMIT: unknown project {id}"))?
            .root,
        (None, Some(root)) => projects::canonical_root(Path::new(&root)),
        (None, None) => {
            return Err("E_LIMIT: target_project_id or target_root is required".into());
        }
    };
    let now = now_ms();
    // Already covered by an active grant? Approve without bothering anyone.
    let covered = ops.iter().all(|op| {
        let probe = paths.first().map(String::as_str).unwrap_or("");
        ctx.grants
            .authorize(
                &from_project_id,
                target_project_id.as_deref(),
                &target_root,
                op,
                probe,
                now,
            )
            .is_some()
    });
    if covered {
        let existing = ctx
            .grants
            .authorize(
                &from_project_id,
                target_project_id.as_deref(),
                &target_root,
                ops.first().map(String::as_str).unwrap_or("read"),
                paths.first().map(String::as_str).unwrap_or(""),
                now,
            )
            .map(|grant| grant.grant_id);
        return Ok(json!({"grant_id": existing, "status": grants::STATUS_ACTIVE}));
    }
    let expiry_mode = param_string(params, "expiry_mode").unwrap_or_else(|| grants::EXPIRY_TASK.into());
    let request = ctx.grants.request_access(
        grants::PendingAccessRequest {
            from_project_id: from_project_id.clone(),
            target_project_id: target_project_id.clone(),
            target_root: target_root.clone(),
            ops: ops.clone(),
            paths,
            topics,
            reason: reason.clone(),
            expiry_mode,
            session_id: Some(caller.session_id.clone()),
            ..Default::default()
        },
        now,
    );
    // Tell the Personal Agent a request is waiting.
    if let Some(parent) = ctx
        .subagents
        .get(&caller.session_id)
        .map(|record| record.parent_session_id)
        .filter(|parent| !parent.trim().is_empty())
    {
        deliver_to_parent(
            ctx,
            &parent,
            messages::KIND_NOTICE,
            format!(
                "[cross-project request {}] {from_project_id} asks for {} on {target_root}: {reason}",
                request.pending_id,
                ops.join(",")
            ),
        );
    }
    Ok(json!({"pending_id": request.pending_id, "status": "pending"}))
}

fn cross_project_grants(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    if !matches!(caller.role.as_str(), "personal" | "project") {
        return Err("E_ROLE_TOOL_DENIED: grants are not visible to workers".into());
    }
    let filter_project = param_string(params, "project_id");
    let filter_grant = param_string(params, "grant_id");
    let grants: Vec<grants::CrossProjectGrant> = ctx
        .grants
        .list()
        .into_iter()
        .filter(|grant| {
            caller.role == "personal"
                || caller.project_id.as_deref().is_some_and(|own| {
                    grant.from_project_id == own
                        || grant.target_project_id.as_deref() == Some(own)
                })
        })
        .filter(|grant| {
            filter_project.as_deref().is_none_or(|project_id| {
                grant.from_project_id == project_id
                    || grant.target_project_id.as_deref() == Some(project_id)
            })
        })
        .filter(|grant| {
            filter_grant
                .as_deref()
                .is_none_or(|grant_id| grant.grant_id == grant_id)
        })
        .collect();
    Ok(json!({"grants": grants}))
}

fn cross_project_revoke(
    ctx: &BridgeContext,
    caller_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let caller = resolve_caller(ctx, caller_session_id);
    require_personal(&caller, "cross_project_revoke")?;
    let grant_id = param_string(params, "grant_id")
        .ok_or_else(|| "E_LIMIT: grant_id is required".to_string())?;
    let revoked = ctx.grants.revoke(&grant_id, &caller.session_id, now_ms());
    if revoked.is_empty() {
        return Err(format!("E_LIMIT: no active grant {grant_id}"));
    }
    Ok(json!({"revoked": revoked}))
}

#[derive(Debug)]
struct SwarmTaskInput {
    task: String,
    label: String,
    dependencies: Vec<String>,
    task_brief: Option<Value>,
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
        let (task, label, dependencies, task_brief) = if let Some(task) = item.as_str() {
            (task.to_string(), None, Vec::new(), None)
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
            let task_brief = match item.get("task_brief") {
                Some(value) if value.is_object() => Some(value.clone()),
                Some(_) => {
                    return Err(format!(
                        "swarm task {} task_brief must be an object",
                        index + 1
                    ));
                }
                None => None,
            };
            (task, label, dependencies, task_brief)
        };
        let label = label.unwrap_or_else(|| default_label(&task));
        tasks.push(SwarmTaskInput {
            task,
            label,
            dependencies,
            task_brief,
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
    let caller = resolve_caller(ctx, parent_id);
    if caller.role == "personal" {
        return Err(
            "E_ROLE_TOOL_DENIED: the Personal Assistant dispatches to project leads, not workers"
                .into(),
        );
    }
    if let Some(project_id) = caller.project_id.as_deref() {
        let budget = project_budget_status(ctx, project_id);
        if let Some(reason) = budget_block_reason(project_id, &budget) {
            return Err(reason);
        }
    }
    if let Some(reason) = task_budget_block_reason(ctx, &caller) {
        return Err(reason);
    }
    let worker_function = param_string(params, "worker_function")
        .unwrap_or_else(|| "general".to_string());
    if prompts::WorkerFunction::parse(&worker_function).is_none() {
        return Err(format!(
            "E_LIMIT: unknown worker_function {worker_function}"
        ));
    }
    let default_task_brief = params.get("task_brief").filter(|value| value.is_object());
    let inputs = parse_swarm_tasks(params)?;
    // Render every structured brief before starting any process, so one bad
    // task_brief fails the call without leaving a partially spawned swarm.
    let task_briefs = inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            match input.task_brief.as_ref().or(default_task_brief) {
                Some(brief) => Some(render_worker_brief_with_defaults(
                    &worker_function,
                    brief,
                    &format!("task-{}", index + 1),
                )),
                None => None,
            }
            .transpose()
        })
        .collect::<Result<Vec<_>, _>>()?;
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
        let spec = SpawnSpec {
            role: "worker",
            project_id: caller.project_id.as_deref(),
            worker_function: Some(&worker_function),
            task_brief: task_briefs[index].clone(),
        };
        match spawn_child_inner(ctx, parent_id, &task_params, Some((&swarm_id, &task_id)), &spec) {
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

/// A Project Lead's turn ended without an explicit report: keep the registry's
/// status/summary current and end the task's grants.
pub(super) fn on_project_settled(
    ctx: &BridgeContext,
    session_id: &str,
    status: &str,
    detail: &str,
) {
    let caller = resolve_caller(ctx, session_id);
    if caller.role != "project" {
        return;
    }
    let Some(project_id) = caller.project_id else {
        return;
    };
    let project_status = match status {
        "done" => projects::STATUS_DONE,
        "error" | "failed" | "crashed" => projects::STATUS_FAILED,
        "aborted" => projects::STATUS_BLOCKED,
        _ => projects::STATUS_IDLE,
    };
    let summary = messages::bound_summary(messages::KIND_RESULT, detail);
    ctx.projects.update(&project_id, |project| {
        project.status = project_status.to_string();
        project.last_summary = summary;
    });
    ctx.grants
        .invalidate_session(session_id, grants::REASON_TASK_END, now_ms());
}

/// A Personal turn ended: remind once about questions still waiting on
/// Personal. Never loops: each question is reminded only once.
pub(super) fn remind_personal_questions(ctx: &BridgeContext, session_id: &str) {
    let caller = resolve_caller(ctx, session_id);
    if caller.role != "personal" {
        return;
    }
    let waiting = ctx.questions.take_unreminded();
    if waiting.is_empty() {
        return;
    }
    let lines: Vec<String> = waiting
        .iter()
        .map(|record| {
            format!(
                "[question {} waiting] {}",
                record.question_id, record.question
            )
        })
        .collect();
    deliver_to_parent(
        ctx,
        session_id,
        messages::KIND_NOTICE,
        lines.join("\n"),
    );
}

/// Queue a report for a parent session, or wake it when the delivery policy
/// allows. A live worker takes the message directly; an idle parent is woken
/// for terminal/question kinds (self-wake) or queued in pending.
pub(super) fn deliver_to_parent(
    ctx: &BridgeContext,
    parent_session_id: &str,
    kind: &str,
    content: String,
) {
    let now = now_ms();
    let message = messages::Message {
        kind: kind.to_string(),
        to_session_id: parent_session_id.to_string(),
        summary: content.clone(),
        body: Some(content.clone()),
        ..Default::default()
    };
    let decision = ctx
        .policy
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .accept(message, now);
    if decision.duplicate {
        return;
    }
    let content = decision
        .message
        .body
        .clone()
        .unwrap_or_else(|| decision.message.summary.clone());
    // Only a policy-approved wake may start a turn. A live but idle parent is
    // still idle: progress/notice reports wait in pending instead of waking it.
    if decision.wake {
        let command = PiSessionCommand::Inject {
            content: content.clone(),
            mode: InjectMode::FollowUp,
            display: true,
            reply: None,
            trigger: RunTrigger::ParentMessage,
        };
        if route(&ctx.workers, parent_session_id, command) {
            ctx.policy
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .note_delivered(parent_session_id, now);
            return;
        }
        if inject_to_worker(
            ctx,
            parent_session_id,
            content.clone(),
            InjectMode::FollowUp,
            true,
        )
        .is_ok()
        {
            return;
        }
    }
    if let Some(previous) = decision.replaces {
        let previous_content = previous.body.unwrap_or(previous.summary);
        ctx.subagents
            .replace_pending(parent_session_id, &previous_content, content);
    } else {
        ctx.subagents.push_pending(parent_session_id, content);
    }
}

#[cfg(test)]
/// A context wired to temporary stores so no test touches real state.
pub(super) fn test_context_with(directory: &Path) -> BridgeContext {
    let updates = crate::harness::test_update_sender();
    let mut ctx = BridgeContext::new(
        Arc::new(Mutex::new(HashMap::new())),
        Arc::new(Mutex::new(HashSet::new())),
        updates,
        Arc::new(SubagentStore::with_directory(directory.join("subagents"))),
        ControlInfo::disabled(),
        Arc::new(Mutex::new(HashSet::new())),
    );
    ctx.projects = Arc::new(projects::ProjectStore::with_directory(
        directory.join("projects"),
    ));
    ctx.questions = Arc::new(questions::QuestionStore::with_directory(
        directory.join("questions"),
    ));
    ctx.grants = Arc::new(grants::GrantStore::with_directory(directory.join("grants")));
    ctx.personal_dir = directory.to_path_buf();
    ctx.audit_dir = directory.join("audit");
    ctx.memory_store = Arc::new(memory::MemoryStore::new(directory.join("memory")));
    ctx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_context(directory: &Path) -> BridgeContext {
        test_context_with(directory)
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
            ..Default::default()
        }
    }

    /// A record for a Project Lead session inside project `project_id`.
    fn project_record(id: &str, parent: &str, project_id: &str) -> SubagentRecord {
        SubagentRecord {
            role: Some("project".into()),
            project_id: Some(project_id.into()),
            label: format!("project-{project_id}"),
            ..record(id, parent, "idle")
        }
    }

    #[test]
    fn spawn_options_pin_the_desktop_agent_and_session_dirs() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let options = base_options(&ctx, None, &AgentEnv::default(), "token");
        let value = |key: &str| {
            options
                .env
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        let agent_dir = copie_desktop_model::providers::agent_dir();
        assert_eq!(
            value("PI_CODING_AGENT_DIR"),
            Some(agent_dir.to_string_lossy().into_owned())
        );
        assert_eq!(
            value("PI_CODING_AGENT_SESSION_DIR"),
            Some(agent_dir.join("sessions").to_string_lossy().into_owned())
        );
        assert!(value("COPIE_AGENT_SHELL_KIND").is_some_and(|kind| !kind.is_empty()));
        assert!(
            value("COPIE_AGENT_SHELL_PROGRAM").is_some_and(|program| !program.is_empty()),
            "the resolved agent shell path must reach the pi extension"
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
                swarm: false,
                ..AgentsConfig::default()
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
                swarm: true,
                ..AgentsConfig::default()
            }
        );
        fs::write(&path, "not toml = [").unwrap();
        assert_eq!(config_at(&path), AgentsConfig::default());
    }

    #[test]
    fn per_tier_models_default_to_empty_and_parse_from_config() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let defaults = AgentsConfig::default();
        assert_eq!(configured_model_for_role(&defaults, "personal"), None);
        assert_eq!(configured_model_for_role(&defaults, "project"), None);
        assert_eq!(configured_model_for_role(&defaults, "worker"), None);
        assert_eq!(configured_model_for_role(&defaults, "root"), None);

        fs::write(
            &path,
            "[agents]\npersonal_model = \"  openai/gpt-5 \"\nproject_model = \"anthropic/claude-sonnet\"\nworker_model = \"deepseek/deepseek-chat\"\n",
        )
        .unwrap();
        let config = config_at(&path);
        assert_eq!(config.personal_model, "openai/gpt-5");
        assert_eq!(config.project_model, "anthropic/claude-sonnet");
        assert_eq!(config.worker_model, "deepseek/deepseek-chat");
        assert_eq!(
            configured_model_for_role(&config, "personal").as_deref(),
            Some("openai/gpt-5")
        );
        assert_eq!(
            configured_model_for_role(&config, "project").as_deref(),
            Some("anthropic/claude-sonnet")
        );
        assert_eq!(
            configured_model_for_role(&config, "worker").as_deref(),
            Some("deepseek/deepseek-chat")
        );
        assert_eq!(configured_model_for_role(&config, "root"), None);
    }

    #[test]
    fn project_daily_budget_parses_and_usage_feeds_copie_budget() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(&path, "[agents]\nproject_daily_budget = 1000\n").unwrap();
        assert_eq!(config_at(&path).project_daily_budget, 1000);

        let (ctx, _project) = personal_and_project(directory.path());
        record_token_usage(&ctx, "personal-1", 600);
        record_token_usage(&ctx, "lead-1", 450);
        let personal = handle_rpc(&ctx, "personal-1", "prompt_dynamic", &json!({})).unwrap();
        let budget = personal["sections"]["copie_budget"].as_str().unwrap();
        assert!(budget.contains("总计 1050"), "{budget}");
        assert!(budget.contains("Personal 600"), "{budget}");
        assert!(budget.contains("任务负责人 450"), "{budget}");

        // Budget state is pure: soft at 80%, hard at 100%.
        assert_eq!(usage::budget_state(799, 1000).level, usage::BudgetLevel::Ok);
        assert_eq!(usage::budget_state(800, 1000).level, usage::BudgetLevel::Soft);
        let hard = usage::budget_state(1000, 1000);
        assert_eq!(hard.level, usage::BudgetLevel::Hard);
        assert!(budget_block_reason("proj-1", &hard).unwrap().starts_with("E_BUDGET:"));
        assert!(budget_block_reason("proj-1", &usage::budget_state(999, 1000)).is_none());
    }

    #[test]
    fn config_without_agents_section_keeps_the_personal_agent_on() {
        // Existing users have a config with only [workspace]/[appearance].
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(
            &path,
            "[workspace]\npinned_working_dir = 'C:\\\\Users\\\\Administrator'\n[appearance]\ntheme = \"paper\"\n",
        )
        .unwrap();
        let config = config_at(&path);
        assert!(config.personal, "the Personal Assistant is on by default");
        assert!(config.background_wake);
        assert_eq!(config.project_workers, 3);
        assert_eq!(config.task_leads_per_personal, 0);
        assert_eq!(config.direct_workers_per_personal, 4);
        assert_eq!(config.compact_percent, 70);
        assert_eq!(config.clarify_rounds, 3);
        assert_eq!(config.clarify_timeout_min, 30);
        assert_eq!(config.project_daily_budget, 0);
        assert_eq!(config.task_token_budget, 0);
        assert_eq!(config.compact_strategy, "summary");
        assert!(config.coordination);
        assert!(config.personal_model.is_empty());
        assert!(config.project_model.is_empty());
        assert!(config.worker_model.is_empty());
        assert!(!config.subagents);
        assert!(!config.swarm);
        // Turning it off explicitly is respected.
        fs::write(&path, "[agents]\npersonal = false\n").unwrap();
        assert!(!config_at(&path).personal);
        assert!(config_at(&path).background_wake);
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
            ..Default::default()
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
    fn progress_never_wakes_a_live_parent_and_merges_in_pending() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        ctx.subagents.put(record("child", "parent-a", "running"));
        let (parent_tx, parent_rx) = channel();
        lock_workers(&ctx.workers).insert("parent-a".into(), parent_tx);

        deliver_to_parent(&ctx, "parent-a", messages::KIND_PROGRESS, "step 1".into());
        assert!(parent_rx.try_recv().is_err(), "progress must not start a turn");
        deliver_to_parent(&ctx, "parent-a", messages::KIND_PROGRESS, "step 2".into());
        assert!(parent_rx.try_recv().is_err(), "merged progress must not start a turn");
        let pending = ctx.subagents.take_pending("parent-a");
        assert_eq!(pending, vec!["step 2".to_string()]);

        deliver_to_parent(&ctx, "parent-a", messages::KIND_NOTICE, "fyi".into());
        assert!(parent_rx.try_recv().is_err(), "notice must not start a turn");
        assert_eq!(ctx.subagents.take_pending("parent-a"), vec!["fyi".to_string()]);

        deliver_to_parent(&ctx, "parent-a", messages::KIND_RESULT, "done".into());
        let PiSessionCommand::Inject { content, .. } = parent_rx.try_recv().unwrap() else {
            panic!("expected a result wake");
        };
        assert_eq!(content, "done");
    }

    #[test]
    fn queued_progress_replaces_the_previous_progress() {
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        store.push_pending("parent", "step 1".into());
        store.replace_pending("parent", "step 1", "step 2".into());
        assert_eq!(store.take_pending("parent"), vec!["step 2".to_string()]);
        store.push_pending("parent", "other".into());
        store.replace_pending("parent", "missing", "new".into());
        assert_eq!(store.take_pending("parent"), vec!["other".to_string(), "new".to_string()]);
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
    fn auto_reports_keep_both_ends_and_point_at_subagent_status() {
        let text = format!("HEAD{}TAIL", "a".repeat(200));
        let truncated = truncate_report_to(&text, 12);
        assert!(truncated.starts_with("HEAD"), "the conclusion must survive: {truncated}");
        assert!(truncated.contains("TAIL"));
        assert!(truncated.contains("omitted 196 of 208 characters"));
        assert!(truncated.contains("subagent_status"));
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
        assert!(pending[0].contains("HEAD"));
        assert!(pending[0].contains("TAIL"));
        assert!(pending[0].contains("omitted 1008 of 5008 characters"));
        assert!(pending[0].contains("subagent_status"));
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
        assert!(validate_spawn_parent(&root, None).is_ok());
        assert!(validate_spawn_parent(&child, None).is_err());
        assert!(validate_spawn_parent(&root, Some(&record("root", "other", "done"))).is_err());

        // A Project Lead may spawn workers; a worker and the Personal Agent
        // may not spawn anything.
        let lead = project_record("lead", "personal", "proj-1");
        assert!(validate_spawn_parent(&child, Some(&lead)).is_ok());
        let worker = record("worker", "lead", "running");
        assert!(validate_spawn_parent(&child, Some(&worker)).is_err());
        let personal = SubagentRecord {
            role: Some("personal".into()),
            ..record("personal", "", "idle")
        };
        let error = validate_spawn_parent(&root, Some(&personal)).unwrap_err();
        assert!(error.starts_with("E_ROLE_TOOL_DENIED:"), "{error}");
    }

    #[test]
    fn enforces_role_limits_and_counts_only_running_children() {
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        // A Task Lead runs at most 3 active workers by default.
        for index in 0..3 {
            store.put(record(&format!("w{index}"), "lead-a", "running"));
        }
        let error = store.ensure_spawn_allowed("lead-a", "project", "worker", 3, 0, 4).unwrap_err();
        assert!(error.contains("max 3"), "{error}");
        assert!(error.starts_with("E_LIMIT:"), "{error}");
        // Idle and blocked workers do not take a slot.
        store.put(record("idle-w", "lead-b", "idle"));
        store.put(record("blocked-w", "lead-b", "blocked"));
        assert!(store.ensure_spawn_allowed("lead-b", "project", "worker", 3, 0, 4).is_ok());
        // A configured limit of 4 allows one more; the hard cap stays 4.
        assert!(store.ensure_spawn_allowed("lead-a", "project", "worker", 4, 0, 4).is_ok());
        store.put(record("w3", "lead-a", "running"));
        assert!(store.ensure_spawn_allowed("lead-a", "project", "worker", 99, 0, 4).is_err());

        // Personal runs unchecked Task Leads by default (0 = no limit).
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        for index in 0..8 {
            store.put(SubagentRecord {
                role: Some("project".into()),
                ..record(&format!("lead{index}"), "personal", "running")
            });
        }
        assert!(store.ensure_spawn_allowed("personal", "personal", "project", 3, 0, 4).is_ok());
        // A configured ceiling is enforced for active Task Leads only.
        let error = store.ensure_spawn_allowed("personal", "personal", "project", 3, 8, 4).unwrap_err();
        assert!(error.contains("task lead limit") && error.contains("max 8"), "{error}");
        store.put(SubagentRecord {
            role: Some("project".into()),
            ..record("idle-lead", "personal", "idle")
        });
        assert!(store.ensure_spawn_allowed("personal", "personal", "project", 3, 8, 4).is_err());
        store.put(SubagentRecord {
            role: Some("project".into()),
            ..record("done-lead", "personal", "done")
        });

        // Global worker cap: 12 active workers across projects.
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        for index in 0..12 {
            store.put(record(&format!("g{index}"), &format!("lead-{index}"), "running"));
        }
        let error = store.ensure_spawn_allowed("fresh-lead", "project", "worker", 3, 0, 4).unwrap_err();
        assert!(error.contains("global worker limit") && error.contains("max 12"), "{error}");
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        for index in 0..4 {
            store.put(record(&format!("done{index}"), "parent-a", "done"));
        }
        assert!(store.ensure_spawn_allowed("parent-a", "root", "worker", 3, 0, 4).is_ok());

        // Personal may run 4 direct workers at once; projects have their own
        // slots, so 4 direct workers do not block creating another task lead.
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        for index in 0..4 {
            store.put(record(&format!("dw{index}"), "personal", "running"));
        }
        let error = store.ensure_spawn_allowed("personal", "personal", "worker", 3, 0, 4).unwrap_err();
        assert!(error.contains("direct worker limit") && error.contains("max 4"), "{error}");
        assert!(store.ensure_spawn_allowed("personal", "personal", "project", 3, 0, 4).is_ok());
        // The direct worker limit is configurable (here 2 blocks the third).
        let error = store.ensure_spawn_allowed("personal", "personal", "worker", 3, 0, 2).unwrap_err();
        assert!(error.contains("direct worker limit") && error.contains("max 2"), "{error}");
        // A fifth direct worker waits until one finishes.
        store.put(record("dw0", "personal", "done"));
        assert!(store.ensure_spawn_allowed("personal", "personal", "worker", 3, 0, 4).is_ok());
    }

    #[test]
    fn reparenting_and_pending_move_follow_a_personal_fork() {
        let directory = tempfile::tempdir().unwrap();
        let store = SubagentStore::with_directory(directory.path().to_path_buf());
        store.put(project_record("lead-1", "personal-old", "proj-1"));
        store.put(record("other", "someone-else", "running"));
        store.push_pending("personal-old", "queued report".into());
        assert_eq!(store.reparent_children("personal-old", "personal-new"), 1);
        assert_eq!(
            store.get("lead-1").unwrap().parent_session_id,
            "personal-new"
        );
        assert_eq!(store.get("other").unwrap().parent_session_id, "someone-else");
        assert_eq!(store.move_pending("personal-old", "personal-new"), 1);
        assert!(store.take_pending("personal-old").is_empty());
        assert_eq!(store.take_pending("personal-new"), vec!["queued report"]);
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
            ctx: ctx.clone(),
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
        let store = SubagentStore::with_directory(directory.path().join("subagents"));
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
    fn worker_brief_defaults_fill_identifiers_and_keep_verification_fields() {
        let brief = json!({
            "goal": "fix the parser",
            "scope_in": ["src/parser.rs"],
            "scope_out": ["tests"],
            "acceptance_criteria": ["cargo test -p parser passes"],
            "refs": ["src/parser.rs:10"],
            "test_commands": ["cargo test -p parser"],
            "risk_level": "high",
        });
        let rendered =
            render_worker_brief_with_defaults("dev", &brief, "task-9").expect("rendered brief");
        assert!(rendered.contains("task-9 / dev"), "{rendered}");
        assert!(rendered.contains("风险级别：high"), "{rendered}");
        assert!(rendered.contains("测试命令："), "{rendered}");
        assert!(rendered.contains("cargo test -p parser"), "{rendered}");
        // Caller-provided identifiers are preserved.
        let explicit = json!({
            "task_id": "task-explicit",
            "worker_function": "verify",
            "goal": "verify parser",
            "acceptance_criteria": ["cargo test -p parser passes"],
            "diff_refs": ["src/parser.rs"],
        });
        let rendered =
            render_worker_brief_with_defaults("verify", &explicit, "task-9").expect("rendered brief");
        assert!(rendered.contains("task-explicit / verify"), "{rendered}");
        // Missing required fields still fail instead of being invented.
        assert!(render_worker_brief_with_defaults("dev", &json!({}), "task-9").is_err());
    }

    #[test]
    fn swarm_tasks_can_carry_structured_task_briefs() {
        let tasks = parse_swarm_tasks(&json!({
            "tasks": [
                {"task": "one", "task_brief": {"goal": "one"}},
                {"task": "two"},
            ]
        }))
        .unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            tasks[0].task_brief.as_ref().and_then(|brief| brief.get("goal")),
            Some(&json!("one"))
        );
        assert!(tasks[1].task_brief.is_none());
        let error = parse_swarm_tasks(&json!({
            "tasks": [{"task": "one", "task_brief": "not an object"}]
        }))
        .unwrap_err();
        assert!(error.contains("task_brief must be an object"), "{error}");
    }

    #[test]
    fn extension_declares_root_only_matrix_and_limits() {
        assert!(EXTENSION_SOURCE.contains("const SWARM_MAX_TASKS = 4;"));
        assert!(EXTENSION_SOURCE.contains("COPIE_SESSION_TOKEN"));
        assert!(!EXTENSION_SOURCE.contains("COPIE_CONTROL_TOKEN"));
        // The extension picks its role tool matrix from the frozen env var.
        assert!(EXTENSION_SOURCE.contains("COPIE_AGENT_ROLE"));
        assert!(EXTENSION_SOURCE.contains("PARENT_SESSION_ID"));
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
        // Legacy records read as workers with no project or function.
        assert_eq!(record.role, None);
        assert_eq!(record.project_id, None);
        assert_eq!(record.worker_function, None);
        assert_eq!(record.needs_user, None);
        assert_eq!(record.question_id, None);
        assert_eq!(record.prompt_version, None);
        assert_eq!(record.prompt_hash, None);
        assert_eq!(record.task_brief, None);
    }

    /// A world with a Personal session, one project and its Project Lead.
    fn personal_and_project(directory: &Path) -> (BridgeContext, projects::ProjectRecord) {
        let ctx = test_context(directory);
        let personal = projects::PersonalRecord {
            session_id: "personal-1".into(),
            cwd: directory.to_string_lossy().into_owned(),
            ..Default::default()
        };
        projects::save_personal_at(&ctx.personal_dir, &personal).unwrap();
        let now = now_ms();
        let project = projects::ProjectRecord {
            project_id: "proj-1".into(),
            name: "Payments".into(),
            goal: "refactor".into(),
            root: projects::canonical_root(directory),
            origin: projects::ORIGIN_AGENT.into(),
            agent_session_id: "lead-1".into(),
            status: projects::STATUS_IDLE.into(),
            created_at_ms: now,
            updated_at_ms: now,
            ..Default::default()
        };
        ctx.projects.put(project.clone()).unwrap();
        ctx.subagents
            .put(project_record("lead-1", "personal-1", "proj-1"));
        (ctx, project)
    }

    #[test]
    fn project_rpcs_require_the_personal_role_and_hide_workers() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        // A worker cannot list or dispatch projects.
        ctx.subagents.put(record("w1", "lead-1", "running"));
        let error = handle_rpc(&ctx, "w1", "project_list", &json!({})).unwrap_err();
        assert!(error.starts_with("E_ROLE_TOOL_DENIED:"), "{error}");
        let error = handle_rpc(
            &ctx,
            "w1",
            "project_send",
            &json!({"project_id": "proj-1", "kind": "dispatch", "task": "x"}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_ROLE_TOOL_DENIED:"), "{error}");

        let listed = handle_rpc(&ctx, "personal-1", "project_list", &json!({})).unwrap();
        assert_eq!(listed["projects"][0]["project_id"], "proj-1");
        assert_eq!(listed["projects"][0]["origin"], "agent");
        assert_eq!(listed["projects"][0]["goal"], "refactor");

        // `summary` never lists workers; `full` does, with bounded output.
        ctx.subagents.put(SubagentRecord {
            worker_function: Some("dev".into()),
            last_output: "working".into(),
            ..record("w1", "lead-1", "running")
        });
        let summary = handle_rpc(
            &ctx,
            "personal-1",
            "project_status",
            &json!({"project_id": "proj-1"}),
        )
        .unwrap();
        assert!(summary["projects"][0].get("workers").is_none());
        assert!(!summary.to_string().contains("w1"));
        let full = handle_rpc(
            &ctx,
            "personal-1",
            "project_status",
            &json!({"project_id": "proj-1", "detail": "full"}),
        )
        .unwrap();
        assert_eq!(full["projects"][0]["workers"][0]["session_id"], "w1");
        assert_eq!(full["projects"][0]["workers"][0]["worker_function"], "dev");
    }

    #[test]
    fn project_create_rejects_bad_roots_and_rolls_back_a_failed_lead() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let error = handle_rpc(&ctx, "personal-1", "project_create", &json!({"name": "X", "root": "../escape"}))
            .unwrap_err();
        assert!(error.contains("..") || error.contains("escapes"), "{error}");
        assert!(handle_rpc(&ctx, "personal-1", "project_create", &json!({})).is_err());

        // The Personal session has no pi session file here, so spawning the
        // lead fails and the registry entry must be rolled back.
        let error = handle_rpc(
            &ctx,
            "personal-1",
            "project_create",
            &json!({"name": "New Idea"}),
        )
        .unwrap_err();
        assert!(error.contains("parent session") || error.contains("session"), "{error}");
        assert_eq!(ctx.projects.list().len(), 1);
        assert!(ctx
            .projects
            .list()
            .iter()
            .all(|project| project.name != "New Idea"));
    }

    #[test]
    fn project_question_waits_on_personal_and_never_on_the_user() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let (personal_tx, personal_rx) = channel();
        lock_workers(&ctx.workers).insert("personal-1".into(), personal_tx);

        let result = handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({
                "kind": "question",
                "message": "Should the old token stay supported?",
                "needs_user": true,
                "options": [{"label": "A", "meaning": "keep"}, {"label": "B", "meaning": "drop"}],
                "recommendation": "B"
            }),
        )
        .unwrap();
        let question_id = result["question_id"].as_str().unwrap().to_string();
        // `needs_user` is a hint: the project waits on Personal, not the user.
        assert_eq!(
            ctx.projects.get("proj-1").unwrap().status,
            projects::STATUS_WAITING_AGENT
        );
        let record = ctx.questions.get(&question_id).unwrap();
        assert_eq!(record.state, questions::STATE_OPEN);
        assert!(record.needs_user);
        assert_eq!(record.options.len(), 2);
        assert_eq!(
            ctx.subagents.get("lead-1").unwrap().question_id.as_deref(),
            Some(question_id.as_str())
        );
        let PiSessionCommand::Inject { content, .. } = personal_rx.try_recv().unwrap() else {
            panic!("expected a report to Personal");
        };
        assert!(content.contains("[project \"Payments\" question]"), "{content}");

        // A repeated question in the same project merges into the same record.
        let again = handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({"kind": "blocked", "message": "Should the old token stay supported?"}),
        )
        .unwrap();
        assert_eq!(again["question_id"].as_str(), Some(question_id.as_str()));
        assert_eq!(ctx.questions.list().len(), 1);
    }

    /// A stand-in worker that acknowledges injected messages and forwards
    /// their content to the test.
    fn fake_worker(ctx: &BridgeContext, id: &str) -> std::sync::mpsc::Receiver<String> {
        let (tx, rx) = channel();
        let (content_tx, content_rx) = channel();
        lock_workers(&ctx.workers).insert(id.to_string(), tx);
        std::thread::spawn(move || {
            while let Ok(command) = rx.recv() {
                if let PiSessionCommand::Inject { content, reply, .. } = command {
                    let _ = content_tx.send(content);
                    if let Some(reply) = reply {
                        let _ = reply.send(Ok(()));
                    }
                }
            }
        });
        content_rx
    }

    #[test]
    fn clarify_is_capped_and_bound_to_its_project() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let lead_rx = fake_worker(&ctx, "lead-1");
        let reported = handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({"kind": "question", "message": "Which database?"}),
        )
        .unwrap();
        let question_id = reported["question_id"].as_str().unwrap().to_string();

        let clarify = json!({
            "project_id": "proj-1",
            "question_id": question_id,
            "questions": [{"q": "which db?", "why": "schema", "impact": "migrations"}]
        });
        for round in 1..=3 {
            let result = handle_rpc(&ctx, "personal-1", "project_clarify", &clarify).unwrap();
            assert_eq!(result["clarify_round"], round);
        }
        let error = handle_rpc(&ctx, "personal-1", "project_clarify", &clarify).unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");
        // The project stays waiting_agent while clarifying.
        assert_eq!(
            ctx.projects.get("proj-1").unwrap().status,
            projects::STATUS_WAITING_AGENT
        );
        let content = lead_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(content.contains("clarify round 1"), "{content}");

        // Too many questions or a missing why is refused before anything is sent.
        let too_many = json!({
            "project_id": "proj-1", "question_id": question_id,
            "questions": [
                {"q": "a", "why": "b", "impact": "c"}, {"q": "a", "why": "b", "impact": "c"},
                {"q": "a", "why": "b", "impact": "c"}, {"q": "a", "why": "b", "impact": "c"},
                {"q": "a", "why": "b", "impact": "c"}
            ]
        });
        assert!(handle_rpc(&ctx, "personal-1", "project_clarify", &too_many).is_err());

        // A question from another project is refused.
        ctx.projects
            .put(projects::ProjectRecord {
                project_id: "proj-2".into(),
                name: "Other".into(),
                agent_session_id: "lead-2".into(),
                ..Default::default()
            })
            .unwrap();
        let wrong = handle_rpc(
            &ctx,
            "personal-1",
            "project_clarify",
            &json!({
                "project_id": "proj-2",
                "question_id": question_id,
                "questions": [{"q": "a", "why": "b", "impact": "c"}]
            }),
        )
        .unwrap_err();
        assert!(wrong.starts_with("E_SCOPE_DENIED:"), "{wrong}");
    }

    #[test]
    fn ask_user_moves_to_waiting_user_and_answers_close_the_question() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let lead_rx = fake_worker(&ctx, "lead-1");
        let reported = handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({"kind": "question", "message": "Keep the old token?"}),
        )
        .unwrap();
        let question_id = reported["question_id"].as_str().unwrap().to_string();

        // An oversized card is refused.
        let too_long = handle_rpc(
            &ctx,
            "personal-1",
            "ask_user",
            &json!({
                "background": "b".repeat(500),
                "question": "q".repeat(200),
                "project_id": "proj-1",
                "question_id": question_id
            }),
        )
        .unwrap_err();
        assert!(too_long.starts_with("E_LIMIT:"), "{too_long}");
        assert_eq!(
            ctx.projects.get("proj-1").unwrap().status,
            projects::STATUS_WAITING_AGENT
        );

        let card = handle_rpc(
            &ctx,
            "personal-1",
            "ask_user",
            &json!({
                "background": "Payment refactor blocks the release.",
                "question": "Keep the old token?",
                "project_id": "proj-1",
                "question_id": question_id,
                "options": [{"label": "A", "meaning": "keep"}, {"label": "B", "meaning": "drop"}],
                "recommendation": "B"
            }),
        )
        .unwrap();
        assert_eq!(card["state"], "awaiting_user");
        assert_eq!(
            ctx.projects.get("proj-1").unwrap().status,
            projects::STATUS_WAITING_USER
        );

        let answered = handle_rpc(
            &ctx,
            "personal-1",
            "question_answer",
            &json!({"question_id": question_id, "answer": "B", "source": "user"}),
        )
        .unwrap();
        assert_eq!(answered["ok"], true);
        assert_eq!(answered["project_id"], "proj-1");
        let record = ctx.questions.get(&question_id).unwrap();
        assert_eq!(record.state, questions::STATE_CLOSED);
        assert_eq!(record.answer, "B");
        assert_eq!(record.source, "user");
        assert_eq!(
            ctx.projects.get("proj-1").unwrap().status,
            projects::STATUS_WORKING
        );
        let content = lead_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(content.contains("answer to"), "{content}");
        assert!(content.contains('B'));
    }

    #[test]
    fn project_answer_closes_the_question_and_answers_with_basis() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let lead_rx = fake_worker(&ctx, "lead-1");
        let reported = handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({"kind": "question", "message": "Which migration tool?"}),
        )
        .unwrap();
        let question_id = reported["question_id"].as_str().unwrap().to_string();
        let answer = handle_rpc(
            &ctx,
            "personal-1",
            "project_send",
            &json!({
                "project_id": "proj-1",
                "kind": "answer",
                "answer": "Use the existing migration runner.",
                "question_id": question_id,
                "basis": "project_decision"
            }),
        )
        .unwrap();
        assert_eq!(answer["accepted"], true);
        assert_eq!(answer["question_id"], question_id);
        let record = ctx.questions.get(&question_id).unwrap();
        assert_eq!(record.state, questions::STATE_CLOSED);
        assert_eq!(record.source, "personal");
        assert_eq!(record.basis, "project_decision");
        let content = lead_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            content.contains(&format!("[Message from {}]", personal_display_name())),
            "{content}"
        );
        assert!(content.contains("migration runner"));
        assert_eq!(
            ctx.projects.get("proj-1").unwrap().status,
            projects::STATUS_WORKING
        );
        // A dispatch with an unknown project is refused.
        let error = handle_rpc(
            &ctx,
            "personal-1",
            "project_send",
            &json!({"project_id": "proj-nope", "kind": "dispatch", "task": "x"}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");
    }

    #[test]
    fn dispatch_declares_cross_project_grants_and_revoke_cascades() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let lead_rx = fake_worker(&ctx, "lead-1");
        let target = tempfile::tempdir().unwrap();
        let target_root = projects::canonical_root(target.path());
        let result = handle_rpc(
            &ctx,
            "personal-1",
            "project_send",
            &json!({
                "project_id": "proj-1",
                "kind": "dispatch",
                "task": "Update the backend contract",
                "intent": {
                    "goal": "Update the backend contract",
                    "scope_in": ["contract"],
                    "scope_out": ["unrelated services"],
                    "acceptance_criteria": ["contract matches the new API"],
                    "refs": ["src/contract.rs"]
                },
                "allowed_roots": [target.path().to_string_lossy()],
                "ops": ["read", "write"],
                "memory_topics": ["interfaces"]
            }),
        )
        .unwrap();
        let grant_ids = result["grant_ids"].as_array().unwrap();
        assert_eq!(grant_ids.len(), 1);
        let grant_id = grant_ids[0].as_str().unwrap().to_string();
        let grant = ctx.grants.get(&grant_id).unwrap();
        assert_eq!(grant.expiry_mode, grants::EXPIRY_TASK);
        assert_eq!(grant.target_root, target_root);
        assert_eq!(grant.evidence.message_id.is_some(), true);
        // A root-only target has no project memory scope to read.
        assert!(grant.memory_access.is_none());
        let content = lead_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            content.contains(&format!("[Message from {}]", personal_display_name())),
            "{content}"
        );
        assert!(content.contains("## 任务 task-"), "the Bridge injects task_id: {content}");
        // A raw one-line dispatch without a completed IntentBrief is refused.
        let missing = handle_rpc(
            &ctx,
            "personal-1",
            "project_send",
            &json!({"project_id": "proj-1", "kind": "dispatch", "task": "x"}),
        )
        .unwrap_err();
        assert!(missing.starts_with("E_INVALID:"), "{missing}");
        assert!(missing.contains("IntentBrief"), "{missing}");

        // A dispatch that names another project creates a grant with read-only
        // memory access limited to the declared topics.
        let other_root = tempfile::tempdir().unwrap();
        ctx.projects
            .put(projects::ProjectRecord {
                project_id: "proj-2".into(),
                name: "Backend".into(),
                root: projects::canonical_root(other_root.path()),
                agent_session_id: "lead-2".into(),
                ..Default::default()
            })
            .unwrap();
        let named = handle_rpc(
            &ctx,
            "personal-1",
            "project_send",
            &json!({
                "project_id": "proj-1",
                "kind": "dispatch",
                "task": "Change the contract",
                "intent": {
                    "goal": "Change the contract",
                    "scope_in": ["contract"],
                    "scope_out": ["unrelated services"],
                    "acceptance_criteria": ["contract matches the new API"],
                    "refs": ["src/contract.rs"]
                },
                "involved_projects": ["proj-2"],
                "ops": ["read"],
                "memory_topics": ["interfaces"]
            }),
        )
        .unwrap();
        let named_id = named["grant_ids"][0].as_str().unwrap().to_string();
        let named_grant = ctx.grants.get(&named_id).unwrap();
        let access = named_grant.memory_access.unwrap();
        assert_eq!(access.mode, "read_only");
        assert_eq!(access.scope, "project:proj-2");
        assert_eq!(access.topics, vec!["interfaces".to_string()]);
        // An unknown involved project is refused.
        let error = handle_rpc(
            &ctx,
            "personal-1",
            "project_send",
            &json!({
                "project_id": "proj-1",
                "kind": "dispatch",
                "task": "x",
                "intent": {
                    "goal": "x",
                    "scope_in": ["x"],
                    "scope_out": ["unrelated"],
                    "acceptance_criteria": ["x"],
                    "refs": ["x"]
                },
                "involved_projects": ["proj-nope"]
            }),
        )
        .unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");

        // Personal sees every grant; the project lead sees only its own.
        let all = handle_rpc(&ctx, "personal-1", "cross_project_grants", &json!({})).unwrap();
        assert_eq!(all["grants"].as_array().unwrap().len(), 2);
        let own = handle_rpc(&ctx, "lead-1", "cross_project_grants", &json!({})).unwrap();
        assert_eq!(own["grants"].as_array().unwrap().len(), 2);
        let worker_error = handle_rpc(&ctx, "w1", "cross_project_grants", &json!({})).unwrap_err();
        assert!(worker_error.starts_with("E_ROLE_TOOL_DENIED:"), "{worker_error}");

        let revoked = handle_rpc(
            &ctx,
            "personal-1",
            "cross_project_revoke",
            &json!({"grant_id": grant_id}),
        )
        .unwrap();
        assert_eq!(revoked["revoked"][0], grant_id);
        assert_eq!(ctx.grants.get(&grant_id).unwrap().status, grants::STATUS_REVOKED);
        let error = handle_rpc(
            &ctx,
            "personal-1",
            "cross_project_revoke",
            &json!({"grant_id": grant_id}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");
        // A project lead cannot revoke grants.
        let error = handle_rpc(
            &ctx,
            "lead-1",
            "cross_project_revoke",
            &json!({"grant_id": grant_id}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_ROLE_TOOL_DENIED:"), "{error}");
    }

    #[test]
    fn memory_rpc_resolves_bridge_grants_and_prompt_dynamic_injects_projects() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let other_root = tempfile::tempdir().unwrap();
        ctx.projects
            .put(projects::ProjectRecord {
                project_id: "proj-2".into(),
                name: "Backend".into(),
                root: projects::canonical_root(other_root.path()),
                agent_session_id: "lead-2".into(),
                ..Default::default()
            })
            .unwrap();
        let created = ctx
            .grants
            .create(
                grants::dispatch_grant(
                    "proj-1",
                    Some("proj-2".into()),
                    projects::canonical_root(other_root.path()),
                    Vec::new(),
                    vec!["read".into()],
                    vec!["interfaces".into()],
                    Some("task-1".into()),
                    Some("lead-1".into()),
                    Some("msg-1".into()),
                    None,
                    None,
                    None,
                ),
                now_ms(),
            )
            .unwrap();
        let caller = memory::Caller {
            role: "project".into(),
            session_id: "lead-1".into(),
            project_id: Some("proj-1".into()),
            root: None,
        };
        let resolved = resolve_memory_grant(
            &ctx,
            &caller,
            &json!({"query": "x", "scope": "project:proj-2", "grant_id": created.grant_id}),
        )
        .unwrap();
        assert_eq!(resolved["grant"]["from_project_id"], "proj-1");
        assert_eq!(resolved["grant"]["target_project_id"], "proj-2");
        assert_eq!(resolved["grant"]["active"], true);
        assert_eq!(resolved["grant"]["topics"][0], "interfaces");
        let other = memory::Caller {
            role: "project".into(),
            session_id: "lead-2".into(),
            project_id: Some("proj-2".into()),
            root: None,
        };
        assert!(
            resolve_memory_grant(&ctx, &other, &json!({"grant_id": created.grant_id}))
                .unwrap_err()
                .starts_with("E_SCOPE_DENIED")
        );
        ctx.grants.revoke(&created.grant_id, "personal-1", now_ms());
        let revoked = resolve_memory_grant(
            &ctx,
            &caller,
            &json!({"grant_id": created.grant_id}),
        )
        .unwrap();
        assert_eq!(revoked["grant"]["active"], false);

        let dynamic = handle_rpc(&ctx, "personal-1", "prompt_dynamic", &json!({})).unwrap();
        let projects = dynamic["sections"]["copie_projects"].as_str().unwrap();
        assert!(projects.contains("proj-1") && projects.contains("proj-2"));
        assert!(projects.contains("目标：refactor"), "{projects}");
        assert!(projects.contains("路径："), "{projects}");
        ctx.subagents.put(record("w1", "lead-1", "running"));
        let worker = handle_rpc(&ctx, "w1", "prompt_dynamic", &json!({})).unwrap();
        assert!(worker["sections"].as_object().unwrap().is_empty());
        for (method, params) in [
            ("memory_topics", json!({})),
            ("memory_archive", json!({})),
            ("memory_summary", json!({"summary": "x"})),
        ] {
            let error = handle_rpc(&ctx, "w1", method, &params).unwrap_err();
            assert!(error.starts_with("E_SCOPE_DENIED"), "{method}: {error}");
        }
    }

    #[test]
    fn cross_project_requests_queue_and_notify_personal() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let (personal_tx, personal_rx) = channel();
        lock_workers(&ctx.workers).insert("personal-1".into(), personal_tx);
        let target = tempfile::tempdir().unwrap();
        let result = handle_rpc(
            &ctx,
            "lead-1",
            "request_cross_project_access",
            &json!({
                "target_root": target.path().to_string_lossy(),
                "ops": ["read"],
                "reason": "need the API contract"
            }),
        )
        .unwrap();
        assert_eq!(result["status"], "pending");
        assert!(result["pending_id"].as_str().unwrap().starts_with("req-"));
        assert_eq!(ctx.grants.pending_requests().len(), 1);
        // Personal is told a request is waiting; a notice never wakes it.
        assert!(
            personal_rx.try_recv().is_err(),
            "notice must wait in pending instead of starting a Personal turn"
        );
        let pending = ctx.subagents.take_pending("personal-1");
        assert_eq!(pending.len(), 1);
        assert!(pending[0].contains("cross-project request"), "{:?}", pending);
        ctx.subagents.put(record("w1", "lead-1", "running"));
        let error = handle_rpc(
            &ctx,
            "w1",
            "request_cross_project_access",
            &json!({"target_root": target.path().to_string_lossy(), "ops": ["read"], "reason": "x"}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_ROLE_TOOL_DENIED:"), "{error}");
    }

    #[test]
    fn results_that_changed_code_owe_evidence_whatever_the_worker_calls_itself() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        // A review worker is not excused by its label: it reported an edit, so
        // its result owes exactly the evidence a dev result owes.
        ctx.subagents.put(SubagentRecord {
            role: Some("worker".into()),
            worker_function: Some("review".into()),
            project_id: Some("proj-1".into()),
            cwd: Some(projects::canonical_root(directory.path())),
            ..record("w1", "lead-1", "running")
        });
        let (lead_tx, lead_rx) = channel();
        lock_workers(&ctx.workers).insert("lead-1".into(), lead_tx);
        let touched = handle_rpc(
            &ctx,
            "w1",
            "file_touch",
            &json!({"path": "src/lib.rs", "op": "edit"}),
        )
        .unwrap();
        assert_eq!(touched["ok"], true);

        let error = handle_rpc(
            &ctx,
            "w1",
            "report",
            &json!({"kind": "result", "message": "fixed it"}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{error}");
        // Nothing reached the Project Lead and the rejection was audited.
        assert!(lead_rx.try_recv().is_err());
        let audit = std::fs::read_to_string(ctx.audit_dir.join("test_integrity.jsonl")).unwrap();
        let entry: Value = serde_json::from_str(audit.lines().next().unwrap()).unwrap();
        assert_eq!(entry["decision"], "reject");
        assert_eq!(entry["code"], "E_TEST_EVIDENCE_REQUIRED");
        assert_eq!(entry["worker_function"], "review");

        // Weakening tests without a reason is refused as an integrity issue.
        let error = handle_rpc(
            &ctx,
            "w1",
            "report",
            &json!({
                "kind": "result",
                "message": "done",
                "test_evidence": [{"command": "cargo test", "exit_code": 0}],
                "test_integrity": {"no_gaming": true},
                "test_changes": [{"files": ["tests/a.rs"], "assertions_changed": false}]
            }),
        )
        .unwrap_err();
        assert!(error.starts_with("E_TEST_INTEGRITY:"), "{error}");

        let ok = handle_rpc(
            &ctx,
            "w1",
            "report",
            &json!({
                "kind": "result",
                "message": "done",
                "test_evidence": [{"command": "cargo test", "exit_code": 0, "passed": 12}],
                "test_integrity": {"no_gaming": true, "unverified_items": ["manual ui check"]}
            }),
        )
        .unwrap();
        assert_eq!(ok["kind"], "result");
        let PiSessionCommand::Inject { content, .. } = lead_rx.try_recv().unwrap() else {
            panic!("expected the result report to reach the Project Lead");
        };
        assert!(content.contains("[subagent \"label-w1\" result]"), "{content}");
        let audit = std::fs::read_to_string(ctx.audit_dir.join("test_integrity.jsonl")).unwrap();
        assert!(audit.lines().count() >= 2);
    }

    #[test]
    fn a_worker_that_only_read_files_reports_without_test_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        ctx.subagents.put(SubagentRecord {
            role: Some("worker".into()),
            worker_function: Some("research".into()),
            project_id: Some("proj-1".into()),
            cwd: Some(projects::canonical_root(directory.path())),
            ..record("w2", "lead-1", "running")
        });
        let (lead_tx, lead_rx) = channel();
        lock_workers(&ctx.workers).insert("lead-1".into(), lead_tx);
        // Reads only: the coordination table never records a write.
        let checked = handle_rpc(
            &ctx,
            "w2",
            "file_check",
            &json!({"path": "src/lib.rs", "op": "edit"}),
        )
        .unwrap();
        assert!(checked["notice"].is_null());
        let accepted = handle_rpc(
            &ctx,
            "w2",
            "report",
            &json!({"kind": "result", "message": "read the module, no bug found"}),
        )
        .unwrap();
        assert_eq!(accepted["delivered"], true);
        assert!(lead_rx.try_recv().is_ok());
        // Declaring a change still gates the same worker: the label neither
        // grants an exemption nor forces extra work.
        let error = handle_rpc(
            &ctx,
            "w2",
            "report",
            &json!({"kind": "result", "message": "patched it", "code_changed": true}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{error}");
    }

    #[test]
    fn a_project_result_report_updates_the_registry_and_ends_task_grants() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let (personal_tx, personal_rx) = channel();
        lock_workers(&ctx.workers).insert("personal-1".into(), personal_tx);
        let grant = ctx
            .grants
            .create(
                grants::dispatch_grant(
                    "proj-1",
                    None,
                    "/repo/b".into(),
                    vec![],
                    vec!["read".into()],
                    vec![],
                    Some("task-1".into()),
                    Some("lead-1".into()),
                    Some("msg-1".into()),
                    None,
                    None,
                    None,
                ),
                1_000,
            )
            .unwrap();
        handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({"kind": "result", "message": "Integrated and verified."}),
        )
        .unwrap();
        let project = ctx.projects.get("proj-1").unwrap();
        assert_eq!(project.status, projects::STATUS_DONE);
        assert_eq!(project.last_summary, "Integrated and verified.");
        assert_eq!(
            ctx.grants.get(&grant.grant_id).unwrap().status,
            grants::STATUS_EXPIRED
        );
        assert_eq!(
            ctx.grants.get(&grant.grant_id).unwrap().expired_reason.as_deref(),
            Some(grants::REASON_TASK_END)
        );
        let PiSessionCommand::Inject { content, .. } = personal_rx.try_recv().unwrap() else {
            panic!("expected the result to reach Personal");
        };
        assert!(content.contains("[project \"Payments\" result]"), "{content}");
    }

    #[test]
    fn base_options_bind_the_role_environment_and_static_prompt() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        let env = AgentEnv {
            role: "project".into(),
            project_id: Some("proj-1".into()),
            worker_function: None,
            ..Default::default()
        };
        let options = base_options(&ctx, None, &env, "token");
        let value = |key: &str| {
            options
                .env
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("COPIE_AGENT_ROLE"), Some("project".into()));
        assert_eq!(value("COPIE_PROJECT_ID"), Some("proj-1".into()));
        assert_eq!(value("COPIE_WORKER_FUNCTION"), None);
        // Every role keeps MCP: role boundaries are a prompt-level soft
        // constraint, not a tool cutoff.
        assert!(!options.no_mcp);
        let prompt = options.append_system_prompt.unwrap();
        let expected = prompts::static_system(&prompts::PromptProfile::project_lead())
            .unwrap()
            .0;
        assert_eq!(prompt, expected);

        // A dispatcher-authored task role is appended after the fixed role
        // prompt (never replaces it), and the skills whitelist is passed to
        // the extension through the environment.
        let overlay = prompts::render_task_role(&json!({
            "identity": "并发与租约工程师",
            "capabilities": ["能写并发单测"],
            "rules": ["只改 harness"]
        }))
        .unwrap();
        let worker_with_role = AgentEnv {
            role: "worker".into(),
            project_id: Some("proj-1".into()),
            worker_function: Some("dev".into()),
            task_role: Some(overlay.clone()),
            skills: Some(vec!["tdd".into(), "systematic-debugging".into()]),
        };
        let options = base_options(&ctx, None, &worker_with_role, "token");
        let prompt = options.append_system_prompt.unwrap();
        let base = prompts::static_system(&prompts::PromptProfile::worker(
            prompts::WorkerFunction::Dev,
        ))
        .unwrap()
        .0;
        assert!(prompt.starts_with(&base), "the fixed role prompt comes first");
        assert!(prompt.ends_with(&overlay), "the task role overlay follows it");
        let value = |key: &str| {
            options
                .env
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            value("COPIE_TASK_SKILLS"),
            Some("tdd,systematic-debugging".into())
        );
        assert_eq!(value("COPIE_TASK_ROLE"), Some(overlay.clone()));
        // No overlay and no skills keeps the prompt/env clean.
        let plain = AgentEnv {
            role: "worker".into(),
            project_id: Some("proj-1".into()),
            worker_function: Some("verify".into()),
            ..Default::default()
        };
        let plain = base_options(&ctx, None, &plain, "token");
        assert!(!plain.append_system_prompt.unwrap().contains("本任务角色"));
        assert!(plain
            .env
            .iter()
            .all(|(name, _)| name != "COPIE_TASK_SKILLS" && name != "COPIE_TASK_ROLE"));

        let personal = AgentEnv {
            role: "personal".into(),
            ..Default::default()
        };
        assert!(!base_options(&ctx, None, &personal, "token").no_mcp);

        let worker = AgentEnv {
            role: "worker".into(),
            project_id: Some("proj-1".into()),
            worker_function: Some("verify".into()),
            ..Default::default()
        };
        let options = base_options(&ctx, None, &worker, "token");
        assert!(!options.no_mcp);
        let value = |key: &str| {
            options
                .env
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("COPIE_AGENT_ROLE"), Some("worker".into()));
        assert_eq!(value("COPIE_WORKER_FUNCTION"), Some("verify".into()));
        let prompt = options.append_system_prompt.unwrap();
        let expected = prompts::static_system(&prompts::PromptProfile::worker(
            prompts::WorkerFunction::Verify,
        ))
        .unwrap()
        .0;
        assert_eq!(prompt, expected);

        // Legacy root sessions are unchanged.
        assert!(!base_options(&ctx, None, &AgentEnv::default(), "token").no_mcp);
    }

    #[test]
    fn personal_display_strings_never_say_personal_agent() {
        use copie_desktop_i18n::Language;
        let name = personal_display_name();
        assert!(
            name == "个人助理" || name == "Personal Assistant",
            "unexpected display name: {name}"
        );
        assert!(!name.contains("Personal Agent"));
        assert_eq!(personal_previous_label_for(Language::ZhHans), "个人助理（旧）");
        assert_eq!(
            personal_previous_label_for(Language::En),
            "Personal Assistant (previous)"
        );
        assert_eq!(
            personal_unavailable_reason_for(Language::ZhHans),
            "个人助理当前不可用"
        );
        assert_eq!(
            personal_unavailable_reason_for(Language::En),
            "Personal Assistant is not available"
        );
        for text in [
            personal_previous_label_for(Language::ZhHans),
            personal_previous_label_for(Language::En),
            personal_unavailable_reason_for(Language::ZhHans).to_string(),
            personal_unavailable_reason_for(Language::En).to_string(),
            personal_not_registered_reason().to_string(),
        ] {
            assert!(!text.contains("Personal Agent"), "{text}");
        }
    }

    #[test]
    fn worker_function_and_task_brief_are_validated_and_stored() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = test_context(directory.path());
        // An unknown worker function is refused before any process starts.
        let error = handle_rpc(
            &ctx,
            "parent-a",
            "spawn",
            &json!({"task": "x", "worker_function": "boss"}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");
        // A task brief with missing required fields is refused too.
        let error = handle_rpc(
            &ctx,
            "parent-a",
            "spawn",
            &json!({"task": "x", "worker_function": "dev", "task_brief": {}}),
        )
        .unwrap_err();
        assert!(!error.is_empty());
    }

    #[test]
    fn task_dispatch_requires_personal_a_brief_and_a_target_folder() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let brief = json!({
            "goal": "fix the parser",
            "scope_in": ["src/parser.rs"],
            "scope_out": ["tests"],
            "acceptance_criteria": ["cargo test -p parser passes"],
            "refs": ["src/parser.rs:10"],
        });
        // A Project Lead or worker cannot start direct workers.
        let mut with_cwd = brief.clone();
        with_cwd["cwd"] = json!(directory.path().to_string_lossy());
        let error = handle_rpc(&ctx, "lead-1", "task_dispatch", &with_cwd).unwrap_err();
        assert!(error.starts_with("E_ROLE_TOOL_DENIED:"), "{error}");
        // The brief must carry the TaskBrief fields, not a bare one-liner.
        let error = handle_rpc(
            &ctx,
            "personal-1",
            "task_dispatch",
            &json!({"goal": "fix", "cwd": directory.path().to_string_lossy()}),
        )
        .unwrap_err();
        assert!(error.starts_with("E_INVALID:"), "{error}");
        // Unknown worker functions are refused before any process starts.
        let mut bad_function = with_cwd.clone();
        bad_function["worker_function"] = json!("boss");
        let error = handle_rpc(&ctx, "personal-1", "task_dispatch", &bad_function).unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");
        // The worker's folder must exist: no implicit fallback to Home.
        let error = handle_rpc(&ctx, "personal-1", "task_dispatch", &brief).unwrap_err();
        assert!(error.contains("cwd") && error.starts_with("E_INVALID:"), "{error}");
        let mut missing = with_cwd.clone();
        missing["cwd"] = json!(directory.path().join("missing").to_string_lossy());
        let error = handle_rpc(&ctx, "personal-1", "task_dispatch", &missing).unwrap_err();
        assert!(error.starts_with("E_INVALID:"), "{error}");
        // An unknown project id is refused instead of silently ignoring it.
        let mut unknown_project = with_cwd.clone();
        unknown_project["project_id"] = json!("proj-missing");
        let error = handle_rpc(&ctx, "personal-1", "task_dispatch", &unknown_project).unwrap_err();
        assert!(error.contains("unknown project"), "{error}");
        // The task role overlay is validated before any process starts.
        let mut bad_role = with_cwd.clone();
        bad_role["task_prompt"] = json!({"capabilities": ["no identity"]});
        let error = handle_rpc(&ctx, "personal-1", "task_dispatch", &bad_role).unwrap_err();
        assert!(error.starts_with("E_INVALID:") && error.contains("identity"), "{error}");
        let mut bad_skills = with_cwd.clone();
        bad_skills["skills"] = json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        let error = handle_rpc(&ctx, "personal-1", "task_dispatch", &bad_skills).unwrap_err();
        assert!(error.starts_with("E_INVALID:") && error.contains("at most 8"), "{error}");
    }

    #[test]
    fn a_forked_personal_session_moves_project_ownership_and_queue() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        ctx.subagents.push_pending("personal-1", "queued".into());
        assert_eq!(ctx.subagents.reparent_children("personal-1", "personal-2"), 1);
        assert_eq!(ctx.subagents.move_pending("personal-1", "personal-2"), 1);
        assert_eq!(
            ctx.subagents.get("lead-1").unwrap().parent_session_id,
            "personal-2"
        );
        // The project group itself never changes: same project, same lead.
        assert_eq!(ctx.projects.get("proj-1").unwrap().agent_session_id, "lead-1");
        assert_eq!(ctx.subagents.take_pending("personal-2"), vec!["queued"]);
    }
    #[test]
    fn worker_memory_suggestions_are_bounded_and_redacted() {
        let lines = memory_suggestion_lines(&json!({
            "memory_suggestions": [
                {"kind": "decision", "text": "登录接口保留旧 token 兼容", "why": "兼容旧客户端"},
                {"kind": "rule", "text": "api_key=sk-secret123 不能入库"},
                {"kind": "note", "text": "第三条应被 maxItems 忽略"}
            ]
        }));
        assert!(lines.contains("[decision] 登录接口保留旧 token 兼容"));
        assert!(lines.contains("依据：兼容旧客户端"));
        assert!(!lines.contains("sk-secret123"));
        assert!(!lines.contains("第三条"));
    }

    #[test]
    fn memory_bridge_functional_save_recall_capture_and_isolation() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());

        // Personal explicit "remember": global preference routes to USER.md.
        let saved = handle_rpc(
            &ctx,
            "personal-1",
            "memory_save",
            &json!({
                "text": "回答先给结论",
                "scope": "global",
                "topic": "user",
                "title": "回答风格",
                "kind": "preference",
                "key": "pref-answer",
                "confirmed_by": "user"
            }),
        )
        .unwrap();
        assert_eq!(saved["file"], "USER.md");
        handle_rpc(
            &ctx,
            "personal-1",
            "memory_save",
            &json!({
                "text": "回答先给结论再给依据",
                "scope": "global",
                "topic": "user",
                "title": "回答风格",
                "kind": "preference",
                "key": "pref-answer",
                "confirmed_by": "user"
            }),
        )
        .unwrap();
        let rule = handle_rpc(
            &ctx,
            "personal-1",
            "memory_save",
            &json!({
                "text": "删除文件前先确认",
                "scope": "global",
                "topic": "rules",
                "title": "删除规则",
                "kind": "rule"
            }),
        )
        .unwrap();
        assert_eq!(rule["file"], "RULES.md");

        let dynamic = handle_rpc(&ctx, "personal-1", "prompt_dynamic", &json!({})).unwrap();
        let memory = dynamic["sections"]["copie_memory"].as_str().unwrap();
        assert!(memory.contains("回答先给结论再给依据"));
        assert!(!memory.contains("回答先给结论\n"));
        assert!(memory.contains("删除文件前先确认"));
        assert!(!memory.contains("copie-meta"));

        // Project leads cannot write global memory, but can save project memory.
        let denied = handle_rpc(
            &ctx,
            "lead-1",
            "memory_save",
            &json!({"text": "不该写全局", "scope": "global"}),
        )
        .unwrap_err();
        assert!(denied.starts_with("E_SCOPE_DENIED"), "{denied}");
        let project_saved = handle_rpc(
            &ctx,
            "lead-1",
            "memory_save",
            &json!({
                "text": "项目采用事件总线通信",
                "topic": "architecture",
                "title": "架构决策",
                "kind": "decision"
            }),
        )
        .unwrap();
        assert_eq!(project_saved["file"], "topics/architecture.md");
        let dynamic = handle_rpc(&ctx, "lead-1", "prompt_dynamic", &json!({})).unwrap();
        let project_memory = dynamic["sections"]["copie_memory"].as_str().unwrap();
        assert!(project_memory.contains("架构决策"));
        assert!(project_memory.contains("删除文件前先确认"));

        // Personal can see project progress/decisions across projects.
        let hits = handle_rpc(
            &ctx,
            "personal-1",
            "memory_search",
            &json!({"query": "事件总线", "scope": "all"}),
        )
        .unwrap();
        assert!(
            hits["hits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|hit| hit["scope"] == "project:proj-1")
        );

        // Workers cannot write long-term memory.
        ctx.subagents.put(record("w1", "lead-1", "running"));
        let denied = handle_rpc(
            &ctx,
            "w1",
            "memory_save",
            &json!({"text": "worker 不该写"}),
        )
        .unwrap_err();
        assert!(denied.starts_with("E_SCOPE_DENIED"), "{denied}");

        // Compaction summary capture creates candidates; Personal can list/promote via RPC.
        handle_rpc(
            &ctx,
            "lead-1",
            "memory_summary",
            &json!({"summary": "## 待保存事实\n- [lesson] 迁移前先备份"}),
        )
        .unwrap();
        let candidates = handle_rpc(&ctx, "personal-1", "memory_candidates", &json!({})).unwrap();
        let candidate = candidates["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|candidate| candidate["body"] == "迁移前先备份")
            .expect("captured candidate");
        assert_eq!(candidate["origin"], "capture");
        let candidate_id = candidate["candidate_id"].as_str().unwrap();
        let promoted = handle_rpc(
            &ctx,
            "personal-1",
            "memory_promote",
            &json!({"candidate_id": candidate_id, "target": "topics/lessons"}),
        )
        .unwrap();
        assert_eq!(promoted["file"], "topics/lessons.md");

        // Auto recall is injected for a matching prompt without an explicit search.
        let dynamic = handle_rpc(
            &ctx,
            "personal-1",
            "prompt_dynamic",
            &json!({"prompt": "事件总线通信方案怎么定"}),
        )
        .unwrap();
        let recall = dynamic["sections"]["copie_memory_recall"]
            .as_str()
            .unwrap_or("");
        assert!(recall.contains("架构决策"), "{recall}");
        assert!(recall.contains("事件总线"), "{recall}");
        let no_recall = handle_rpc(
            &ctx,
            "personal-1",
            "prompt_dynamic",
            &json!({"prompt": "继续"}),
        )
        .unwrap();
        assert!(no_recall["sections"].get("copie_memory_recall").is_none());

        // Promotion conflicts can be resolved explicitly with resolution=replace.
        let rule_saved = handle_rpc(
            &ctx,
            "lead-1",
            "memory_save",
            &json!({
                "text": "发布前跑单元测试",
                "topic": "lessons",
                "title": "发布规则",
                "tags": ["release"],
                "kind": "rule",
                "promote_hint": true
            }),
        )
        .unwrap();
        let rule_candidate = rule_saved["candidate_id"].as_str().unwrap().to_string();
        let old_rule = handle_rpc(
            &ctx,
            "personal-1",
            "memory_promote",
            &json!({"candidate_id": rule_candidate, "target": "topics/lessons"}),
        )
        .unwrap();
        handle_rpc(
            &ctx,
            "lead-1",
            "memory_save",
            &json!({
                "text": "发布前跑全量测试和 smoke",
                "topic": "lessons",
                "title": "发布规则",
                "tags": ["release"],
                "kind": "rule",
                "promote_hint": true
            }),
        )
        .unwrap();
        let conflict = handle_rpc(
            &ctx,
            "personal-1",
            "memory_promote",
            &json!({"candidate_id": rule_candidate, "target": "topics/lessons"}),
        )
        .unwrap_err();
        assert!(conflict.contains("conflict"), "{conflict}");
        let replaced = handle_rpc(
            &ctx,
            "personal-1",
            "memory_promote",
            &json!({
                "candidate_id": rule_candidate,
                "target": "topics/lessons",
                "resolution": "replace"
            }),
        )
        .unwrap();
        assert_ne!(replaced["entry_id"], old_rule["entry_id"]);

        // Deterministic consolidation is dry-run by default and expires only
        // entries whose expires_at has passed.
        handle_rpc(
            &ctx,
            "personal-1",
            "memory_save",
            &json!({
                "text": "临时发布窗口，过期后不再有效",
                "scope": "global",
                "topic": "temporary",
                "title": "临时发布窗口",
                "expires_at_ms": 1
            }),
        )
        .unwrap();
        let dry = handle_rpc(
            &ctx,
            "personal-1",
            "memory_consolidate",
            &json!({"scope": "global"}),
        )
        .unwrap();
        assert_eq!(dry["dry_run"], true);
        assert!(dry["summary"]["expired_entries"].as_u64().unwrap() >= 1);
        let temporary_file = ctx.memory_store.root().join("topics").join("temporary.md");
        let before_apply = fs::read_to_string(&temporary_file).unwrap();
        assert!(!before_apply.contains("\"expired\""));
        let applied = handle_rpc(
            &ctx,
            "personal-1",
            "memory_consolidate",
            &json!({"scope": "global", "apply": true}),
        )
        .unwrap();
        assert_eq!(applied["applied"], true);
        assert!(applied["summary"]["expired_entries"].as_u64().unwrap() >= 1);
        let after_apply = fs::read_to_string(&temporary_file).unwrap();
        assert!(after_apply.contains("\"expired\""));
        let worker_consolidate =
            handle_rpc(&ctx, "w1", "memory_consolidate", &json!({})).unwrap_err();
        assert!(worker_consolidate.starts_with("E_SCOPE_DENIED"), "{worker_consolidate}");

        // Read-only doctor is exposed to Personal/Project and reports healthy memory.
        let doctor = handle_rpc(
            &ctx,
            "personal-1",
            "memory_doctor",
            &json!({"scope": "all"}),
        )
        .unwrap();
        assert_eq!(doctor["ok"], true);
        let worker_doctor = handle_rpc(&ctx, "w1", "memory_doctor", &json!({})).unwrap_err();
        assert!(worker_doctor.starts_with("E_SCOPE_DENIED"), "{worker_doctor}");

        // Per-turn search budget resets on prompt_dynamic.
        handle_rpc(&ctx, "personal-1", "prompt_dynamic", &json!({})).unwrap();
        for _ in 0..3 {
            handle_rpc(
                &ctx,
                "personal-1",
                "memory_search",
                &json!({"query": "备份", "scope": "global"}),
            )
            .unwrap();
        }
        let limited = handle_rpc(
            &ctx,
            "personal-1",
            "memory_search",
            &json!({"query": "备份", "scope": "global"}),
        )
        .unwrap_err();
        assert!(limited.starts_with("E_BUDGET"), "{limited}");
        handle_rpc(&ctx, "personal-1", "prompt_dynamic", &json!({})).unwrap();
        handle_rpc(
            &ctx,
            "personal-1",
            "memory_search",
            &json!({"query": "备份", "scope": "global"}),
        )
        .unwrap();
    }

    #[test]
    fn coordination_config_parses_and_limits_clamp() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(
            &path,
            "[agents]\ncompact_strategy = \"fresh_window\"\ncoordination = false\nmemory_auto_recall = false\ntask_token_budget = 50000\n",
        )
        .unwrap();
        let config = config_at(&path);
        assert_eq!(config.compact_strategy, "fresh");
        assert!(!config.coordination);
        assert!(!config.memory_auto_recall);
        assert_eq!(config.task_token_budget, 50_000);
        fs::write(&path, "[agents]\ncompact_strategy = \"nonsense\"\n").unwrap();
        let config = config_at(&path);
        assert_eq!(config.compact_strategy, "summary");
        assert!(config.coordination, "coordination defaults on");
    }

    #[test]
    fn memory_auto_recall_can_be_disabled_without_losing_core_memory() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        handle_rpc(
            &ctx,
            "personal-1",
            "memory_save",
            &json!({
                "text": "删除文件前先确认",
                "scope": "global",
                "topic": "rules",
                "title": "删除规则",
                "kind": "rule"
            }),
        )
        .unwrap();
        handle_rpc(
            &ctx,
            "personal-1",
            "memory_save",
            &json!({
                "text": "发布前必须先跑 smoke 测试",
                "scope": "global",
                "topic": "deployment",
                "title": "部署约定",
                "kind": "decision"
            }),
        )
        .unwrap();
        let enabled = prompt_dynamic_with_config(
            &ctx,
            "personal-1",
            &json!({"prompt": "发布前要检查什么？"}),
            &AgentsConfig::default(),
        )
        .unwrap();
        let enabled_core = enabled["sections"]["copie_memory"].as_str().unwrap_or("");
        let enabled_recall = enabled["sections"]["copie_memory_recall"]
            .as_str()
            .unwrap_or("");
        assert!(enabled_core.contains("删除文件前先确认"), "{enabled_core}");
        assert!(!enabled_core.contains("自动召回"), "{enabled_core}");
        assert!(enabled_recall.contains("部署约定"), "{enabled_recall}");

        let disabled = prompt_dynamic_with_config(
            &ctx,
            "personal-1",
            &json!({"prompt": "发布前要检查什么？"}),
            &AgentsConfig {
                memory_auto_recall: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            disabled["sections"].get("copie_memory_recall").is_none(),
            "disabled auto recall must not emit a dynamic recall section"
        );
        let disabled_core = disabled["sections"]["copie_memory"].as_str().unwrap_or("");
        assert!(disabled_core.contains("删除文件前先确认"), "{disabled_core}");
    }

    #[test]
    fn file_check_and_touch_notify_same_project_peers_only() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let root = projects::canonical_root(directory.path());
        ctx.subagents.put(SubagentRecord {
            cwd: Some(root.clone()),
            project_id: Some("proj-1".into()),
            status: "running".into(),
            ..record("w1", "lead-1", "running")
        });
        ctx.subagents.put(SubagentRecord {
            cwd: Some(root),
            project_id: Some("proj-1".into()),
            status: "running".into(),
            ..record("w2", "lead-1", "running")
        });

        let first = handle_rpc(
            &ctx,
            "w2",
            "file_touch",
            &json!({"path": "src/lib.rs", "op": "edit"}),
        )
        .unwrap();
        assert_eq!(first["notified"], 0);

        let checked = handle_rpc(
            &ctx,
            "w1",
            "file_check",
            &json!({"path": "src/lib.rs", "op": "edit"}),
        )
        .unwrap();
        let notice = checked["notice"].as_str().unwrap();
        assert!(notice.contains("label-w2 edited src/lib.rs"), "{notice}");
        assert!(notice.contains("not a lock"), "{notice}");

        let second = handle_rpc(
            &ctx,
            "w1",
            "file_touch",
            &json!({"path": "src/lib.rs", "op": "write"}),
        )
        .unwrap();
        assert_eq!(second["notified"], 1);
        let pending = ctx.subagents.take_pending("w2");
        assert_eq!(pending.len(), 1);
        assert!(pending[0].contains("label-w1 just wrote src/lib.rs"), "{:?}", pending);

        // An unrelated project root never sees the notice.
        let other = directory.path().join("other-project");
        fs::create_dir_all(&other).unwrap();
        ctx.subagents.put(SubagentRecord {
            cwd: Some(projects::canonical_root(&other)),
            status: "running".into(),
            ..record("w3", "lead-2", "running")
        });
        let isolated = handle_rpc(
            &ctx,
            "w3",
            "file_check",
            &json!({"path": "src/lib.rs", "op": "edit"}),
        )
        .unwrap();
        assert!(isolated["notice"].is_null());
    }

    #[test]
    fn write_leases_block_a_second_session_and_refuse_a_stale_write() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let root = projects::canonical_root(directory.path());
        ctx.subagents.put(SubagentRecord {
            cwd: Some(root.clone()),
            project_id: Some("proj-1".into()),
            status: "running".into(),
            ..record("w1", "lead-1", "running")
        });
        ctx.subagents.put(SubagentRecord {
            cwd: Some(root.clone()),
            project_id: Some("proj-1".into()),
            status: "running".into(),
            ..record("w2", "lead-1", "running")
        });

        // w2 reads the file first.
        handle_rpc(&ctx, "w2", "file_seen", &json!({"path": "src/lib.rs"})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));

        // w1 holds the lease while its edit runs.
        let first = handle_rpc(
            &ctx,
            "w1",
            "file_lease",
            &json!({"path": "src/lib.rs", "wait_ms": 0}),
        )
        .unwrap();
        assert_eq!(first["granted"], true);
        assert_eq!(first["stale"], false);
        let lease = first["lease_id"].as_str().unwrap().to_string();

        // w2 waits and times out while w1 holds it.
        let blocked = handle_rpc(
            &ctx,
            "w2",
            "file_lease",
            &json!({"path": "src/lib.rs", "wait_ms": 30}),
        )
        .unwrap();
        assert_eq!(blocked["granted"], false);
        assert_eq!(blocked["timeout"], true);
        assert_eq!(blocked["holder"], "label-w1");
        assert!(blocked["notice"].as_str().unwrap().contains("without the write lease"));

        // w1 finishes its edit, reports it, then releases the lease.
        std::thread::sleep(std::time::Duration::from_millis(5));
        handle_rpc(
            &ctx,
            "w1",
            "file_touch",
            &json!({"path": "src/lib.rs", "op": "edit"}),
        )
        .unwrap();
        handle_rpc(&ctx, "w1", "file_release", &json!({"lease_id": lease})).unwrap();

        // w2 now gets the lease, but the file changed since its read: stale.
        let second = handle_rpc(
            &ctx,
            "w2",
            "file_lease",
            &json!({"path": "src/lib.rs", "wait_ms": 0}),
        )
        .unwrap();
        assert_eq!(second["granted"], true);
        assert_eq!(second["stale"], true);
        let reason = second["reason"].as_str().unwrap();
        assert!(reason.contains("label-w1"), "{reason}");
        assert!(reason.contains("after you last read it"), "{reason}");
        let lease2 = second["lease_id"].as_str().unwrap().to_string();

        // Another session cannot release a lease it does not hold.
        let foreign = handle_rpc(&ctx, "w1", "file_release", &json!({"lease_id": lease2})).unwrap();
        assert_eq!(foreign["released"], false);

        // Reading again clears the staleness once the lease is released.
        handle_rpc(&ctx, "w2", "file_release", &json!({"lease_id": lease2})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        handle_rpc(&ctx, "w2", "file_seen", &json!({"path": "src/lib.rs"})).unwrap();
        let third = handle_rpc(
            &ctx,
            "w2",
            "file_lease",
            &json!({"path": "src/lib.rs", "wait_ms": 0}),
        )
        .unwrap();
        assert_eq!(third["granted"], true);
        assert_eq!(third["stale"], false);
        handle_rpc(
            &ctx,
            "w2",
            "file_release",
            &json!({"lease_id": third["lease_id"].as_str().unwrap()}),
        )
        .unwrap();
    }

    #[test]
    fn parallel_section_lists_peers_and_is_omitted_when_alone() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        let dynamic = handle_rpc(&ctx, "personal-1", "prompt_dynamic", &json!({})).unwrap();
        let parallel = dynamic["sections"]["copie_parallel"].as_str().unwrap();
        assert!(parallel.contains("project-proj-1 (idle)"), "{parallel}");
        assert!(parallel.contains("serialized by a short lease"), "{parallel}");

        // A lone project lead sees no peers (Personal lives in a different root).
        let lone_dir = directory.path().join("lone");
        fs::create_dir_all(&lone_dir).unwrap();
        let lone_ctx = test_context(directory.path());
        let lone_project = projects::ProjectRecord {
            project_id: "proj-2".into(),
            name: "Lone".into(),
            root: projects::canonical_root(&lone_dir),
            agent_session_id: "lead-2".into(),
            ..Default::default()
        };
        lone_ctx.projects.put(lone_project).unwrap();
        lone_ctx
            .subagents
            .put(project_record("lead-2", "personal-1", "proj-2"));
        let dynamic = handle_rpc(&lone_ctx, "lead-2", "prompt_dynamic", &json!({})).unwrap();
        assert!(dynamic["sections"].get("copie_parallel").is_none());
    }

    #[test]
    fn task_tokens_attribute_to_the_active_dispatch_and_feed_the_task_budget() {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, _project) = personal_and_project(directory.path());
        ctx.projects.update("proj-1", |project| {
            project.active_task_id = Some("task-1".into());
        });
        ctx.subagents.put(SubagentRecord {
            project_id: Some("proj-1".into()),
            project_task_id: Some("task-1".into()),
            status: "running".into(),
            ..record("w1", "lead-1", "running")
        });
        record_token_usage(&ctx, "lead-1", 300);
        record_token_usage(&ctx, "w1", 200);
        let day = usage::load_day_at(&ctx.personal_dir, now_ms());
        assert_eq!(day.task_tokens("task-1"), 500);
        assert_eq!(day.project_tokens("proj-1"), 500);
        assert_eq!(resolve_caller(&ctx, "lead-1").task_id.as_deref(), Some("task-1"));
        assert_eq!(resolve_caller(&ctx, "w1").task_id.as_deref(), Some("task-1"));

        let cfg = AgentsConfig {
            task_token_budget: 1000,
            ..AgentsConfig::default()
        };
        let caller = resolve_caller(&ctx, "w1");
        let section = budget_section_with(&ctx, &caller, &cfg).unwrap();
        assert!(section.contains("今日任务 token：500"), "{section}");
        assert!(section.contains("当前任务 500/1000"), "{section}");
        assert!(section.contains("正常"), "{section}");

        // 80% warns, 100% blocks new workers with E_BUDGET.
        record_token_usage(&ctx, "w1", 300);
        let caller = resolve_caller(&ctx, "w1");
        let soft = budget_section_with(&ctx, &caller, &cfg).unwrap();
        assert!(soft.contains("soft 80%"), "{soft}");
        assert!(task_budget_block_reason_with(&ctx, &caller, 1000).is_none());
        record_token_usage(&ctx, "w1", 200);
        let caller = resolve_caller(&ctx, "w1");
        let reason = task_budget_block_reason_with(&ctx, &caller, 1000).unwrap();
        assert!(reason.starts_with("E_BUDGET:"), "{reason}");
        assert!(reason.contains("task-1"), "{reason}");
    }

}
