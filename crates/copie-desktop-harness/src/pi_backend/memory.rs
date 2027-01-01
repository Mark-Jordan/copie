//! Personal Agent long-term memory store (docs/personal-agent-memory.md).
//!
//! Four layers on local Markdown files with per-scope `index.json` caches:
//! L0 session working memory (`active-work.md`/`summary.md`/`compaction-archive`),
//! L1 global core (`MEMORY.md`/`USER.md`/`RULES.md`), L2 topics/playbooks and
//! project memory (`projects/<project_id>/`), L3 daily notes, archives and the
//! promotion candidate queue.
//!
//! The Bridge is the single writer; the caller identity (`role`, `session_id`,
//! `project_id`) is bound by the Bridge and never taken from tool parameters.
//! Project memory is physically bucketed (`projects/<id>/`) and every read,
//! write, injection and search validates the caller's scope. Cross-project
//! reads require a read-only [`MemoryGrant`] resolved by the grants module;
//! writing another project's memory is always denied.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::prompts::AgentRole;

pub const MEMORY_INJECT_BUDGET_PERSONAL_TOKENS: usize = 3500;
pub const MEMORY_INJECT_BUDGET_PROJECT_TOKENS: usize = 1800;
pub const MEMORY_CORE_BUDGET_TOKENS: usize = 1500;
pub const MEMORY_USER_BUDGET_TOKENS: usize = 800;
pub const MEMORY_RULES_BUDGET_TOKENS: usize = 500;
pub const MEMORY_ACTIVE_WORK_BUDGET_TOKENS: usize = 500;
pub const MEMORY_INDEX_HINT_BUDGET_TOKENS: usize = 200;
pub const MEMORY_PROJECT_CORE_BUDGET_TOKENS: usize = 800;
pub const MEMORY_PROJECT_USER_BUDGET_TOKENS: usize = 400;
pub const MEMORY_PROJECT_RULES_BUDGET_TOKENS: usize = 300;
pub const MEMORY_PROJECT_ACTIVE_WORK_BUDGET_TOKENS: usize = 200;
pub const MEMORY_PROJECT_INDEX_HINT_BUDGET_TOKENS: usize = 100;
pub const MEMORY_ENTRY_MAX_CHARS: usize = 400;
pub const MEMORY_SEARCH_DEFAULT_LIMIT: usize = 8;
pub const MEMORY_SEARCH_MAX_LIMIT: usize = 20;
pub const MEMORY_SEARCH_MAX_TOKENS: usize = 1200;
pub const MEMORY_SEARCH_MAX_PER_TURN: usize = 3;
pub const MEMORY_READ_MAX_PER_TURN: usize = 2;
/// Per-turn automatic recall budget (outside the stable core memory section).
pub const MEMORY_RECALL_BUDGET_TOKENS: usize = 320;
pub const MEMORY_RECALL_MAX_HITS: usize = 3;
pub const MEMORY_ARCHIVE_MAX_FILES: usize = 20;
pub const MEMORY_CONSOLIDATE_CANDIDATE_STALE_DAYS: i64 = 60;
pub const MEMORY_CONSOLIDATE_PROBATION_STALE_DAYS: i64 = 90;
pub const MEMORY_ARCHIVE_MESSAGE_MAX_CHARS: usize = 20_000;
pub const MEMORY_READ_MAX_TOKENS: usize = 1500;
pub const MEMORY_SUMMARY_MAX_CHARS: usize = 200;
pub const MEMORY_CANDIDATES_MAX: usize = 100;
pub const MEMORY_TOPICS_MAX: usize = 20;

const TRUNCATED_NOTE: &str = "（已截断，用 memory_search 查看）";

/// Errors returned by memory operations. `code` matches the frozen error codes
/// plus `E_SECRET_REFUSED`/`E_INVALID`/`E_NOT_FOUND`/`E_BUDGET` for memory-only
/// validation failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryError {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<Value>,
}

impl MemoryError {
    pub const SCOPE_DENIED: &'static str = "E_SCOPE_DENIED";
    pub const SCOPE_AUTH_REQUIRED: &'static str = "E_SCOPE_AUTH_REQUIRED";
    pub const SECRET_REFUSED: &'static str = "E_SECRET_REFUSED";
    pub const INVALID: &'static str = "E_INVALID";
    pub const NOT_FOUND: &'static str = "E_NOT_FOUND";
    pub const BUDGET: &'static str = "E_BUDGET";

    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
        }
    }

    pub fn with_hint(mut self, hint: Value) -> Self {
        self.hint = Some(hint);
        self
    }

    pub fn to_json(&self) -> Value {
        let mut payload = json!({"error": self.code, "message": self.message});
        if let Some(hint) = &self.hint {
            if let Some(object) = payload.as_object_mut() {
                if let Some(extra) = hint.as_object() {
                    for (key, value) in extra {
                        object.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        payload
    }
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for MemoryError {}

/// Caller identity bound by the Bridge (never supplied by the model).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryCaller {
    pub role: AgentRole,
    pub session_id: String,
    pub project_id: Option<String>,
}

impl MemoryCaller {
    pub fn personal(session_id: &str) -> Self {
        Self {
            role: AgentRole::Personal,
            session_id: session_id.to_string(),
            project_id: None,
        }
    }

    pub fn project(session_id: &str, project_id: &str) -> Self {
        Self {
            role: AgentRole::Project,
            session_id: session_id.to_string(),
            project_id: Some(project_id.to_string()),
        }
    }

    pub fn worker(session_id: &str) -> Self {
        Self {
            role: AgentRole::Worker,
            session_id: session_id.to_string(),
            project_id: None,
        }
    }
}

/// Memory scope. `global` is user level, `project:<id>` is one project's own
/// subtree, `session:<id>` is a session's working memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryScope {
    Global,
    Project(String),
    Session(String),
}

impl MemoryScope {
    pub fn parse(raw: &str) -> Result<Self, MemoryError> {
        let raw = raw.trim();
        if raw == "global" {
            return Ok(MemoryScope::Global);
        }
        if let Some(id) = raw.strip_prefix("project:") {
            validate_project_id(id)?;
            return Ok(MemoryScope::Project(id.to_string()));
        }
        if let Some(id) = raw.strip_prefix("session:") {
            validate_id(id, "session")?;
            return Ok(MemoryScope::Session(id.to_string()));
        }
        Err(MemoryError::new(
            MemoryError::INVALID,
            format!("unknown memory scope: {raw}"),
        ))
    }

    pub fn key(&self) -> String {
        match self {
            MemoryScope::Global => "global".to_string(),
            MemoryScope::Project(id) => format!("project:{id}"),
            MemoryScope::Session(id) => format!("session:{id}"),
        }
    }
}

/// Read-only cross-project memory access attached to an active execution grant
/// (memory doc 4.5.5). Resolved by the grants module; the store only consumes
/// the narrowed allowlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryGrant {
    pub grant_id: String,
    pub from_project_id: String,
    pub target_project_id: String,
    pub active: bool,
    /// Optional topic allowlist (`topics/<topic>.md`).
    pub topics: Option<Vec<String>>,
    /// Included roots; defaults to `MEMORY.md`, `topics/`, `archive/`.
    pub include: Vec<String>,
    /// Sessions (including compaction archives) are excluded unless explicit.
    pub include_sessions: bool,
    /// Daily notes are excluded unless explicit.
    pub include_daily: bool,
}

impl MemoryGrant {
    pub fn read_only(
        grant_id: &str,
        from_project_id: &str,
        target_project_id: &str,
    ) -> Self {
        Self {
            grant_id: grant_id.to_string(),
            from_project_id: from_project_id.to_string(),
            target_project_id: target_project_id.to_string(),
            active: true,
            topics: None,
            include: vec!["MEMORY.md".into(), "topics/".into(), "archive/".into()],
            include_sessions: false,
            include_daily: false,
        }
    }

    fn allows_file(&self, relative: &str) -> bool {
        let relative = relative.trim_start_matches('/');
        let include = if self.include.is_empty() {
            vec!["MEMORY.md".to_string(), "topics/".to_string(), "archive/".to_string()]
        } else {
            self.include.clone()
        };
        let included = include.iter().any(|entry| {
            if let Some(prefix) = entry.strip_suffix('/') {
                relative.starts_with(&format!("{prefix}/"))
            } else {
                relative == entry
            }
        });
        if !included {
            return false;
        }
        if relative.starts_with("sessions/") && !self.include_sessions {
            return false;
        }
        if relative.starts_with("daily/") && !self.include_daily {
            return false;
        }
        if let Some(topics) = &self.topics {
            if let Some(topic_file) = relative.strip_prefix("topics/") {
                let topic = topic_file.trim_end_matches(".md");
                if !topics.iter().any(|allowed| allowed == topic) {
                    return false;
                }
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct SaveRequest {
    pub text: String,
    pub scope: Option<String>,
    /// Stable upsert key: saving the same key updates the existing entry in place.
    pub key: Option<String>,
    pub topic: Option<String>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub importance: Option<u8>,
    pub pinned: bool,
    pub kind: Option<String>,
    pub promote_hint: bool,
    pub source: Option<String>,
    pub source_project: Option<String>,
    pub confirmed_by: Option<String>,
    pub evidence: Option<String>,
    pub visibility: Option<String>,
    pub expires_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SavedEntry {
    pub id: String,
    pub scope: String,
    pub file: String,
    pub heading: String,
    pub candidate_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateRequest {
    pub id: String,
    pub text: Option<String>,
    pub title: Option<String>,
    pub pinned: Option<bool>,
    pub importance: Option<u8>,
    pub tags: Option<Vec<String>>,
    pub status: Option<String>,
    pub expires_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct SearchRequest {
    pub query: String,
    pub scope: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<usize>,
    pub grant: Option<MemoryGrant>,
    /// Optional point-in-time query (ms since epoch) including superseded history.
    pub as_of_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub id: String,
    pub scope: String,
    pub project_id: Option<String>,
    pub kind: String,
    pub file: String,
    pub heading: String,
    pub line: usize,
    pub summary: String,
    pub tags: Vec<String>,
    pub importance: u8,
    pub pinned: bool,
    pub status: String,
    pub score: f64,
}

#[derive(Clone, Debug, Default)]
pub struct ReadRequest {
    pub file: String,
    pub heading: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    pub grant: Option<MemoryGrant>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReadResult {
    pub file: String,
    pub heading: Option<String>,
    pub text: String,
    pub tokens: usize,
    pub truncated: bool,
    pub next_offset: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TopicRef {
    pub scope: String,
    pub path: String,
    pub heading: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CandidateSource {
    pub scope: String,
    pub entry_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub quote: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PromotionCandidate {
    pub candidate_id: String,
    pub kind: String,
    /// `promotion` for explicit promote hints; `capture` for deterministic
    /// compaction-summary capture.
    #[serde(default = "default_candidate_origin")]
    pub origin: String,
    #[serde(default)]
    pub target_scope: String,
    pub normalized_key: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source_projects: Vec<String>,
    #[serde(default)]
    pub source_entries: Vec<CandidateSource>,
    pub trigger: String,
    #[serde(default)]
    pub recurrence_count: u32,
    #[serde(default)]
    pub distinct_projects_count: u32,
    pub confidence: f64,
    pub risk: String,
    pub status: String,
    #[serde(default)]
    pub conflict_with: Vec<String>,
    #[serde(default)]
    pub promoted_entry_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub reviewed_by: Option<String>,
    #[serde(default)]
    pub reviewed_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct PromoteRequest {
    pub candidate_id: String,
    pub target: Option<String>,
    pub edits: Option<Value>,
    /// Conflict resolution: `replace` supersedes the existing global entry
    /// instead of failing with a conflict.
    pub resolution: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PromotedEntry {
    pub entry_id: String,
    pub file: String,
    pub heading: String,
    pub candidate_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct EntryMeta {
    #[serde(default)]
    id: String,
    #[serde(default)]
    normalized_key: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "default_importance")]
    importance: u8,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    source_session: Option<String>,
    #[serde(default)]
    source_project: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    expires_at_ms: Option<i64>,
    #[serde(default)]
    created_at_ms: i64,
    #[serde(default)]
    updated_at_ms: i64,
    #[serde(default)]
    promoted_to_global: Option<String>,
    #[serde(default)]
    neg_streak: u32,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    evidence: Option<String>,
    #[serde(default)]
    confirmed_by: Option<String>,
    #[serde(default)]
    source_projects: Vec<String>,
    /// Supersede chain: replacing an entry keeps the old section as history.
    #[serde(default)]
    supersedes: Option<String>,
    #[serde(default)]
    superseded_by: Option<String>,
    #[serde(default)]
    valid_from_ms: Option<i64>,
    #[serde(default)]
    valid_to_ms: Option<i64>,
}

fn default_importance() -> u8 {
    2
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexEntry {
    id: String,
    scope: String,
    #[serde(default)]
    normalized_key: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    kind: String,
    file: String,
    heading: String,
    line: usize,
    summary: String,
    #[serde(default)]
    tags: Vec<String>,
    importance: u8,
    pinned: bool,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    source_project: Option<String>,
    #[serde(default)]
    source_session: Option<String>,
    #[serde(default)]
    updated_at_ms: i64,
    #[serde(default)]
    last_used_at_ms: Option<i64>,
    #[serde(default)]
    use_count: u32,
    #[serde(default)]
    status: String,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    expires_at_ms: Option<i64>,
    #[serde(default)]
    created_at_ms: i64,
    #[serde(default)]
    neg_streak: u32,
    #[serde(default)]
    supersedes: Option<String>,
    #[serde(default)]
    superseded_by: Option<String>,
    #[serde(default)]
    valid_from_ms: Option<i64>,
    #[serde(default)]
    valid_to_ms: Option<i64>,
    /// Derived, rebuildable retrieval terms (no LLM/embedding required).
    #[serde(default)]
    keywords: Vec<String>,
}

impl IndexEntry {
    fn active(&self, now_ms: i64) -> bool {
        let status = self.status.as_str();
        if status == "deprecated" || status == "superseded" || status == "removed" || status == "expired" {
            return false;
        }
        if let Some(expires) = self.expires_at_ms {
            if expires > 0 && expires < now_ms {
                return false;
            }
        }
        if self.valid_from_ms.is_some_and(|from| from > now_ms) {
            return false;
        }
        if self.valid_to_ms.is_some_and(|to| to > 0 && to < now_ms) {
            return false;
        }
        true
    }

    /// Point-in-time validity used by `memory_search(as_of_ms)`.
    fn active_at(&self, at_ms: i64) -> bool {
        let status = self.status.as_str();
        if status == "deprecated" || status == "removed" {
            return false;
        }
        if self.created_at_ms > 0 && self.created_at_ms > at_ms {
            return false;
        }
        if let Some(from) = self.valid_from_ms {
            if from > at_ms {
                return false;
            }
        }
        if let Some(to) = self.valid_to_ms {
            if to > 0 && at_ms >= to {
                return false;
            }
        }
        if let Some(expires) = self.expires_at_ms {
            if expires > 0 && expires < at_ms {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ScopeIndex {
    version: u32,
    #[serde(default)]
    files: std::collections::BTreeMap<String, i64>,
    #[serde(default)]
    entries: Vec<IndexEntry>,
}

/// Per-turn memory tool counters reset by `prompt_dynamic` before each turn.
#[derive(Clone, Debug, Default)]
pub struct TurnUsage {
    pub search: u32,
    pub read: u32,
}

fn default_candidate_origin() -> String {
    "promotion".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CandidateStore {
    version: u32,
    #[serde(default)]
    candidates: Vec<PromotionCandidate>,
}

struct Section {
    heading: String,
    line: usize,
    meta: Option<EntryMeta>,
    body: String,
}

/// File-backed memory store rooted at `~/.copie/memory`.
#[derive(Clone, Debug)]
pub struct MemoryStore {
    root: PathBuf,
}

impl MemoryStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `~/.copie/memory` (or `$XDG_STATE_HOME/copie/memory`, or
    /// `$COPIE_MEMORY_DIR` override for tests/tools).
    pub fn default_root() -> PathBuf {
        if let Some(dir) = std::env::var_os("COPIE_MEMORY_DIR").filter(|value| !value.is_empty()) {
            return PathBuf::from(dir);
        }
        if let Some(base) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
            return PathBuf::from(base).join("copie").join("memory");
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        match home {
            Some(home) => home.join(".copie").join("memory"),
            None => std::env::temp_dir().join("copie").join("memory"),
        }
    }

    pub fn at_default() -> Self {
        Self::new(Self::default_root())
    }

    // ---- scope helpers -------------------------------------------------

    fn global_dir(&self) -> PathBuf {
        self.root.clone()
    }

    fn project_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("projects").join(project_id)
    }

    fn session_dir(&self, caller: &MemoryCaller) -> Result<PathBuf, MemoryError> {
        validate_id(&caller.session_id, "session")?;
        match caller.role {
            AgentRole::Personal => Ok(self.root.join("sessions").join(&caller.session_id)),
            AgentRole::Project => {
                let project_id = self.require_project(caller)?;
                Ok(self
                    .project_dir(&project_id)
                    .join("sessions")
                    .join(&caller.session_id))
            }
            AgentRole::Worker => Err(worker_denied()),
        }
    }

    fn scope_dir(&self, scope: &MemoryScope, caller: &MemoryCaller) -> Result<PathBuf, MemoryError> {
        match scope {
            MemoryScope::Global => Ok(self.global_dir()),
            MemoryScope::Project(id) => Ok(self.project_dir(id)),
            MemoryScope::Session(id) => {
                if id != &caller.session_id {
                    return Err(MemoryError::new(
                        MemoryError::SCOPE_DENIED,
                        "session memory is only readable by its own session",
                    ));
                }
                self.session_dir(caller)
            }
        }
    }

    fn require_project(&self, caller: &MemoryCaller) -> Result<String, MemoryError> {
        let Some(project_id) = caller.project_id.clone() else {
            return Err(MemoryError::new(
                MemoryError::SCOPE_DENIED,
                "project scope requires a project_id bound to this session",
            ));
        };
        validate_project_id(&project_id)?;
        Ok(project_id)
    }

    fn write_scope(
        &self,
        caller: &MemoryCaller,
        requested: Option<&str>,
    ) -> Result<MemoryScope, MemoryError> {
        match caller.role {
            AgentRole::Worker => Err(worker_denied()),
            AgentRole::Personal => match requested.map(str::trim) {
                None | Some("") | Some("global") => Ok(MemoryScope::Global),
                Some(value) => {
                    let scope = MemoryScope::parse(value)?;
                    match &scope {
                        MemoryScope::Session(id) if id != &caller.session_id => Err(MemoryError::new(
                            MemoryError::SCOPE_DENIED,
                            "Personal may only write its own session memory",
                        )),
                        _ => Ok(scope),
                    }
                }
            },
            AgentRole::Project => {
                let own = self.require_project(caller)?;
                match requested.map(str::trim) {
                    None | Some("") => Ok(MemoryScope::Project(own)),
                    Some("global") => Err(MemoryError::new(
                        MemoryError::SCOPE_DENIED,
                        "project sessions cannot write global memory; propose a promotion candidate instead",
                    )),
                    Some(value) => {
                        let scope = MemoryScope::parse(value)?;
                        match &scope {
                            MemoryScope::Project(id) if id == &own => Ok(scope),
                            MemoryScope::Project(_) => Err(MemoryError::new(
                                MemoryError::SCOPE_DENIED,
                                "project sessions can only write their own project memory",
                            )),
                            MemoryScope::Global => Err(MemoryError::new(
                                MemoryError::SCOPE_DENIED,
                                "project sessions cannot write global memory",
                            )),
                            MemoryScope::Session(id) if id == &caller.session_id => Ok(scope),
                            MemoryScope::Session(_) => Err(MemoryError::new(
                                MemoryError::SCOPE_DENIED,
                                "project sessions can only write their own session memory",
                            )),
                        }
                    }
                }
            }
        }
    }

    // ---- save / update / forget ---------------------------------------

    pub fn save(
        &self,
        caller: &MemoryCaller,
        request: SaveRequest,
    ) -> Result<SavedEntry, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let text = request.text.trim().to_string();
        if text.is_empty() {
            return Err(MemoryError::new(MemoryError::INVALID, "memory text is empty"));
        }
        if text.chars().count() > MEMORY_ENTRY_MAX_CHARS {
            return Err(MemoryError::new(
                MemoryError::INVALID,
                format!("memory entry must be ≤{MEMORY_ENTRY_MAX_CHARS} characters"),
            ));
        }
        if looks_like_secret(&text) || request.title.as_deref().is_some_and(looks_like_secret) {
            return Err(MemoryError::new(
                MemoryError::SECRET_REFUSED,
                "secrets/credentials are not written to memory",
            ));
        }
        if contains_unsafe_control(&text)
            || request.title.as_deref().is_some_and(contains_unsafe_control)
        {
            return Err(MemoryError::new(
                MemoryError::INVALID,
                "memory text must not contain control or bidirectional formatting characters",
            ));
        }
        let scope = self.write_scope(caller, request.scope.as_deref())?;
        let scope_key = scope.key();
        let scope_dir = self.scope_dir(&scope, caller)?;
        let now = now_ms();
        let kind = request
            .kind
            .clone()
            .map(|value| sanitize_kind(&value))
            .unwrap_or_else(|| "note".to_string());
        let heading = request
            .title
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| default_title(&text));
        let heading = single_line(&heading);
        let tags = normalize_tags(&request.tags);
        let topic = request
            .topic
            .as_deref()
            .map(sanitize_slug)
            .unwrap_or_else(|| "general".to_string());
        let normalized_key = request
            .key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(sanitize_explicit_key)
            .unwrap_or_else(|| normalize_entry_key(&kind, &heading, &tags));
        let confirmed_user = request
            .confirmed_by
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("user") || value.contains("用户"));
        let initial_confidence = if confirmed_user {
            Some(0.9)
        } else {
            match caller.role {
                AgentRole::Personal => Some(0.7),
                AgentRole::Project => Some(0.6),
                AgentRole::Worker => None,
            }
        };
        let global_scope = matches!(scope, MemoryScope::Global);
        let (relative_file, base_file, pinned) = if topic == "daily" {
            let file = format!("daily/{}.md", today_string());
            (file.clone(), file, false)
        } else if global_scope
            && (topic == "user" || (kind == "preference" && confirmed_user))
        {
            ("USER.md".to_string(), "USER.md".to_string(), false)
        } else if global_scope
            && (topic == "rules" || (kind == "rule" && confirmed_user))
        {
            ("RULES.md".to_string(), "RULES.md".to_string(), false)
        } else if !matches!(scope, MemoryScope::Session(_))
            && (request.pinned || topic == "memory" || topic == "core")
        {
            ("MEMORY.md".to_string(), "MEMORY.md".to_string(), true)
        } else {
            let file = format!("topics/{topic}.md");
            (file.clone(), file, false)
        };
        let file_path = scope_dir.join(&base_file);
        let scope_meta = ScopeMeta {
            scope: scope_key.clone(),
            project_id: match &scope {
                MemoryScope::Project(id) => Some(id.clone()),
                _ => None,
            },
        };
        // Same-key upsert: identical content updates metadata in place; changed
        // content creates a new entry and marks the old one `superseded` with a
        // validity window so history is never silently overwritten.
        // A key that moved to another topic/file also supersedes the old file.
        let mut supersedes_override: Option<String> = None;
        if let Ok(scope_index) = self.load_index(&scope_dir, &scope_meta) {
            if let Some(entry) = scope_index.entries.iter().find(|entry| {
                entry.normalized_key.as_deref() == Some(normalized_key.as_str())
                    && entry.active(now)
                    && entry.file != relative_file
            }) {
                let old_path = scope_dir.join(&entry.file);
                if let Ok(old_text) = fs::read_to_string(&old_path) {
                    let mut old_sections = parse_sections(&old_text);
                    if let Some(old_section) = old_sections.iter_mut().find(|section| {
                        section
                            .meta
                            .as_ref()
                            .is_some_and(|meta| meta.id == entry.id)
                    }) {
                        let replacement_id = new_entry_id(&scope_key, &text, now);
                        if let Some(meta) = old_section.meta.as_mut() {
                            meta.status = "superseded".to_string();
                            meta.superseded_by = Some(replacement_id);
                            meta.valid_to_ms = Some(now);
                            meta.updated_at_ms = now;
                        }
                        write_sections(&old_path, &old_sections)?;
                        supersedes_override = Some(entry.id.clone());
                    }
                }
            }
        }
        let existing_sections = if file_path.exists() {
            parse_sections(&fs::read_to_string(&file_path).unwrap_or_default())
        } else {
            Vec::new()
        };
        let body = sanitize_body(&text);
        if let Some(index) = existing_sections.iter().position(|section| {
            section.meta.as_ref().is_some_and(|meta| {
                meta.normalized_key.as_deref() == Some(normalized_key.as_str())
                    && !matches!(
                        meta.status.as_str(),
                        "deprecated" | "superseded" | "removed" | "expired"
                    )
            })
        }) {
            let mut sections = existing_sections;
            let section = &mut sections[index];
            let old_meta = section.meta.clone().expect("matched on meta");
            let id = old_meta.id.clone();
            let content_same = section.body.trim() == body.trim() && section.heading == heading;
            if content_same {
                let meta = section.meta.as_mut().expect("matched on meta");
                meta.kind = kind.clone();
                meta.tags = tags.clone();
                meta.importance = request
                    .importance
                    .unwrap_or(meta.importance)
                    .clamp(1, 3);
                meta.pinned = meta.pinned || pinned;
                meta.source_session = request
                    .source
                    .clone()
                    .or_else(|| Some(caller.session_id.clone()));
                if request.source_project.is_some() {
                    meta.source_project = request.source_project.clone();
                }
                meta.status = "active".to_string();
                meta.updated_at_ms = now;
                if request.expires_at_ms.is_some() {
                    meta.expires_at_ms = request.expires_at_ms;
                }
                if request.evidence.is_some() {
                    meta.evidence = request.evidence.clone();
                }
                if request.confirmed_by.is_some() {
                    meta.confirmed_by = request.confirmed_by.clone();
                }
                if request.visibility.is_some() {
                    meta.visibility = request.visibility.clone();
                }
                if confirmed_user {
                    meta.confidence = Some(meta.confidence.unwrap_or(0.5).max(0.9));
                } else if meta.confidence.is_none() {
                    meta.confidence = initial_confidence;
                }
                write_sections(&file_path, &sections)?;
            } else {
                let new_id = new_entry_id(&scope_key, &text, now);
                {
                    let meta = section.meta.as_mut().expect("matched on meta");
                    meta.status = "superseded".to_string();
                    meta.superseded_by = Some(new_id.clone());
                    meta.valid_to_ms = Some(now);
                    meta.updated_at_ms = now;
                }
                write_sections(&file_path, &sections)?;
                let meta = EntryMeta {
                    id: new_id.clone(),
                    normalized_key: Some(normalized_key),
                    kind: kind.clone(),
                    tags: tags.clone(),
                    importance: request.importance.unwrap_or(2).clamp(1, 3),
                    pinned,
                    source_session: request
                        .source
                        .clone()
                        .or_else(|| Some(caller.session_id.clone())),
                    source_project: request.source_project.clone(),
                    status: "active".to_string(),
                    confidence: old_meta.confidence.or(initial_confidence),
                    expires_at_ms: request.expires_at_ms,
                    created_at_ms: now,
                    updated_at_ms: now,
                    promoted_to_global: None,
                    neg_streak: 0,
                    visibility: request.visibility.clone().or(old_meta.visibility),
                    evidence: request.evidence.clone(),
                    confirmed_by: request.confirmed_by.clone(),
                    source_projects: old_meta.source_projects.clone(),
                    supersedes: Some(id),
                    superseded_by: None,
                    valid_from_ms: Some(now),
                    valid_to_ms: None,
                };
                append_section(&file_path, &heading, &meta, &body)?;
                // Return the new entry id and metadata; candidate hook below.
                self.rebuild_index(&scope_dir, &scope_meta)?;
                let candidate_id = if request.promote_hint
                    && matches!(scope, MemoryScope::Project(_))
                    && matches!(kind.as_str(), "lesson" | "pattern" | "rule")
                {
                    let project_id = match &scope {
                        MemoryScope::Project(id) => id.clone(),
                        _ => String::new(),
                    };
                    Some(self.create_candidate(
                        &project_id,
                        &new_id,
                        &caller.session_id,
                        &kind,
                        &heading,
                        &text,
                        &tags,
                        "memory_save_hint",
                    )?)
                } else {
                    None
                };
                return Ok(SavedEntry {
                    id: new_id,
                    scope: scope_key,
                    file: relative_file,
                    heading,
                    candidate_id,
                });
            }
            self.rebuild_index(&scope_dir, &scope_meta)?;
            let candidate_id = if request.promote_hint
                && matches!(scope, MemoryScope::Project(_))
                && matches!(kind.as_str(), "lesson" | "pattern" | "rule")
            {
                let project_id = match &scope {
                    MemoryScope::Project(id) => id.clone(),
                    _ => String::new(),
                };
                Some(self.create_candidate(
                    &project_id,
                    &id,
                    &caller.session_id,
                    &kind,
                    &heading,
                    &text,
                    &tags,
                    "memory_save_hint",
                )?)
            } else {
                None
            };
            return Ok(SavedEntry {
                id,
                scope: scope_key,
                file: relative_file,
                heading,
                candidate_id,
            });
        }
        let id = new_entry_id(&scope_key, &text, now);
        let meta = EntryMeta {
            id: id.clone(),
            normalized_key: Some(normalized_key),
            kind: kind.clone(),
            tags: tags.clone(),
            importance: request.importance.unwrap_or(2).clamp(1, 3),
            pinned,
            source_session: request
                .source
                .clone()
                .or_else(|| Some(caller.session_id.clone())),
            source_project: request.source_project.clone(),
            status: "active".to_string(),
            confidence: initial_confidence,
            expires_at_ms: request.expires_at_ms,
            created_at_ms: now,
            updated_at_ms: now,
            promoted_to_global: None,
            neg_streak: 0,
            visibility: request.visibility.clone(),
            evidence: request.evidence.clone(),
            confirmed_by: request.confirmed_by.clone(),
            source_projects: Vec::new(),
            supersedes: supersedes_override,
            superseded_by: None,
            valid_from_ms: Some(now),
            valid_to_ms: None,
        };
        let body = sanitize_body(&text);
        append_section(&file_path, &heading, &meta, &body)?;
        self.rebuild_index(&scope_dir, &scope_meta)?;

        let candidate_id = if request.promote_hint
            && matches!(scope, MemoryScope::Project(_))
            && matches!(kind.as_str(), "lesson" | "pattern" | "rule")
        {
            let project_id = match &scope {
                MemoryScope::Project(id) => id.clone(),
                _ => String::new(),
            };
            Some(self.create_candidate(
                &project_id,
                &id,
                &caller.session_id,
                &kind,
                &heading,
                &text,
                &tags,
                "memory_save_hint",
            )?)
        } else {
            None
        };
        Ok(SavedEntry {
            id,
            scope: scope_key,
            file: relative_file,
            heading,
            candidate_id,
        })
    }

    pub fn update(&self, caller: &MemoryCaller, request: UpdateRequest) -> Result<(), MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        if request.id.trim().is_empty() {
            return Err(MemoryError::new(MemoryError::INVALID, "entry id is required"));
        }
        if let Some(text) = &request.text {
            if text.trim().is_empty() {
                return Err(MemoryError::new(MemoryError::INVALID, "memory text is empty"));
            }
            if text.chars().count() > MEMORY_ENTRY_MAX_CHARS {
                return Err(MemoryError::new(
                    MemoryError::INVALID,
                    format!("memory entry must be ≤{MEMORY_ENTRY_MAX_CHARS} characters"),
                ));
            }
            if looks_like_secret(text) {
                return Err(MemoryError::new(
                    MemoryError::SECRET_REFUSED,
                    "secrets/credentials are not written to memory",
                ));
            }
            if contains_unsafe_control(text)
                || request.title.as_deref().is_some_and(contains_unsafe_control)
            {
                return Err(MemoryError::new(
                    MemoryError::INVALID,
                    "memory text must not contain control or bidirectional formatting characters",
                ));
            }
        }
        let location = self.locate_writable_entry(caller, &request.id)?;
        let sections = parse_sections(&fs::read_to_string(&location.path).unwrap_or_default());
        let mut sections = sections;
        let Some(section) = sections
            .iter_mut()
            .find(|section| section.meta.as_ref().is_some_and(|meta| meta.id == request.id))
        else {
            return Err(not_found(&request.id));
        };
        let meta = section.meta.as_mut().expect("matched on meta id");
        if let Some(title) = &request.title {
            section.heading = single_line(title);
        }
        if let Some(text) = &request.text {
            section.body = sanitize_body(text.trim());
            meta.updated_at_ms = now_ms();
        }
        if let Some(pinned) = request.pinned {
            meta.pinned = pinned;
        }
        if let Some(importance) = request.importance {
            meta.importance = importance.clamp(1, 3);
        }
        if let Some(tags) = &request.tags {
            meta.tags = normalize_tags(tags);
        }
        if let Some(status) = &request.status {
            meta.status = status.clone();
        }
        if let Some(expires) = request.expires_at_ms {
            // 0 clears an expiry so an expired entry can be restored.
            meta.expires_at_ms = (expires > 0).then_some(expires);
        }
        meta.updated_at_ms = now_ms();
        write_sections(&location.path, &sections)?;
        self.rebuild_index(&location.dir, &location.meta)?;
        Ok(())
    }

    pub fn forget(&self, caller: &MemoryCaller, id: &str) -> Result<(), MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        if id.trim().is_empty() {
            return Err(MemoryError::new(MemoryError::INVALID, "entry id is required"));
        }
        let location = self.locate_writable_entry(caller, id)?;
        let mut sections = parse_sections(&fs::read_to_string(&location.path).unwrap_or_default());
        let before = sections.len();
        sections.retain(|section| {
            !section
                .meta
                .as_ref()
                .is_some_and(|meta| meta.id == id)
        });
        if sections.len() == before {
            return Err(not_found(id));
        }
        write_sections(&location.path, &sections)?;
        self.rebuild_index(&location.dir, &location.meta)?;
        Ok(())
    }

    // ---- search / read / topics ---------------------------------------

    pub fn search(
        &self,
        caller: &MemoryCaller,
        request: SearchRequest,
    ) -> Result<Vec<SearchHit>, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let limit = request
            .limit
            .unwrap_or(MEMORY_SEARCH_DEFAULT_LIMIT)
            .clamp(1, MEMORY_SEARCH_MAX_LIMIT);
        let requested = request.scope.as_deref().map(str::trim).filter(|v| !v.is_empty());
        let now = now_ms();
        let as_of = request.as_of_ms;
        let reference_time = as_of.unwrap_or(now);
        let query = request.query.trim().to_lowercase();
        let terms = query_terms(&query);

        // Archive search is scoped to the caller's own compaction archive.
        if requested == Some("archive") {
            return self.search_archive(caller, &query, limit);
        }

        let mut hits: Vec<SearchHit> = Vec::new();
        let mut collect = |scope: MemoryScope,
                           grant: Option<&MemoryGrant>|
         -> Result<(), MemoryError> {
            let dir = self.scope_dir(&scope, caller)?;
            let meta = ScopeMeta {
                scope: scope.key(),
                project_id: match &scope {
                    MemoryScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
            };
            let index = self.load_index(&dir, &meta)?;
            for entry in index.entries {
                let is_active = if as_of.is_some() {
                    entry.active_at(reference_time)
                } else {
                    entry.active(now)
                };
                if !is_active {
                    continue;
                }
                if let Some(kind) = &request.kind {
                    if &entry.kind != kind {
                        continue;
                    }
                }
                if let Some(grant) = grant {
                    if !grant.allows_file(&entry.file) {
                        continue;
                    }
                }
                let Some(score) = score_entry(&entry, &query, &terms, reference_time) else {
                    continue;
                };
                hits.push(SearchHit {
                    id: entry.id,
                    scope: entry.scope,
                    project_id: entry.project_id,
                    kind: entry.kind,
                    file: entry.file,
                    heading: entry.heading,
                    line: entry.line,
                    summary: truncate_chars(&entry.summary, MEMORY_SUMMARY_MAX_CHARS),
                    tags: entry.tags,
                    importance: entry.importance,
                    pinned: entry.pinned,
                    status: entry.status,
                    score,
                });
            }
            Ok(())
        };

        match caller.role {
            AgentRole::Personal => match requested {
                None | Some("global") => collect(MemoryScope::Global, None)?,
                Some("all") => {
                    collect(MemoryScope::Global, None)?;
                    for project_id in self.list_project_dirs()? {
                        collect(MemoryScope::Project(project_id), None)?;
                    }
                }
                Some(value) => {
                    let scope = MemoryScope::parse(value)?;
                    collect(scope, None)?;
                }
            },
            AgentRole::Project => {
                let own = self.require_project(caller)?;
                match requested {
                    None => collect(MemoryScope::Project(own), None)?,
                    Some("global") => collect(MemoryScope::Global, None)?,
                    Some("all") => {
                        return Err(MemoryError::new(
                            MemoryError::SCOPE_DENIED,
                            "project sessions cannot search all projects",
                        ));
                    }
                    Some(value) => {
                        let scope = MemoryScope::parse(value)?;
                        match &scope {
                            MemoryScope::Project(id) if id == &own => {
                                collect(scope, None)?
                            }
                            MemoryScope::Project(id) => {
                                let grant = self.require_grant(
                                    caller,
                                    &own,
                                    id,
                                    request.grant.as_ref(),
                                    None,
                                )?;
                                collect(scope, Some(&grant))?;
                            }
                            MemoryScope::Global => collect(MemoryScope::Global, None)?,
                            MemoryScope::Session(id) if id == &caller.session_id => {
                                collect(scope, None)?
                            }
                            MemoryScope::Session(_) => {
                                return Err(MemoryError::new(
                                    MemoryError::SCOPE_DENIED,
                                    "project sessions cannot read another session's memory",
                                ));
                            }
                        }
                    }
                }
            }
            AgentRole::Worker => return Err(worker_denied()),
        }

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.importance.cmp(&a.importance))
                .then_with(|| a.id.cmp(&b.id))
        });
        hits.truncate(limit);
        // Cap total search payload tokens so a single query cannot flood context.
        let mut kept = Vec::new();
        let mut tokens = 0usize;
        for hit in hits {
            let cost = estimate_tokens_line(&hit.summary)
                + estimate_tokens_line(&hit.heading)
                + 8;
            if !kept.is_empty() && tokens + cost > MEMORY_SEARCH_MAX_TOKENS {
                break;
            }
            tokens += cost;
            kept.push(hit);
        }
        for hit in &kept {
            if let Ok(scope) = MemoryScope::parse(&hit.scope) {
                let _ = self.touch_usage(caller, &scope, &hit.id);
            }
        }
        Ok(kept)
    }

    fn touch_usage(
        &self,
        caller: &MemoryCaller,
        scope: &MemoryScope,
        entry_id: &str,
    ) -> Result<(), MemoryError> {
        let dir = self.scope_dir(scope, caller)?;
        let meta = ScopeMeta {
            scope: scope.key(),
            project_id: match scope {
                MemoryScope::Project(id) => Some(id.clone()),
                _ => None,
            },
        };
        let mut index = self.load_index(&dir, &meta)?;
        let now = now_ms();
        let mut changed = false;
        for entry in &mut index.entries {
            if entry.id == entry_id {
                entry.use_count = entry.use_count.saturating_add(1);
                entry.last_used_at_ms = Some(now);
                changed = true;
                break;
            }
        }
        if changed {
            let serialized = serde_json::to_vec_pretty(&index)
                .unwrap_or_else(|_| b"{}".to_vec());
            atomic_write(&dir.join("index.json"), &serialized)?;
        }
        Ok(())
    }

    fn search_archive(
        &self,
        caller: &MemoryCaller,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, MemoryError> {
        let session_dir = self.session_dir(caller)?;
        let archive_dir = session_dir.join("compaction-archive");
        let Ok(entries) = fs::read_dir(&archive_dir) else {
            return Ok(Vec::new());
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("md"))
            .collect();
        files.sort();
        let mut hits = Vec::new();
        for path in files.into_iter().take(50) {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                if query.is_empty() || line.to_lowercase().contains(query) {
                    hits.push(SearchHit {
                        id: format!(
                            "ar-{}",
                            &hash_text(&format!("{}:{}", path.display(), index + 1))[..8]
                        ),
                        scope: "archive".to_string(),
                        project_id: caller.project_id.clone(),
                        kind: "archive".to_string(),
                        file: path
                            .strip_prefix(&self.root)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .replace('\\', "/"),
                        heading: path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        line: index + 1,
                        summary: truncate_chars(line.trim(), MEMORY_SUMMARY_MAX_CHARS),
                        tags: Vec::new(),
                        importance: 1,
                        pinned: false,
                        status: "active".to_string(),
                        score: 1.0,
                    });
                    if hits.len() >= limit {
                        return Ok(hits);
                    }
                }
            }
        }
        Ok(hits)
    }

    pub fn read(&self, caller: &MemoryCaller, request: ReadRequest) -> Result<ReadResult, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let relative = normalize_read_path(&request.file)?;
        let (scope, relative) = self.resolve_read_path(caller, &relative, request.grant.as_ref())?;
        let base = self.scope_dir(&scope, caller)?;
        let path = self.checked_join(&base, &relative)?;
        let Ok(text) = fs::read_to_string(&path) else {
            return Err(MemoryError::new(
                MemoryError::NOT_FOUND,
                format!("memory file not found: {relative}"),
            ));
        };
        let mut lines: Vec<&str> = text.lines().collect();
        let mut heading = None;
        if let Some(requested_heading) = request.heading.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            let sections = parse_sections(&text);
            let Some(section) = sections
                .iter()
                .find(|section| section.heading.eq_ignore_ascii_case(requested_heading))
            else {
                return Err(MemoryError::new(
                    MemoryError::NOT_FOUND,
                    format!("heading not found in {relative}: {requested_heading}"),
                ));
            };
            let end = sections
                .iter()
                .filter(|candidate| candidate.line > section.line)
                .map(|candidate| candidate.line)
                .min()
                .unwrap_or(lines.len() + 1);
            lines = text
                .lines()
                .skip(section.line.saturating_sub(1))
                .take(end.saturating_sub(section.line))
                .collect();
            heading = Some(section.heading.clone());
        }
        let offset = request.offset.unwrap_or(0).min(lines.len());
        let budget = MEMORY_READ_MAX_TOKENS.min(
            request
                .limit
                .unwrap_or(MEMORY_READ_MAX_TOKENS)
                .max(1),
        );
        let mut selected: Vec<&str> = Vec::new();
        let mut tokens = 0usize;
        let mut truncated = false;
        for line in lines.iter().skip(offset) {
            let cost = estimate_tokens_line(line);
            if tokens + cost > budget && !selected.is_empty() {
                truncated = true;
                break;
            }
            tokens += cost;
            selected.push(line);
        }
        let next_offset = if truncated {
            Some(offset + selected.len())
        } else {
            None
        };
        let mut output = selected.join("\n");
        if truncated {
            output.push_str("\n…（已截断，可用 offset 继续读取）");
        }
        Ok(ReadResult {
            file: relative,
            heading,
            text: output,
            tokens,
            truncated,
            next_offset,
        })
    }

    pub fn topics(
        &self,
        caller: &MemoryCaller,
        scope: Option<&str>,
    ) -> Result<Vec<TopicRef>, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let scopes = self.search_scopes(caller, scope)?;
        let mut topics = Vec::new();
        for scope in scopes {
            let dir = self.scope_dir(&scope, caller)?;
            let meta = ScopeMeta {
                scope: scope.key(),
                project_id: match &scope {
                    MemoryScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
            };
            let index = self.load_index(&dir, &meta)?;
            for entry in index.entries {
                if topics.len() >= MEMORY_TOPICS_MAX {
                    break;
                }
                if entry.kind == "summary" || entry.file.starts_with("sessions/") {
                    continue;
                }
                topics.push(TopicRef {
                    scope: entry.scope.clone(),
                    path: entry.file.clone(),
                    heading: entry.heading.clone(),
                });
            }
        }
        topics.truncate(MEMORY_TOPICS_MAX);
        Ok(topics)
    }

    /// Read-only diagnostics (borrowed from ECC/tigerless doctor): finds
    /// malformed metadata, duplicate ids, broken supersede links, expired but
    /// unmarked entries, suspicious secrets and stale indexes. Never mutates.
    pub fn doctor(&self, caller: &MemoryCaller, scope: Option<&str>) -> Result<Value, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let scopes = self.search_scopes(caller, scope)?;
        let mut issues: Vec<Value> = Vec::new();
        let mut scopes_scanned = 0usize;
        let mut entries_scanned = 0usize;
        let now = now_ms();
        for scope in scopes {
            let dir = self.scope_dir(&scope, caller)?;
            let meta = ScopeMeta {
                scope: scope.key(),
                project_id: match &scope {
                    MemoryScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
            };
            scopes_scanned += 1;
            let files = collect_index_files(&dir, &meta.scope);
            if files.is_empty() {
                continue;
            }
            let index_path = dir.join("index.json");
            let cached: Option<ScopeIndex> = fs::read_to_string(&index_path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok());
            match cached {
                None => issues.push(json!({
                    "scope": scope.key(),
                    "kind": "index_missing",
                    "file": "index.json",
                })),
                Some(index) if !self.index_fresh(&dir, &index, &meta) => issues.push(json!({
                    "scope": scope.key(),
                    "kind": "index_stale",
                    "file": "index.json",
                })),
                _ => {}
            }
            let mut ids: Vec<String> = Vec::new();
            let mut sections_for_links: Vec<(String, Option<String>, Option<String>)> = Vec::new();
            for file in files {
                let relative = file
                    .strip_prefix(&dir)
                    .unwrap_or(&file)
                    .to_string_lossy()
                    .replace('\\', "/");
                let Ok(text) = fs::read_to_string(&file) else {
                    continue;
                };
                for (line_index, line) in text.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("<!-- copie-meta")
                        && parse_meta_line(line).is_none()
                    {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "invalid_meta",
                            "file": relative,
                            "line": line_index + 1,
                        }));
                    }
                    if looks_like_secret(line) {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "secret_like",
                            "file": relative,
                            "line": line_index + 1,
                        }));
                    }
                    if contains_unsafe_control(line) {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "unsafe_control",
                            "file": relative,
                            "line": line_index + 1,
                        }));
                    }
                }
                for section in parse_sections(&text) {
                    entries_scanned += 1;
                    let Some(parsed) = section.meta else {
                        continue;
                    };
                    if parsed.id.is_empty() {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "missing_id",
                            "file": relative,
                            "heading": section.heading,
                        }));
                        continue;
                    }
                    if ids.iter().any(|id| id == &parsed.id) {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "duplicate_id",
                            "file": relative,
                            "id": parsed.id,
                        }));
                    } else {
                        ids.push(parsed.id.clone());
                    }
                    if parsed.expires_at_ms.is_some_and(|expires| expires > 0 && expires < now)
                        && !matches!(
                            parsed.status.as_str(),
                            "deprecated" | "superseded" | "removed" | "expired"
                        )
                    {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "expired_unmarked",
                            "file": relative,
                            "id": parsed.id,
                        }));
                    }
                    sections_for_links.push((
                        parsed.id,
                        parsed.supersedes,
                        parsed.superseded_by,
                    ));
                }
            }
            for (id, supersedes, superseded_by) in sections_for_links {
                if let Some(target) = supersedes {
                    if !ids.iter().any(|existing| existing == &target) {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "broken_supersedes",
                            "id": id,
                            "target": target,
                        }));
                    }
                }
                if let Some(target) = superseded_by {
                    if !ids.iter().any(|existing| existing == &target) {
                        issues.push(json!({
                            "scope": scope.key(),
                            "kind": "broken_superseded_by",
                            "id": id,
                            "target": target,
                        }));
                    }
                }
            }
        }
        let candidates = self.load_candidates().unwrap_or(CandidateStore {
            version: 1,
            candidates: Vec::new(),
        });
        let pending_candidates = candidates
            .candidates
            .iter()
            .filter(|candidate| {
                !matches!(
                    candidate.status.as_str(),
                    "approved" | "rejected" | "conflict" | "expired"
                )
            })
            .count();
        if issues.len() > 200 {
            issues.truncate(200);
        }
        Ok(json!({
            "ok": issues.is_empty(),
            "issues": issues,
            "summary": {
                "scopes_scanned": scopes_scanned,
                "entries_scanned": entries_scanned,
                "pending_candidates": pending_candidates,
            },
        }))
    }

    /// Read-only summary for Settings → Agents. Scans global and all project
    /// scopes and reports issue/pending counts without mutating memory.
    pub(crate) fn health_summary() -> Value {
        Self::health_summary_for(&MemoryStore::at_default())
    }

    pub(crate) fn health_summary_for(store: &MemoryStore) -> Value {
        let caller = MemoryCaller::personal("desktop-settings");
        store.doctor(&caller, Some("all")).unwrap_or_else(|error| {
            json!({
                "ok": false,
                "issues": [{"kind": "doctor_failed", "message": error.to_string()}],
                "summary": {
                    "scopes_scanned": 0,
                    "entries_scanned": 0,
                    "pending_candidates": 0,
                },
            })
        })
    }

    /// Deterministic maintenance ("sleep-time" without an LLM): reports and,
    /// with `apply=true`, marks expired entries and stale pending candidates as
    /// `expired`. Never deletes content; every write is backed up and audited,
    /// and `memory_update(status=active)` can restore an expired entry.
    pub fn consolidate(
        &self,
        caller: &MemoryCaller,
        scope: Option<&str>,
        apply: bool,
    ) -> Result<Value, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let requested = match scope.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(value.to_string()),
            None if caller.role == AgentRole::Personal => Some("all".to_string()),
            None => None,
        };
        let scopes = self.search_scopes(caller, requested.as_deref())?;
        let now = now_ms();
        let stale_candidate_cutoff =
            now.saturating_sub(MEMORY_CONSOLIDATE_CANDIDATE_STALE_DAYS * 86_400_000);
        let stale_probation_cutoff =
            now.saturating_sub(MEMORY_CONSOLIDATE_PROBATION_STALE_DAYS * 86_400_000);
        let mut actions: Vec<Value> = Vec::new();
        let mut expire_groups: Vec<(MemoryScope, String, Vec<String>)> = Vec::new();
        let mut duplicate_keys = 0usize;
        let mut stale_probation = 0usize;
        for scope in &scopes {
            let dir = self.scope_dir(scope, caller)?;
            let meta = ScopeMeta {
                scope: scope.key(),
                project_id: match scope {
                    MemoryScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
            };
            let index = self.load_index(&dir, &meta)?;
            let mut active_by_key: std::collections::HashMap<String, Vec<(String, String, String)>> =
                std::collections::HashMap::new();
            for entry in &index.entries {
                if entry.active(now) {
                    if let Some(key) = entry
                        .normalized_key
                        .as_deref()
                        .map(str::trim)
                        .filter(|key| !key.is_empty())
                    {
                        active_by_key
                            .entry(key.to_string())
                            .or_default()
                            .push((
                                entry.id.clone(),
                                entry.file.clone(),
                                entry.heading.clone(),
                            ));
                    }
                }
                if matches!(entry.status.as_str(), "active" | "probation")
                    && entry
                        .expires_at_ms
                        .is_some_and(|expires| expires > 0 && expires < now)
                {
                    actions.push(json!({
                        "kind": "expire_entry",
                        "scope": entry.scope,
                        "file": entry.file,
                        "id": entry.id,
                        "heading": entry.heading,
                    }));
                    if apply {
                        if let Some(group) = expire_groups
                            .iter_mut()
                            .find(|(group_scope, file, _)| {
                                group_scope.key() == scope.key() && file == &entry.file
                            })
                        {
                            group.2.push(entry.id.clone());
                        } else {
                            expire_groups.push((
                                scope.clone(),
                                entry.file.clone(),
                                vec![entry.id.clone()],
                            ));
                        }
                    }
                }
                if entry.status == "probation"
                    && entry.neg_streak >= 2
                    && entry.use_count == 0
                    && entry.updated_at_ms > 0
                    && entry.updated_at_ms < stale_probation_cutoff
                {
                    stale_probation += 1;
                    actions.push(json!({
                        "kind": "review_stale_probation",
                        "scope": entry.scope,
                        "file": entry.file,
                        "id": entry.id,
                        "heading": entry.heading,
                    }));
                }
            }
            for (key, entries) in active_by_key {
                if entries.len() > 1 {
                    duplicate_keys += 1;
                    actions.push(json!({
                        "kind": "duplicate_active_key",
                        "scope": scope.key(),
                        "key": key,
                        "entries": entries
                            .iter()
                            .map(|(id, file, heading)| json!({
                                "id": id,
                                "file": file,
                                "heading": heading,
                            }))
                            .collect::<Vec<_>>(),
                    }));
                }
            }
        }

        let mut stale_candidates: Vec<String> = Vec::new();
        let include_candidates = caller.role == AgentRole::Personal
            && matches!(
                requested.as_deref(),
                None | Some("all") | Some("global")
            );
        if include_candidates {
            let store = self.load_candidates()?;
            for candidate in &store.candidates {
                if matches!(candidate.status.as_str(), "pending" | "needs_user")
                    && candidate.updated_at_ms > 0
                    && candidate.updated_at_ms < stale_candidate_cutoff
                {
                    stale_candidates.push(candidate.candidate_id.clone());
                    actions.push(json!({
                        "kind": "expire_candidate",
                        "candidate_id": candidate.candidate_id,
                        "title": candidate.title,
                        "status": candidate.status,
                        "confidence": candidate.confidence,
                    }));
                }
            }
        }

        let mut expired_entries = 0usize;
        let mut changed_scopes: Vec<MemoryScope> = Vec::new();
        if apply {
            for (scope, file, ids) in expire_groups {
                let dir = self.scope_dir(&scope, caller)?;
                let path = dir.join(&file);
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let mut sections = parse_sections(&text);
                let mut changed = false;
                for section in &mut sections {
                    let Some(meta) = section.meta.as_mut() else {
                        continue;
                    };
                    if ids.iter().any(|id| id == &meta.id)
                        && matches!(meta.status.as_str(), "active" | "probation")
                    {
                        meta.status = "expired".to_string();
                        meta.updated_at_ms = now;
                        changed = true;
                        expired_entries += 1;
                    }
                }
                if changed {
                    let relative = path
                        .strip_prefix(&self.root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    self.backup_file(&relative)?;
                    write_sections(&path, &sections)?;
                    if !changed_scopes
                        .iter()
                        .any(|existing| existing.key() == scope.key())
                    {
                        changed_scopes.push(scope);
                    }
                }
            }
            for scope in changed_scopes {
                let dir = self.scope_dir(&scope, caller)?;
                let meta = ScopeMeta {
                    scope: scope.key(),
                    project_id: match &scope {
                        MemoryScope::Project(id) => Some(id.clone()),
                        _ => None,
                    },
                };
                self.rebuild_index(&dir, &meta)?;
            }
            if !stale_candidates.is_empty() {
                let mut store = self.load_candidates()?;
                let _ = self.backup_file("promotion/candidates.json");
                let mut changed = false;
                for candidate in &mut store.candidates {
                    if stale_candidates
                        .iter()
                        .any(|id| id == &candidate.candidate_id)
                    {
                        candidate.status = "expired".to_string();
                        candidate.updated_at_ms = now;
                        changed = true;
                    }
                }
                if changed {
                    self.save_candidates(&mut store)?;
                }
            }
            let _ = self.audit(
                "consolidate",
                &json!({
                    "scope": requested,
                    "expired_entries": expired_entries,
                    "expired_candidates": stale_candidates,
                    "review_actions": actions
                        .iter()
                        .filter(|action| matches!(
                            action.get("kind").and_then(Value::as_str),
                            Some("review_stale_probation" | "duplicate_active_key")
                        ))
                        .count(),
                }),
            )?;
        }

        Ok(json!({
            "ok": true,
            "dry_run": !apply,
            "applied": apply,
            "actions": actions,
            "summary": {
                "expired_entries": if apply {
                    expired_entries
                } else {
                    actions.iter().filter(|action| action.get("kind").and_then(Value::as_str) == Some("expire_entry")).count()
                },
                "stale_candidates": stale_candidates.len(),
                "duplicate_keys": duplicate_keys,
                "stale_probation": stale_probation,
            },
        }))
    }

    fn search_scopes(
        &self,
        caller: &MemoryCaller,
        scope: Option<&str>,
    ) -> Result<Vec<MemoryScope>, MemoryError> {
        let requested = scope.map(str::trim).filter(|value| !value.is_empty());
        match caller.role {
            AgentRole::Personal => match requested {
                None | Some("global") => Ok(vec![MemoryScope::Global]),
                Some("all") => {
                    let mut scopes = vec![MemoryScope::Global];
                    for project_id in self.list_project_dirs()? {
                        scopes.push(MemoryScope::Project(project_id));
                    }
                    Ok(scopes)
                }
                Some(value) => Ok(vec![MemoryScope::parse(value)?]),
            },
            AgentRole::Project => {
                let own = self.require_project(caller)?;
                match requested {
                    None => Ok(vec![MemoryScope::Project(own)]),
                    Some("global") => Ok(vec![MemoryScope::Global]),
                    Some(value) => {
                        let scope = MemoryScope::parse(value)?;
                        match &scope {
                            MemoryScope::Project(id) if id == &own => Ok(vec![scope]),
                            _ => Err(MemoryError::new(
                                MemoryError::SCOPE_DENIED,
                                "project sessions can only list their own project memory",
                            )),
                        }
                    }
                }
            }
            AgentRole::Worker => Err(worker_denied()),
        }
    }

    fn resolve_read_path(
        &self,
        caller: &MemoryCaller,
        relative: &str,
        grant: Option<&MemoryGrant>,
    ) -> Result<(MemoryScope, String), MemoryError> {
        if let Some(rest) = relative.strip_prefix("project:") {
            let (project_id, file) = rest.split_once('/').ok_or_else(|| {
                MemoryError::new(MemoryError::INVALID, "project read path needs project:<id>/<file>")
            })?;
            validate_project_id(project_id)?;
            let scope = MemoryScope::Project(project_id.to_string());
            match caller.role {
                AgentRole::Personal => return Ok((scope, file.to_string())),
                AgentRole::Project => {
                    let own = self.require_project(caller)?;
                    if project_id == own {
                        return Ok((scope, file.to_string()));
                    }
                    let grant = self.require_grant(caller, &own, project_id, grant, Some(file))?;
                    if !grant.allows_file(file) {
                        return Err(MemoryError::new(
                            MemoryError::SCOPE_DENIED,
                            "file is outside the grant's memory allowlist",
                        ));
                    }
                    return Ok((scope, file.to_string()));
                }
                AgentRole::Worker => return Err(worker_denied()),
            }
        }
        match caller.role {
            AgentRole::Personal => {
                if let Some(rest) = relative.strip_prefix("projects/") {
                    let (project_id, file) = rest.split_once('/').ok_or_else(|| {
                        MemoryError::new(MemoryError::INVALID, "projects/<id>/<file> is required")
                    })?;
                    validate_project_id(project_id)?;
                    return Ok((MemoryScope::Project(project_id.to_string()), file.to_string()));
                }
                Ok((MemoryScope::Global, relative.to_string()))
            }
            AgentRole::Project => {
                let own = self.require_project(caller)?;
                if let Some(rest) = relative.strip_prefix("projects/") {
                    let (project_id, file) = rest.split_once('/').ok_or_else(|| {
                        MemoryError::new(MemoryError::INVALID, "projects/<id>/<file> is required")
                    })?;
                    validate_project_id(project_id)?;
                    if project_id == own {
                        return Ok((MemoryScope::Project(own), file.to_string()));
                    }
                    let grant = self.require_grant(caller, &own, project_id, grant, Some(file))?;
                    if !grant.allows_file(file) {
                        return Err(MemoryError::new(
                            MemoryError::SCOPE_DENIED,
                            "file is outside the grant's memory allowlist",
                        ));
                    }
                    return Ok((MemoryScope::Project(project_id.to_string()), file.to_string()));
                }
                if let Some(rest) = relative.strip_prefix("global/") {
                    return Ok((MemoryScope::Global, rest.to_string()));
                }
                if relative == "USER.md" || relative == "RULES.md" || relative.starts_with("playbooks/") {
                    // Global files are read-only for project sessions.
                    return Ok((MemoryScope::Global, relative.to_string()));
                }
                if relative.starts_with("topics/") {
                    // Own project topics win; fall back to global topics read-only.
                    if self.project_dir(&own).join(relative).exists() {
                        return Ok((MemoryScope::Project(own), relative.to_string()));
                    }
                    return Ok((MemoryScope::Global, relative.to_string()));
                }
                Ok((MemoryScope::Project(own), relative.to_string()))
            }
            AgentRole::Worker => Err(worker_denied()),
        }
    }

    fn require_grant(
        &self,
        caller: &MemoryCaller,
        own_project: &str,
        target_project: &str,
        grant: Option<&MemoryGrant>,
        file: Option<&str>,
    ) -> Result<MemoryGrant, MemoryError> {
        let hint = json!({
            "required": {
                "target_project_id": target_project,
                "ops": ["read"],
                "memory": ["MEMORY.md", "topics/", "archive/"],
            },
            "how_to_authorize": [
                "Personal: project_dispatch 声明 involved_projects / memory_topics",
                "用户: 在对话中明确指示或确认",
                "调用 request_cross_project_access 发起授权请求"
            ],
            "request_tool": "request_cross_project_access",
        });
        let Some(grant) = grant else {
            return Err(
                MemoryError::new(MemoryError::SCOPE_AUTH_REQUIRED, "跨项目记忆读取需要授权")
                    .with_hint(hint),
            );
        };
        if !grant.active
            || grant.from_project_id != own_project
            || grant.target_project_id != target_project
        {
            return Err(MemoryError::new(
                MemoryError::SCOPE_DENIED,
                "grant is not active for this project pair",
            ));
        }
        if let Some(file) = file {
            if !grant.allows_file(file) {
                return Err(MemoryError::new(
                    MemoryError::SCOPE_DENIED,
                    "file is outside the grant's memory allowlist",
                ));
            }
        }
        let _ = caller;
        Ok(grant.clone())
    }

    // ---- injection -----------------------------------------------------

    /// Runtime memory section (`copie_memory`) for `before_agent_start`.
    /// Personal ≤3.5k, project lead ≤1.8k, worker 0 (empty string).
    pub fn injection(&self, caller: &MemoryCaller) -> Result<String, MemoryError> {
        match caller.role {
            AgentRole::Worker => Ok(String::new()),
            AgentRole::Personal => {
                let mut truncated = false;
                let mut sections: Vec<(String, String)> = Vec::new();
                let core = self.read_memory_file(
                    &self.global_dir().join("MEMORY.md"),
                    MEMORY_CORE_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !core.is_empty() {
                    sections.push(("核心记忆".into(), core));
                }
                let user = self.read_memory_file(
                    &self.global_dir().join("USER.md"),
                    MEMORY_USER_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !user.is_empty() {
                    sections.push(("用户档案".into(), user));
                }
                let rules = self.read_memory_file(
                    &self.global_dir().join("RULES.md"),
                    MEMORY_RULES_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !rules.is_empty() {
                    sections.push(("规则".into(), rules));
                }
                let session_dir = self.session_dir(caller)?;
                let active = self.read_memory_file(
                    &session_dir.join("active-work.md"),
                    MEMORY_ACTIVE_WORK_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !active.is_empty() {
                    sections.push(("工作台账".into(), active));
                }
                let hint = self.index_hint(
                    caller,
                    MemoryScope::Global,
                    MEMORY_INDEX_HINT_BUDGET_TOKENS,
                )?;
                if !hint.is_empty() {
                    sections.push(("索引提示".into(), hint));
                }
                Ok(assemble_sections(
                    sections,
                    MEMORY_INJECT_BUDGET_PERSONAL_TOKENS,
                    truncated,
                ))
            }
            AgentRole::Project => {
                let own = self.require_project(caller)?;
                let mut truncated = false;
                let mut sections: Vec<(String, String)> = Vec::new();
                let project_dir = self.project_dir(&own);
                let core = self.read_memory_file(
                    &project_dir.join("MEMORY.md"),
                    MEMORY_PROJECT_CORE_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !core.is_empty() {
                    sections.push(("项目记忆".into(), core));
                }
                let user = self.read_memory_file(
                    &self.global_dir().join("USER.md"),
                    MEMORY_PROJECT_USER_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !user.is_empty() {
                    sections.push(("用户档案（只读）".into(), user));
                }
                let rules = self.read_memory_file(
                    &self.global_dir().join("RULES.md"),
                    MEMORY_PROJECT_RULES_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !rules.is_empty() {
                    sections.push(("规则（只读）".into(), rules));
                }
                let session_dir = self.session_dir(caller)?;
                let active = self.read_memory_file(
                    &session_dir.join("active-work.md"),
                    MEMORY_PROJECT_ACTIVE_WORK_BUDGET_TOKENS,
                    &mut truncated,
                );
                if !active.is_empty() {
                    sections.push(("工作台账".into(), active));
                }
                let hint = self.index_hint(
                    caller,
                    MemoryScope::Project(own),
                    MEMORY_PROJECT_INDEX_HINT_BUDGET_TOKENS,
                )?;
                if !hint.is_empty() {
                    sections.push(("索引提示".into(), hint));
                }
                Ok(assemble_sections(
                    sections,
                    MEMORY_INJECT_BUDGET_PROJECT_TOKENS,
                    truncated,
                ))
            }
        }
    }

    /// Low-cost automatic recall for the current user prompt. Deterministic
    /// lexical match over active L2/project entries, excluding the files already
    /// injected in the stable core section. Returns an empty string when nothing
    /// is relevant; never calls an LLM and never consumes memory tool budget.
    pub fn auto_recall(&self, caller: &MemoryCaller, prompt: &str) -> Result<String, MemoryError> {
        let hits = self.auto_recall_hits(caller, prompt)?;
        if hits.is_empty() {
            return Ok(String::new());
        }
        let mut output = String::from("## 自动召回（按当前请求检索，仅作上下文；按需 memory_read 展开）");
        let mut tokens = estimate_tokens_line(&output);
        let mut added = 0usize;
        for entry in hits {
            let summary = truncate_chars(&entry.summary, 160);
            let line = format!(
                "- [{}] {}（{}:{}）：{}",
                entry.scope, entry.heading, entry.file, entry.line, summary
            );
            let cost = estimate_tokens_line(&line);
            if tokens + cost > MEMORY_RECALL_BUDGET_TOKENS {
                break;
            }
            output.push('\n');
            output.push_str(&line);
            tokens += cost;
            added += 1;
        }
        if added == 0 {
            return Ok(String::new());
        }
        Ok(truncate_to_tokens(&output, MEMORY_RECALL_BUDGET_TOKENS).0)
    }

    /// Structured auto-recall candidates (before budget rendering), used by
    /// the evaluator to assert rank, scope isolation and exclusion invariants.
    fn auto_recall_hits(
        &self,
        caller: &MemoryCaller,
        prompt: &str,
    ) -> Result<Vec<IndexEntry>, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Ok(Vec::new());
        }
        let terms = recall_terms(prompt);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let now = now_ms();
        let scopes: Vec<MemoryScope> = match caller.role {
            AgentRole::Personal => self.search_scopes(caller, Some("all"))?,
            AgentRole::Project => {
                let mut scopes = self.search_scopes(caller, None)?;
                for scope in self.search_scopes(caller, Some("global"))? {
                    if !scopes.iter().any(|existing| existing.key() == scope.key()) {
                        scopes.push(scope);
                    }
                }
                scopes
            }
            AgentRole::Worker => return Ok(Vec::new()),
        };
        let mut candidates: Vec<(f64, IndexEntry)> = Vec::new();
        for scope in scopes {
            let dir = self.scope_dir(&scope, caller)?;
            let meta = ScopeMeta {
                scope: scope.key(),
                project_id: match &scope {
                    MemoryScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
            };
            let index = self.load_index(&dir, &meta)?;
            for entry in index.entries {
                if !entry.active(now) {
                    continue;
                }
                if entry.status == "probation" {
                    continue;
                }
                if entry.confidence.is_some_and(|confidence| confidence < 0.25) {
                    continue;
                }
                // Core files are already in the stable injection section.
                if matches!(entry.file.as_str(), "USER.md" | "RULES.md" | "MEMORY.md")
                    || entry.file == "active-work.md"
                    || entry.file.ends_with("/active-work.md")
                {
                    continue;
                }
                if entry.kind == "summary"
                    && entry.source_session.as_deref() == Some(caller.session_id.as_str())
                {
                    continue;
                }
                let Some(mut score) = score_recall_entry(&entry, &terms, now) else {
                    continue;
                };
                // A project session should prefer its own project memory over
                // a similarly-worded global entry.
                if caller.role == AgentRole::Project
                    && entry.scope.strip_prefix("project:") == caller.project_id.as_deref()
                {
                    score += 0.8;
                }
                candidates.push((score, entry));
            }
        }
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        candidates.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.1.importance.cmp(&a.1.importance))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        candidates.truncate(MEMORY_RECALL_MAX_HITS);
        Ok(candidates.into_iter().map(|(_, entry)| entry).collect())
    }

    /// Render a memory file for injection: structured entries drop deprecated,
    /// superseded, removed or expired sections and never expose metadata lines.
    fn read_memory_file(&self, path: &Path, budget: usize, truncated: &mut bool) -> String {
        let Ok(text) = fs::read_to_string(path) else {
            return String::new();
        };
        let now = now_ms();
        let sections = parse_sections(&text);
        let mut rendered = String::new();
        if sections.is_empty() {
            let cleaned = text
                .lines()
                .filter(|line| !line.trim_start().starts_with("<!-- copie-meta"))
                .collect::<Vec<_>>()
                .join("\n");
            rendered = cleaned.trim().to_string();
        } else {
            for section in sections {
                if let Some(meta) = &section.meta {
                    if matches!(
                        meta.status.as_str(),
                        "deprecated" | "superseded" | "removed" | "expired"
                    ) {
                        continue;
                    }
                    if meta.expires_at_ms.is_some_and(|expires| expires > 0 && expires < now) {
                        continue;
                    }
                    if meta.valid_from_ms.is_some_and(|from| from > now) {
                        continue;
                    }
                    if meta.valid_to_ms.is_some_and(|to| to > 0 && to < now) {
                        continue;
                    }
                }
                if !rendered.is_empty() {
                    rendered.push_str("\n\n");
                }
                rendered.push_str("## ");
                rendered.push_str(&section.heading);
                if !section.body.trim().is_empty() {
                    rendered.push('\n');
                    rendered.push_str(section.body.trim());
                }
            }
        }
        let trimmed = rendered.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let (text, was_truncated) = truncate_to_tokens(trimmed, budget);
        if was_truncated {
            *truncated = true;
        }
        text
    }

    fn index_hint(
        &self,
        caller: &MemoryCaller,
        scope: MemoryScope,
        budget: usize,
    ) -> Result<String, MemoryError> {
        let dir = self.scope_dir(&scope, caller)?;
        let meta = ScopeMeta {
            scope: scope.key(),
            project_id: match &scope {
                MemoryScope::Project(id) => Some(id.clone()),
                _ => None,
            },
        };
        let index = self.load_index(&dir, &meta)?;
        let mut titles: Vec<String> = index
            .entries
            .iter()
            .filter(|entry| entry.active(now_ms()) && entry.kind != "summary")
            .map(|entry| entry.heading.clone())
            .collect();
        titles.sort();
        titles.dedup();
        if titles.is_empty() {
            return Ok(String::new());
        }
        titles.truncate(20);
        let line = format!(
            "可用 memory_search 查：{}",
            titles.join("、")
        );
        let (line, _) = truncate_to_tokens(&line, budget);
        Ok(line)
    }

    // ---- compaction archive hooks --------------------------------------

    pub fn archive_compaction(
        &self,
        caller: &MemoryCaller,
        messages: &Value,
    ) -> Result<PathBuf, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let session_dir = self.session_dir(caller)?;
        let archive_dir = session_dir.join("compaction-archive");
        fs::create_dir_all(&archive_dir).map_err(io_error)?;
        // Keep the archive bounded: retain only the newest N compaction files.
        let mut existing_files: Vec<PathBuf> = fs::read_dir(&archive_dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("md"))
                    .collect()
            })
            .unwrap_or_default();
        existing_files.sort();
        let seq = existing_files
            .iter()
            .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
            .filter_map(|name| name.split('-').next())
            .filter_map(|prefix| prefix.parse::<usize>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        while existing_files.len() >= MEMORY_ARCHIVE_MAX_FILES {
            if let Some(oldest) = existing_files.first().cloned() {
                let _ = fs::remove_file(&oldest);
                existing_files.remove(0);
            } else {
                break;
            }
        }
        let now = now_ms();
        let path = archive_dir.join(format!("{seq:04}-{now}.md"));
        let mut body = String::new();
        body.push_str(&format!(
            "# compaction archive {seq}\n\nsession: {}\narchived_at_ms: {now}\n\n",
            caller.session_id
        ));
        let items = messages
            .as_array()
            .cloned()
            .or_else(|| messages.get("messages").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        for (index, message) in items.iter().enumerate() {
            let role = message
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("message");
            let id = message
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| message.get("timestamp").and_then(Value::as_str))
                .unwrap_or("-");
            body.push_str(&format!("## [{}] {} · {id}\n", index + 1, role.to_uppercase()));
            let text = message_text(message);
            let text = truncate_chars(&text, MEMORY_ARCHIVE_MESSAGE_MAX_CHARS);
            body.push_str(&redact_sensitive_lines(&text));
            body.push_str("\n\n");
        }
        body.push_str("<!-- 可 grep / memory_read 定点读；不自动注入上下文 -->\n");
        atomic_write(&path, body.as_bytes())?;
        Ok(path)
    }

    pub fn record_summary(&self, caller: &MemoryCaller, summary: &str) -> Result<PathBuf, MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let session_dir = self.session_dir(caller)?;
        fs::create_dir_all(&session_dir).map_err(io_error)?;
        let text = summary.trim();
        let summary_path = session_dir.join("summary.md");
        let active_path = session_dir.join("active-work.md");
        let body = format!(
            "## summary\n<!-- copie-meta: {} -->\n{}\n",
            serde_json::to_string(&EntryMeta {
                id: summary_entry_id(&caller.session_id),
                normalized_key: None,
                kind: "summary".into(),
                tags: Vec::new(),
                importance: 1,
                pinned: false,
                source_session: Some(caller.session_id.clone()),
                source_project: caller.project_id.clone(),
                status: "active".into(),
                confidence: None,
                expires_at_ms: None,
                created_at_ms: now_ms(),
                updated_at_ms: now_ms(),
                promoted_to_global: None,
                neg_streak: 0,
                visibility: None,
                evidence: None,
                confirmed_by: None,
                source_projects: Vec::new(),
                supersedes: None,
                superseded_by: None,
                valid_from_ms: None,
                valid_to_ms: None,
            })
            .unwrap_or_else(|_| "{}".into()),
            sanitize_body(text)
        );
        atomic_write(&summary_path, body.as_bytes())?;
        atomic_write(&active_path, format!("{}\n", text).as_bytes())?;
        let scope = match caller.role {
            AgentRole::Personal => MemoryScope::Global,
            AgentRole::Project => MemoryScope::Project(self.require_project(caller)?),
            AgentRole::Worker => unreachable!(),
        };
        let dir = self.scope_dir(&scope, caller)?;
        let meta = ScopeMeta {
            scope: scope.key(),
            project_id: match &scope {
                MemoryScope::Project(id) => Some(id.clone()),
                _ => None,
            },
        };
        self.rebuild_index(&dir, &meta)?;
        // Deterministic capture from structured summary sections: no LLM call,
        // at most three candidate lines per compaction.
        let _ = self.capture_from_summary(caller, text);
        Ok(summary_path)
    }

    fn capture_from_summary(&self, caller: &MemoryCaller, summary: &str) -> Result<(), MemoryError> {
        let mut heading = String::new();
        let mut captured = 0usize;
        for line in summary.lines() {
            let trimmed = line.trim();
            if let Some(value) = trimmed.strip_prefix("## ") {
                heading = value.trim().to_lowercase();
                continue;
            }
            let is_capture = heading.contains("待保存")
                || heading.contains("可晋升")
                || heading.contains("memory")
                || heading.contains("candidate")
                || heading.contains("capture");
            if !is_capture || captured >= 3 {
                continue;
            }
            let raw = trimmed
                .trim_start_matches(['-', '*', '•'])
                .trim_start_matches(|ch: char| ch.is_ascii_digit())
                .trim_start_matches(['.', '、', ')', '）', ' ']);
            if raw.len() < 4 || looks_like_secret(raw) {
                continue;
            }
            let (kind, text) = parse_capture_line(raw);
            let title = default_title(text);
            let project_id = caller.project_id.clone().unwrap_or_default();
            let entry_id = format!("summary-{}", &hash_text(text)[..8]);
            let trigger = if heading.contains("晋升") || heading.contains("promote") {
                "compaction_promotion"
            } else {
                "compaction_capture"
            };
            let _ = self.create_candidate(
                &project_id,
                &entry_id,
                &caller.session_id,
                &kind,
                &title,
                text,
                &[],
                trigger,
            );
            captured += 1;
        }
        Ok(())
    }

    // ---- promotion -----------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn create_candidate(
        &self,
        project_id: &str,
        entry_id: &str,
        session_id: &str,
        kind: &str,
        title: &str,
        body: &str,
        tags: &[String],
        trigger: &str,
    ) -> Result<String, MemoryError> {
        let mut store = self.load_candidates()?;
        let normalized_key = normalize_entry_key(kind, title, tags);
        let now = now_ms();
        let source_scope = if project_id.is_empty() {
            "global".to_string()
        } else {
            format!("project:{project_id}")
        };
        if let Some(existing) = store
            .candidates
            .iter_mut()
            .find(|candidate| candidate.normalized_key == normalized_key)
        {
            if !project_id.is_empty()
                && !existing.source_projects.iter().any(|id| id == project_id)
            {
                existing.source_projects.push(project_id.to_string());
            }
            if existing.source_entries.len() < 2
                && !existing
                    .source_entries
                    .iter()
                    .any(|entry| entry.entry_id == entry_id)
            {
                existing.source_entries.push(CandidateSource {
                    scope: source_scope,
                    entry_id: entry_id.to_string(),
                    session_id: Some(session_id.to_string()),
                    quote: truncate_chars(body, 200),
                });
            }
            existing.recurrence_count += 1;
            existing.distinct_projects_count = existing.source_projects.len() as u32;
            if existing.origin.is_empty() {
                existing.origin = candidate_origin(trigger).to_string();
            }
            existing.confidence = candidate_confidence(existing);
            existing.updated_at_ms = now;
            if existing.status == "approved" && existing.body != body {
                let promoted = existing.promoted_entry_id.clone();
                existing.status = "conflict".into();
                existing.body = truncate_chars(body, MEMORY_ENTRY_MAX_CHARS);
                existing.title = single_line(title);
                existing.tags = tags.to_vec();
                existing.promoted_entry_id = None;
                existing.reviewed_by = None;
                existing.reviewed_at_ms = None;
                if let Some(promoted) = promoted {
                    existing.conflict_with = vec![promoted];
                }
            }
            let id = existing.candidate_id.clone();
            self.save_candidates(&mut store)?;
            self.audit("candidate_merge", &json!({"candidate_id": id, "entry_id": entry_id}))?;
            return Ok(id);
        }
        let source_projects = if project_id.is_empty() {
            Vec::new()
        } else {
            vec![project_id.to_string()]
        };
        let distinct_projects_count = source_projects.len() as u32;
        let candidate = PromotionCandidate {
            candidate_id: format!("cand-{}", &hash_text(&format!("{normalized_key}:{now}"))[..8]),
            kind: kind.to_string(),
            origin: candidate_origin(trigger).to_string(),
            target_scope: if project_id.is_empty() {
                "global".to_string()
            } else {
                format!("project:{project_id}")
            },
            normalized_key,
            title: single_line(title),
            body: truncate_chars(body, MEMORY_ENTRY_MAX_CHARS),
            tags: tags.to_vec(),
            source_projects,
            source_entries: vec![CandidateSource {
                scope: source_scope,
                entry_id: entry_id.to_string(),
                session_id: Some(session_id.to_string()),
                quote: truncate_chars(body, 200),
            }],
            trigger: trigger.to_string(),
            recurrence_count: 1,
            distinct_projects_count,
            confidence: if distinct_projects_count == 0 { 0.35 } else { 0.5 },
            risk: if kind == "rule" { "medium".into() } else { "low".into() },
            status: "pending".into(),
            conflict_with: Vec::new(),
            promoted_entry_id: None,
            created_at_ms: now,
            updated_at_ms: now,
            reviewed_by: None,
            reviewed_at_ms: None,
        };
        let id = candidate.candidate_id.clone();
        store.candidates.push(candidate);
        self.trim_candidates(&mut store);
        self.save_candidates(&mut store)?;
        self.audit("candidate_create", &json!({"candidate_id": id, "entry_id": entry_id}))?;
        Ok(id)
    }

    fn trim_candidates(&self, store: &mut CandidateStore) {
        while store.candidates.len() > MEMORY_CANDIDATES_MAX {
            let index = store
                .candidates
                .iter()
                .enumerate()
                .filter(|(_, candidate)| candidate.status == "pending")
                .min_by(|(_, a), (_, b)| {
                    a.confidence
                        .partial_cmp(&b.confidence)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                })
                .map(|(index, _)| index);
            match index {
                Some(index) => {
                    store.candidates[index].status = "expired".into();
                    store.candidates[index].updated_at_ms = now_ms();
                }
                None => break,
            }
        }
    }

    pub fn candidates(
        &self,
        caller: &MemoryCaller,
        limit: Option<usize>,
        kind: Option<&str>,
    ) -> Result<Vec<PromotionCandidate>, MemoryError> {
        if caller.role != AgentRole::Personal {
            return Err(MemoryError::new(
                MemoryError::SCOPE_DENIED,
                "only Personal may review promotion candidates",
            ));
        }
        let store = self.load_candidates()?;
        let limit = limit.unwrap_or(20).clamp(1, 50);
        let mut candidates: Vec<PromotionCandidate> = store
            .candidates
            .into_iter()
            .filter(|candidate| {
                matches!(candidate.status.as_str(), "pending" | "needs_user" | "conflict")
            })
            .filter(|candidate| kind.is_none_or(|kind| candidate.kind == kind))
            .collect();
        candidates.sort_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
        });
        candidates.truncate(limit);
        Ok(candidates)
    }

    pub fn promote(
        &self,
        caller: &MemoryCaller,
        request: PromoteRequest,
    ) -> Result<PromotedEntry, MemoryError> {
        if caller.role != AgentRole::Personal {
            return Err(MemoryError::new(
                MemoryError::SCOPE_DENIED,
                "only Personal may promote memory to global",
            ));
        }
        let mut store = self.load_candidates()?;
        let Some(index) = store
            .candidates
            .iter()
            .position(|candidate| candidate.candidate_id == request.candidate_id)
        else {
            return Err(MemoryError::new(
                MemoryError::NOT_FOUND,
                format!("unknown candidate: {}", request.candidate_id),
            ));
        };
        let candidate = store.candidates[index].clone();
        if candidate.status == "rejected" || candidate.status == "approved" {
            return Err(MemoryError::new(
                MemoryError::INVALID,
                format!("candidate is already {}", candidate.status),
            ));
        }
        let resolution = request
            .resolution
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .filter(|value| !value.is_empty());
        if let Some(value) = resolution.as_deref() {
            if !matches!(
                value,
                "replace" | "supersede" | "replace_old" | "adopt_new" | "new"
            ) {
                return Err(MemoryError::new(
                    MemoryError::INVALID,
                    format!("unknown promotion resolution: {value}"),
                ));
            }
        }
        let replace_existing = matches!(
            resolution.as_deref(),
            Some("replace" | "supersede" | "replace_old" | "adopt_new" | "new")
        );
        let mut title = candidate.title.clone();
        let mut body = candidate.body.clone();
        let mut tags = candidate.tags.clone();
        let mut target = request.target.clone();
        let mut explicit_key: Option<String> = None;
        let mut key_edited = false;
        if let Some(edits) = &request.edits {
            if let Some(value) = edits.get("title").and_then(Value::as_str) {
                title = single_line(value);
                key_edited = true;
            }
            if let Some(value) = edits.get("body").and_then(Value::as_str) {
                body = value.trim().to_string();
            }
            if let Some(values) = edits.get("tags").and_then(Value::as_array) {
                tags = normalize_tags(
                    &values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>(),
                );
                key_edited = true;
            }
            if let Some(value) = edits.get("key").and_then(Value::as_str) {
                let cleaned = sanitize_explicit_key(value);
                if !cleaned.is_empty() {
                    explicit_key = Some(cleaned);
                }
            }
            if let Some(value) = edits.get("target").and_then(Value::as_str) {
                target = Some(value.to_string());
            }
        }
        if looks_like_secret(&body) {
            return Err(MemoryError::new(
                MemoryError::SECRET_REFUSED,
                "secrets/credentials are not written to global memory",
            ));
        }
        let relative_file = match target.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            Some("USER") | Some("USER.md") => "USER.md".to_string(),
            Some("MEMORY") | Some("MEMORY.md") => "MEMORY.md".to_string(),
            Some("RULES") | Some("RULES.md") => "RULES.md".to_string(),
            Some("topics/lessons") | Some("lessons") => "topics/lessons.md".to_string(),
            Some("playbook") | Some("playbooks") => format!("playbooks/{}.md", sanitize_slug(&title)),
            Some(value) if value.starts_with("topics/") => {
                let topic = value.trim_start_matches("topics/").trim_end_matches(".md");
                format!("topics/{}.md", sanitize_slug(topic))
            }
            Some(other) => {
                return Err(MemoryError::new(
                    MemoryError::INVALID,
                    format!("unknown promotion target: {other}"),
                ));
            }
            None => match candidate.kind.as_str() {
                "preference" => "USER.md".to_string(),
                "rule" => "RULES.md".to_string(),
                "playbook" => format!("playbooks/{}.md", sanitize_slug(&title)),
                _ => "topics/lessons.md".to_string(),
            },
        };
        let normalized_key = if let Some(key) = explicit_key {
            key
        } else if key_edited || candidate.normalized_key.trim().is_empty() {
            normalize_entry_key(&candidate.kind, &title, &tags)
        } else {
            candidate.normalized_key.clone()
        };
        let target_path = self.root.join(&relative_file);
        let existing_sections = if target_path.exists() {
            parse_sections(&fs::read_to_string(&target_path).unwrap_or_default())
        } else {
            Vec::new()
        };
        let now = now_ms();
        let id = format!(
            "gl-{}",
            &hash_text(&format!(
                "{relative_file}:{title}:{now}:{}",
                candidate.candidate_id
            ))[..8]
        );
        let mut supersedes_override: Option<String> = None;
        if let Some(existing_index) = existing_sections.iter().position(|section| {
            section.meta.as_ref().is_some_and(|meta| {
                meta.normalized_key.as_deref() == Some(normalized_key.as_str())
                    && !matches!(
                        meta.status.as_str(),
                        "deprecated" | "superseded" | "removed" | "expired"
                    )
            })
        }) {
            let existing_meta = existing_sections[existing_index]
                .meta
                .as_ref()
                .expect("matched on meta");
            if existing_sections[existing_index].body.trim() == body.trim() {
                let existing_id = existing_meta.id.clone();
                let _ = self.backup_file("promotion/candidates.json");
                store.candidates[index].status = "approved".into();
                store.candidates[index].conflict_with.clear();
                store.candidates[index].promoted_entry_id = Some(existing_id.clone());
                store.candidates[index].reviewed_by = Some("personal".into());
                store.candidates[index].reviewed_at_ms = Some(now_ms());
                store.candidates[index].updated_at_ms = now_ms();
                self.save_candidates(&mut store)?;
                return Ok(PromotedEntry {
                    entry_id: existing_id,
                    file: relative_file,
                    heading: existing_sections[existing_index].heading.clone(),
                    candidate_id: candidate.candidate_id,
                });
            }
            let conflict_id = existing_meta.id.clone();
            if replace_existing {
                let mut sections = existing_sections;
                if let Some(meta) = sections[existing_index].meta.as_mut() {
                    meta.status = "superseded".to_string();
                    meta.superseded_by = Some(id.clone());
                    meta.valid_to_ms = Some(now);
                    meta.updated_at_ms = now;
                }
                self.backup_file(&relative_file)?;
                write_sections(&target_path, &sections)?;
                supersedes_override = Some(conflict_id);
            } else {
                store.candidates[index].status = "conflict".into();
                store.candidates[index].conflict_with = vec![conflict_id.clone()];
                store.candidates[index].updated_at_ms = now_ms();
                self.save_candidates(&mut store)?;
                return Err(MemoryError::new(
                    MemoryError::INVALID,
                    format!(
                        "conflict: global entry {conflict_id} already uses this key; edit the candidate, pass resolution=\"replace\", or reject it"
                    ),
                ));
            }
        }
        let meta = EntryMeta {
            id: id.clone(),
            normalized_key: Some(normalized_key),
            kind: candidate.kind.clone(),
            tags,
            importance: if relative_file == "USER.md" || relative_file == "RULES.md" {
                3
            } else {
                2
            },
            pinned: false,
            source_session: None,
            source_project: candidate.source_projects.first().cloned(),
            status: "active".into(),
            confidence: Some(candidate.confidence),
            expires_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
            promoted_to_global: None,
            neg_streak: 0,
            visibility: None,
            evidence: Some(candidate.candidate_id.clone()),
            confirmed_by: Some("user".into()),
            source_projects: candidate.source_projects.clone(),
            supersedes: supersedes_override.clone(),
            superseded_by: None,
            valid_from_ms: Some(now),
            valid_to_ms: None,
        };
        if supersedes_override.is_none() {
            self.backup_file(&relative_file)?;
        }
        append_section(&target_path, &title, &meta, &sanitize_body(&body))?;
        let global_meta = ScopeMeta {
            scope: "global".into(),
            project_id: None,
        };
        self.rebuild_index(&self.root, &global_meta)?;
        // Mark source entries as promoted (keeps provenance, avoids duplicates).
        for source in &candidate.source_entries {
            if let Some(project_id) = source.scope.strip_prefix("project:") {
                let _ = self.mark_promoted(project_id, &source.entry_id, &id);
            }
        }
        let _ = self.backup_file("promotion/candidates.json");
        store.candidates[index].status = "approved".into();
        store.candidates[index].conflict_with.clear();
        store.candidates[index].promoted_entry_id = Some(id.clone());
        store.candidates[index].reviewed_by = Some("personal".into());
        store.candidates[index].reviewed_at_ms = Some(now);
        store.candidates[index].updated_at_ms = now;
        self.save_candidates(&mut store)?;
        self.audit(
            "promote",
            &json!({"candidate_id": candidate.candidate_id, "entry_id": id, "file": relative_file}),
        )?;
        Ok(PromotedEntry {
            entry_id: id,
            file: relative_file,
            heading: title,
            candidate_id: candidate.candidate_id,
        })
    }

    fn mark_promoted(&self, project_id: &str, entry_id: &str, global_id: &str) -> Result<(), MemoryError> {
        let dir = self.project_dir(project_id);
        let meta = ScopeMeta {
            scope: format!("project:{project_id}"),
            project_id: Some(project_id.to_string()),
        };
        let index = self.load_index(&dir, &meta)?;
        let Some(entry) = index.entries.iter().find(|entry| entry.id == entry_id) else {
            return Ok(());
        };
        let path = dir.join(&entry.file);
        let mut sections = parse_sections(&fs::read_to_string(&path).unwrap_or_default());
        let Some(section) = sections
            .iter_mut()
            .find(|section| section.meta.as_ref().is_some_and(|meta| meta.id == entry_id))
        else {
            return Ok(());
        };
        if let Some(meta) = section.meta.as_mut() {
            meta.promoted_to_global = Some(global_id.to_string());
            meta.updated_at_ms = now_ms();
        }
        write_sections(&path, &sections)?;
        self.rebuild_index(&dir, &meta)?;
        Ok(())
    }

    pub fn reject(
        &self,
        caller: &MemoryCaller,
        candidate_id: &str,
        reason: Option<&str>,
    ) -> Result<(), MemoryError> {
        if caller.role != AgentRole::Personal {
            return Err(MemoryError::new(
                MemoryError::SCOPE_DENIED,
                "only Personal may reject promotion candidates",
            ));
        }
        let mut store = self.load_candidates()?;
        let Some(candidate) = store
            .candidates
            .iter_mut()
            .find(|candidate| candidate.candidate_id == candidate_id)
        else {
            return Err(MemoryError::new(
                MemoryError::NOT_FOUND,
                format!("unknown candidate: {candidate_id}"),
            ));
        };
        candidate.status = "rejected".into();
        candidate.reviewed_by = Some("personal".into());
        candidate.reviewed_at_ms = Some(now_ms());
        candidate.updated_at_ms = now_ms();
        self.save_candidates(&mut store)?;
        self.audit(
            "reject",
            &json!({"candidate_id": candidate_id, "reason": reason.unwrap_or("")}),
        )?;
        Ok(())
    }

    pub fn feedback(
        &self,
        caller: &MemoryCaller,
        entry_id: &str,
        signal: &str,
        note: Option<&str>,
    ) -> Result<(), MemoryError> {
        if caller.role == AgentRole::Worker {
            return Err(worker_denied());
        }
        let signal = signal.trim().to_lowercase();
        if !matches!(signal.as_str(), "helpful" | "wrong" | "corrected" | "outdated" | "applied") {
            return Err(MemoryError::new(
                MemoryError::INVALID,
                format!("unknown feedback signal: {signal}"),
            ));
        }
        let location = self.locate_writable_entry(caller, entry_id)?;
        let mut sections = parse_sections(&fs::read_to_string(&location.path).unwrap_or_default());
        let Some(section) = sections
            .iter_mut()
            .find(|section| section.meta.as_ref().is_some_and(|meta| meta.id == entry_id))
        else {
            return Err(not_found(entry_id));
        };
        let meta = section.meta.as_mut().expect("matched on meta id");
        let now = now_ms();
        let mut confidence = meta.confidence.unwrap_or(0.5);
        match signal.as_str() {
            "helpful" => {
                confidence = (confidence + 0.1).min(1.0);
                meta.neg_streak = 0;
            }
            "wrong" | "corrected" => {
                confidence = (confidence - 0.2).max(0.0);
                meta.neg_streak += 1;
            }
            "outdated" => {
                confidence = (confidence - 0.1).max(0.0);
                meta.neg_streak += 1;
            }
            "applied" => {}
            _ => {}
        }
        meta.confidence = Some(confidence);
        meta.updated_at_ms = now;
        if meta.neg_streak >= 2 {
            meta.status = "probation".into();
        }
        write_sections(&location.path, &sections)?;
        self.rebuild_index(&location.dir, &location.meta)?;
        self.audit(
            "feedback",
            &json!({"entry_id": entry_id, "signal": signal, "note": note.unwrap_or(""), "confidence": confidence}),
        )?;
        Ok(())
    }

    pub fn demote(
        &self,
        caller: &MemoryCaller,
        entry_id: &str,
        reason: Option<&str>,
    ) -> Result<(), MemoryError> {
        if caller.role != AgentRole::Personal {
            return Err(MemoryError::new(
                MemoryError::SCOPE_DENIED,
                "only Personal may demote global entries",
            ));
        }
        let location = self.locate_writable_entry(caller, entry_id)?;
        let mut sections = parse_sections(&fs::read_to_string(&location.path).unwrap_or_default());
        let Some(section) = sections
            .iter_mut()
            .find(|section| section.meta.as_ref().is_some_and(|meta| meta.id == entry_id))
        else {
            return Err(not_found(entry_id));
        };
        let meta = section.meta.as_mut().expect("matched on meta id");
        meta.status = "deprecated".into();
        meta.updated_at_ms = now_ms();
        write_sections(&location.path, &sections)?;
        self.backup_file(
            &location
                .path
                .strip_prefix(&self.root)
                .unwrap_or(&location.path)
                .to_string_lossy()
                .replace('\\', "/"),
        )?;
        self.rebuild_index(&location.dir, &location.meta)?;
        self.audit(
            "demote",
            &json!({"entry_id": entry_id, "reason": reason.unwrap_or("")}),
        )?;
        Ok(())
    }

    // ---- entry lookup --------------------------------------------------

    fn locate_writable_entry(
        &self,
        caller: &MemoryCaller,
        entry_id: &str,
    ) -> Result<EntryLocation, MemoryError> {
        let scopes: Vec<MemoryScope> = match caller.role {
            AgentRole::Personal => {
                let mut scopes = vec![MemoryScope::Global];
                for project_id in self.list_project_dirs()? {
                    scopes.push(MemoryScope::Project(project_id));
                }
                scopes
            }
            AgentRole::Project => vec![MemoryScope::Project(self.require_project(caller)?)],
            AgentRole::Worker => return Err(worker_denied()),
        };
        for scope in scopes {
            let dir = self.scope_dir(&scope, caller)?;
            let meta = ScopeMeta {
                scope: scope.key(),
                project_id: match &scope {
                    MemoryScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
            };
            let index = self.load_index(&dir, &meta)?;
            if let Some(entry) = index.entries.iter().find(|entry| entry.id == entry_id) {
                return Ok(EntryLocation {
                    path: dir.join(&entry.file),
                    dir,
                    meta,
                });
            }
        }
        Err(not_found(entry_id))
    }

    // ---- index ---------------------------------------------------------

    fn load_index(&self, dir: &Path, meta: &ScopeMeta) -> Result<ScopeIndex, MemoryError> {
        let index_path = dir.join("index.json");
        let cached: Option<ScopeIndex> = fs::read_to_string(&index_path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        if let Some(index) = cached {
            if self.index_fresh(dir, &index, meta) {
                return Ok(index);
            }
        }
        self.rebuild_index(dir, meta)
    }

    fn index_fresh(&self, dir: &Path, index: &ScopeIndex, meta: &ScopeMeta) -> bool {
        let files = collect_index_files(dir, &meta.scope);
        if files.len() != index.files.len() {
            return false;
        }
        for file in files {
            let relative = file
                .strip_prefix(dir)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let mtime = file_mtime_ms(&file);
            if index.files.get(&relative) != Some(&mtime) {
                return false;
            }
        }
        true
    }

    fn rebuild_index(&self, dir: &Path, meta: &ScopeMeta) -> Result<ScopeIndex, MemoryError> {
        fs::create_dir_all(dir).map_err(io_error)?;
        let previous: Option<ScopeIndex> = fs::read_to_string(dir.join("index.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        let stats: std::collections::HashMap<String, (Option<i64>, u32)> = previous
            .map(|index| {
                index
                    .entries
                    .into_iter()
                    .map(|entry| (entry.id, (entry.last_used_at_ms, entry.use_count)))
                    .collect()
            })
            .unwrap_or_default();
        let mut files = std::collections::BTreeMap::new();
        let mut entries = Vec::new();
        for file in collect_index_files(dir, &meta.scope) {
            let relative = file
                .strip_prefix(dir)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            files.insert(relative.clone(), file_mtime_ms(&file));
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            let session_id = session_id_from_relative(&relative);
            let scope = match (&meta.project_id, &session_id) {
                (Some(project_id), Some(session)) if relative.starts_with("sessions/") => {
                    format!("project:{project_id}@session:{session}")
                }
                (None, Some(session)) if relative.starts_with("sessions/") => {
                    format!("session:{session}")
                }
                (Some(project_id), _) => format!("project:{project_id}"),
                (None, _) => "global".to_string(),
            };
            let default_kind = if relative.starts_with("daily/") {
                "note"
            } else if relative.ends_with("summary.md") {
                "summary"
            } else if relative == "USER.md" {
                "preference"
            } else if relative == "RULES.md" {
                "rule"
            } else if relative.starts_with("playbooks/") {
                "playbook"
            } else {
                "note"
            };
            for section in parse_sections(&text) {
                let parsed_meta = section.meta.clone().unwrap_or_default();
                let id = if parsed_meta.id.is_empty() {
                    format!(
                        "md-{}",
                        &hash_text(&format!("{}:{}:{}", meta.scope, relative, section.heading))[..8]
                    )
                } else {
                    parsed_meta.id.clone()
                };
                let summary = first_summary_line(&section.body);
                let (last_used_at_ms, use_count) = stats.get(&id).copied().unwrap_or((None, 0));
                let keywords = extract_keywords(&format!(
                    "{} {} {}",
                    section.heading,
                    section.body,
                    parsed_meta.tags.join(" ")
                ));
                entries.push(IndexEntry {
                    id,
                    scope: scope.clone(),
                    normalized_key: parsed_meta.normalized_key.clone(),
                    project_id: meta.project_id.clone(),
                    kind: if parsed_meta.kind.is_empty() {
                        default_kind.to_string()
                    } else {
                        parsed_meta.kind.clone()
                    },
                    file: relative.clone(),
                    heading: section.heading.clone(),
                    line: section.line,
                    summary,
                    tags: parsed_meta.tags.clone(),
                    importance: parsed_meta.importance.clamp(1, 3),
                    pinned: parsed_meta.pinned,
                    visibility: parsed_meta.visibility.clone(),
                    source_project: parsed_meta.source_project.clone(),
                    source_session: parsed_meta.source_session.clone(),
                    updated_at_ms: if parsed_meta.updated_at_ms > 0 {
                        parsed_meta.updated_at_ms
                    } else {
                        file_mtime_ms(&file)
                    },
                    last_used_at_ms,
                    use_count,
                    status: if parsed_meta.status.is_empty() {
                        "active".to_string()
                    } else {
                        parsed_meta.status.clone()
                    },
                    confidence: parsed_meta.confidence,
                    expires_at_ms: parsed_meta.expires_at_ms,
                    created_at_ms: if parsed_meta.created_at_ms > 0 {
                        parsed_meta.created_at_ms
                    } else if parsed_meta.updated_at_ms > 0 {
                        parsed_meta.updated_at_ms
                    } else {
                        file_mtime_ms(&file)
                    },
                    neg_streak: parsed_meta.neg_streak,
                    supersedes: parsed_meta.supersedes.clone(),
                    superseded_by: parsed_meta.superseded_by.clone(),
                    valid_from_ms: parsed_meta.valid_from_ms,
                    valid_to_ms: parsed_meta.valid_to_ms,
                    keywords,
                });
            }
        }
        let index = ScopeIndex {
            version: 1,
            files,
            entries,
        };
        let serialized = serde_json::to_vec_pretty(&index).unwrap_or_else(|_| b"{}".to_vec());
        let _ = atomic_write(&dir.join("index.json"), &serialized);
        Ok(index)
    }

    // ---- candidates & audit --------------------------------------------

    fn load_candidates(&self) -> Result<CandidateStore, MemoryError> {
        let path = self.root.join("promotion").join("candidates.json");
        match fs::read_to_string(&path) {
            Ok(text) => Ok(serde_json::from_str(&text).unwrap_or(CandidateStore {
                version: 1,
                candidates: Vec::new(),
            })),
            Err(_) => Ok(CandidateStore {
                version: 1,
                candidates: Vec::new(),
            }),
        }
    }

    fn save_candidates(&self, store: &mut CandidateStore) -> Result<(), MemoryError> {
        let dir = self.root.join("promotion");
        fs::create_dir_all(&dir).map_err(io_error)?;
        store.version = 1;
        let bytes = serde_json::to_vec_pretty(store).map_err(|error| {
            MemoryError::new(MemoryError::INVALID, format!("candidate encode failed: {error}"))
        })?;
        atomic_write(&dir.join("candidates.json"), &bytes)
    }

    fn audit(&self, event: &str, payload: &Value) -> Result<(), MemoryError> {
        let dir = self.root.join("promotion");
        fs::create_dir_all(&dir).map_err(io_error)?;
        let line = json!({"ts_ms": now_ms(), "event": event, "detail": payload});
        let path = dir.join("audit.log");
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(io_error)?;
        writeln!(file, "{}", line).map_err(io_error)?;
        Ok(())
    }

    fn backup_file(&self, relative: &str) -> Result<(), MemoryError> {
        let source = self.root.join(relative);
        let Ok(bytes) = fs::read(&source) else {
            return Ok(());
        };
        let dir = self.root.join("backups");
        fs::create_dir_all(&dir).map_err(io_error)?;
        let name = relative.replace(['/', '\\'], "_");
        let path = dir.join(format!("{}-{name}", now_ms()));
        atomic_write(&path, &bytes)
    }

    fn list_project_dirs(&self) -> Result<Vec<String>, MemoryError> {
        let dir = self.root.join("projects");
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut projects: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| validate_project_id(name).is_ok())
            .collect();
        projects.sort();
        Ok(projects)
    }

    fn checked_join(&self, base: &Path, relative: &str) -> Result<PathBuf, MemoryError> {
        let mut path = base.to_path_buf();
        for component in Path::new(relative).components() {
            match component {
                Component::Normal(part) => path.push(part),
                _ => {
                    return Err(MemoryError::new(
                        MemoryError::SCOPE_DENIED,
                        "memory path escapes its scope root",
                    ));
                }
            }
        }
        if path.exists() {
            let canonical_base = base.canonicalize().map_err(io_error)?;
            let canonical_path = path.canonicalize().map_err(io_error)?;
            if !canonical_path.starts_with(&canonical_base) {
                return Err(MemoryError::new(
                    MemoryError::SCOPE_DENIED,
                    "memory path escapes its scope root",
                ));
            }
        }
        Ok(path)
    }
}

struct EntryLocation {
    path: PathBuf,
    dir: PathBuf,
    meta: ScopeMeta,
}

#[derive(Clone, Debug)]
struct ScopeMeta {
    scope: String,
    project_id: Option<String>,
}

fn worker_denied() -> MemoryError {
    MemoryError::new(
        MemoryError::SCOPE_DENIED,
        "worker sessions have no long-term memory tools",
    )
}

fn not_found(id: &str) -> MemoryError {
    MemoryError::new(MemoryError::NOT_FOUND, format!("memory entry not found: {id}"))
}

fn io_error(error: std::io::Error) -> MemoryError {
    MemoryError::new(MemoryError::INVALID, format!("memory io failed: {error}"))
}

fn validate_project_id(id: &str) -> Result<(), MemoryError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(MemoryError::new(
            MemoryError::INVALID,
            format!("invalid project_id: {id}"),
        ));
    }
    Ok(())
}

fn validate_id(id: &str, label: &str) -> Result<(), MemoryError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(MemoryError::new(
            MemoryError::INVALID,
            format!("invalid {label} id: {id}"),
        ));
    }
    Ok(())
}

fn normalize_read_path(raw: &str) -> Result<String, MemoryError> {
    let normalized = raw.trim().replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("project:") {
        let (project_id, file) = rest.split_once('/').ok_or_else(|| {
            MemoryError::new(MemoryError::INVALID, "project read path needs project:<id>/<file>")
        })?;
        validate_project_id(project_id)?;
        let file = normalize_relative_path(file)?;
        return Ok(format!("project:{project_id}/{file}"));
    }
    normalize_relative_path(&normalized)
}

fn normalize_relative_path(raw: &str) -> Result<String, MemoryError> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.starts_with('~')
        || normalized.contains(':')
    {
        return Err(MemoryError::new(
            MemoryError::SCOPE_DENIED,
            "memory_read requires a relative path inside the allowed scope",
        ));
    }
    if normalized
        .split('/')
        .any(|part| part == ".." || part.is_empty())
    {
        return Err(MemoryError::new(
            MemoryError::SCOPE_DENIED,
            "memory_read path must not contain .. or empty segments",
        ));
    }
    Ok(normalized)
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "general".to_string()
    } else {
        slug
    }
}

fn normalize_entry_key(kind: &str, title: &str, tags: &[String]) -> String {
    let kind = sanitize_kind(kind);
    let slug = sanitize_slug(title);
    // Non-ASCII titles sanitize to "general"; use a short title hash instead so
    // different Chinese titles do not collide.
    let slug = if slug == "general" {
        format!("h{}", &hash_text(&single_line(title))[..8])
    } else {
        slug
    };
    format!("{}:{}:{}", kind, slug, tags.join(","))
}

fn sanitize_explicit_key(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.' | '/') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("key-{}", &hash_text(raw)[..8])
    } else {
        truncate_chars(&cleaned, 120)
    }
}

fn candidate_origin(trigger: &str) -> &'static str {
    if trigger.starts_with("compaction") {
        "capture"
    } else {
        "promotion"
    }
}

fn parse_capture_line(raw: &str) -> (String, &str) {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((label, body)) = rest.split_once(']') {
            let kind = label.trim().to_ascii_lowercase();
            if matches!(
                kind.as_str(),
                "preference" | "decision" | "rule" | "lesson" | "pattern" | "note" | "fact"
            ) {
                return (kind, body.trim());
            }
        }
    }
    for kind in ["preference", "decision", "rule", "lesson", "pattern", "fact", "note"] {
        let prefix = format!("{kind}:");
        if trimmed.to_lowercase().starts_with(&prefix) {
            return (kind.to_string(), trimmed[prefix.len()..].trim());
        }
    }
    ("note".to_string(), trimmed)
}

fn sanitize_kind(raw: &str) -> String {
    let value = raw.trim().to_ascii_lowercase();
    match value.as_str() {
        "preference" | "decision" | "rule" | "lesson" | "pattern" | "note" | "fact" => value,
        _ => "note".to_string(),
    }
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut output: Vec<String> = tags
        .iter()
        .map(|tag| sanitize_slug(tag))
        .filter(|tag| !tag.is_empty() && tag != "general")
        .collect();
    output.sort();
    output.dedup();
    output.truncate(8);
    output
}

fn default_title(text: &str) -> String {
    let line = text.lines().next().unwrap_or(text).trim();
    truncate_chars(line, 60)
}

fn single_line(raw: &str) -> String {
    let value: String = raw
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    truncate_chars(value.trim(), 80)
}

fn sanitize_body(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(|line| {
            if line.starts_with("## ") {
                format!("\\{}", line)
            } else if line.trim_start().starts_with("<!-- copie-meta") {
                format!("\\{}", line)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn looks_like_secret(text: &str) -> bool {
    let lower = text.to_lowercase();
    const PATTERNS: [&str; 24] = [
        "sk-",
        "sk_live_",
        "rk_live_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "akia",
        "asia",
        "aiza",
        "hf_",
        "npm_",
        "-----begin",
        "private key",
        "api_key",
        "api-key",
        "authorization: bearer",
        "authorization:basic",
    ];
    if PATTERNS.iter().any(|pattern| lower.contains(pattern)) {
        return true;
    }
    if has_jwt_like(text) || has_url_credentials(text) {
        return true;
    }
    lower.contains("password=")
        || lower.contains("password: ")
        || lower.contains("secret=")
        || lower.contains("token=")
        || lower.contains("密码是")
        || lower.contains("密码：")
}

fn has_jwt_like(text: &str) -> bool {
    for token in text.split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ')' | ']' | '}')) {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() >= 3
            && parts[0].len() >= 8
            && parts[1].len() >= 10
            && parts[2].len() >= 10
            && parts.iter().all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            })
            && (parts[0].starts_with("eyJ") || parts[1].starts_with("eyJ"))
        {
            return true;
        }
    }
    false
}

fn has_url_credentials(text: &str) -> bool {
    for segment in text.split("://").skip(1) {
        let authority = segment
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | '"' | '\'' | ')' | ']' | '}'))
            .next()
            .unwrap_or("");
        if let Some((userinfo, _)) = authority.rsplit_once('@') {
            if userinfo.contains(':') {
                return true;
            }
        }
    }
    false
}

fn contains_unsafe_control(text: &str) -> bool {
    text.chars().any(|ch| {
        let code = ch as u32;
        let allowed_ws = matches!(ch, '\n' | '\r' | '\t');
        (code <= 0x1f && !allowed_ws)
            || (0x7f..=0x9f).contains(&code)
            || (0x202a..=0x202e).contains(&code)
            || (0x2066..=0x2069).contains(&code)
    })
}

/// Redact secret-looking lines before persisting compaction archives.
fn redact_sensitive_lines(text: &str) -> String {
    text.lines()
        .map(|line| {
            if looks_like_secret(line) || looks_like_inline_secret(line) {
                "[已脱敏：疑似密钥/凭据]"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn looks_like_inline_secret(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.contains("bearer ")
        || lower.contains("token=")
        || lower.contains("token:")
        || lower.contains("secret=")
        || lower.contains("secret:")
        || lower.contains("密码是")
        || lower.contains("密码：")
}

fn new_entry_id(scope: &str, text: &str, now: i64) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let prefix = if scope == "global" {
        "gl"
    } else if scope.starts_with("project:") {
        "pj"
    } else {
        "ss"
    };
    format!("{prefix}-{}", &hash_text(&format!("{scope}:{text}:{now}:{seq}"))[..8])
}

fn summary_entry_id(session_id: &str) -> String {
    format!("ss-{}", &hash_text(&format!("summary:{session_id}"))[..8])
}

fn candidate_confidence(candidate: &PromotionCandidate) -> f64 {
    let projects = candidate.distinct_projects_count.max(1) as f64;
    let repeats = candidate.recurrence_count.saturating_sub(1) as f64;
    let mut confidence = 0.5;
    confidence += (0.15 * (projects - 1.0)).min(0.45);
    confidence += (0.05 * repeats).min(0.15);
    confidence.clamp(0.0, 1.0)
}

fn parse_sections(text: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut current: Option<(String, usize, Option<EntryMeta>, Vec<String>)> = None;
    for (index, line) in text.lines().enumerate() {
        if let Some(heading) = line.strip_prefix("## ") {
            if let Some((heading, line_number, meta, body)) = current.take() {
                sections.push(Section {
                    heading,
                    line: line_number,
                    meta,
                    body: body.join("\n").trim().to_string(),
                });
            }
            current = Some((heading.trim().to_string(), index + 1, None, Vec::new()));
            continue;
        }
        let Some((_, _, meta, body)) = current.as_mut() else {
            continue;
        };
        if meta.is_none() {
            if let Some(parsed) = parse_meta_line(line) {
                *meta = Some(parsed);
                continue;
            }
        }
        body.push(line.to_string());
    }
    if let Some((heading, line_number, meta, body)) = current {
        sections.push(Section {
            heading,
            line: line_number,
            meta,
            body: body.join("\n").trim().to_string(),
        });
    }
    sections
}

fn parse_meta_line(line: &str) -> Option<EntryMeta> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix("<!-- copie-meta:")?.strip_suffix("-->")?;
    serde_json::from_str::<EntryMeta>(inner.trim()).ok()
}

fn append_section(
    path: &Path,
    heading: &str,
    meta: &EntryMeta,
    body: &str,
) -> Result<(), MemoryError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let mut text = fs::read_to_string(path).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&render_section(heading, meta, body));
    atomic_write(path, text.as_bytes())
}

fn render_section(heading: &str, meta: &EntryMeta, body: &str) -> String {
    let meta_line = serde_json::to_string(meta).unwrap_or_else(|_| "{}".into());
    format!("## {heading}\n<!-- copie-meta: {meta_line} -->\n{body}\n")
}

fn write_sections(path: &Path, sections: &[Section]) -> Result<(), MemoryError> {
    let mut text = String::new();
    for section in sections {
        let meta = section.meta.clone().unwrap_or_default();
        text.push_str(&render_section(&section.heading, &meta, &section.body));
        text.push('\n');
    }
    atomic_write(path, text.as_bytes())
}

fn collect_index_files(dir: &Path, scope: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut push_if_exists = |path: PathBuf| {
        if path.is_file() {
            files.push(path);
        }
    };
    if scope == "global" {
        push_if_exists(dir.join("MEMORY.md"));
        push_if_exists(dir.join("USER.md"));
        push_if_exists(dir.join("RULES.md"));
    } else {
        push_if_exists(dir.join("MEMORY.md"));
    }
    for sub in ["topics", "daily", "playbooks", "archive"] {
        let sub_dir = dir.join(sub);
        if let Ok(entries) = fs::read_dir(&sub_dir) {
            let mut sub_files: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("md"))
                .collect();
            sub_files.sort();
            files.extend(sub_files);
        }
    }
    let sessions_dir = dir.join("sessions");
    if let Ok(entries) = fs::read_dir(&sessions_dir) {
        let mut session_dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        session_dirs.sort();
        for session_dir in session_dirs {
            let summary = session_dir.join("summary.md");
            if summary.is_file() {
                files.push(summary);
            }
        }
    }
    files
}

fn session_id_from_relative(relative: &str) -> Option<String> {
    let rest = relative.strip_prefix("sessions/")?;
    let (id, _) = rest.split_once('/')?;
    Some(id.to_string())
}

fn first_summary_line(body: &str) -> String {
    let text = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    truncate_chars(&text, MEMORY_SUMMARY_MAX_CHARS)
}

fn file_mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}

/// Civil date (YYYY-MM-DD) from the system clock, without a date crate.
fn today_string() -> String {
    let days = now_ms() / 86_400_000;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("tmp-{}-{seq}", std::process::id()));
    fs::write(&temp, bytes).map_err(io_error)?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(io_error(error));
    }
    Ok(())
}

fn message_text(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|block| match block {
                Value::String(text) => text.clone(),
                Value::Object(map) => map
                    .get("text")
                    .or_else(|| map.get("content"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| serde_json::to_string(block).unwrap_or_default()),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) => other.to_string(),
        None => message.to_string(),
    }
}

/// Build meaningful retrieval terms from a user prompt without an LLM.
/// Filters common conversational stop words and keeps ASCII words plus CJK
/// bigrams, capped so long prompts stay cheap.
fn recall_terms(prompt: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "the", "and", "for", "with", "this", "that", "from", "have", "what", "when",
        "where", "which", "please", "help", "need", "should", "could", "would", "about",
        "into", "then", "than", "just", "some", "more", "very", "can", "will", "are",
        "was", "were", "has", "not", "but", "you", "your", "our", "let", "make", "use",
        "using", "does", "did", "how", "why", "who", "all", "any", "one", "two", "also",
        "only", "like", "get", "got", "new", "old", "see", "look", "check", "run", "fix",
        "add", "update", "continue", "we", "us", "me", "my", "to", "in", "on",
        "at", "is", "it", "be", "do", "there", "their", "they", "them", "if",
        "or", "as", "by", "of", "so", "no", "up", "out", "off", "over",
        "under", "again",
        "我们", "你们", "他们", "这个", "那个", "这次", "一下", "一个", "可以", "需要",
        "应该", "怎么", "如何", "什么", "为什么", "现在", "然后", "还是", "或者", "但是",
        "如果", "因为", "所以", "继续", "帮我", "请你", "请帮", "看看", "是否", "有没有",
        "进行", "处理", "问题", "情况", "时候", "东西", "一些", "这里", "那里", "已经",
        "可能", "不能", "不要", "没有", "就是", "不是", "只是", "还有", "并且", "关于",
        "对于", "通过", "使用", "实现", "要做", "做什", "项目", "方式",
    ];
    let lower: String = prompt.chars().take(2000).collect::<String>().to_lowercase();
    let mut terms: Vec<String> = Vec::new();
    let mut ascii = String::new();
    let mut wide: Vec<char> = Vec::new();
    let flush_ascii = |word: &mut String, terms: &mut Vec<String>| {
        if word.len() >= 2
            && !word.chars().all(|ch| ch.is_ascii_digit())
            && !STOP_WORDS.contains(&word.as_str())
            && !terms.iter().any(|existing| existing == word)
        {
            terms.push(word.clone());
        }
        word.clear();
    };
    let flush_wide = |run: &mut Vec<char>, terms: &mut Vec<String>| {
        if run.len() >= 2 {
            for pair in run.windows(2) {
                let term: String = pair.iter().collect();
                if !STOP_WORDS.contains(&term.as_str())
                    && !terms.iter().any(|existing| existing == &term)
                {
                    terms.push(term);
                }
                if terms.len() >= 32 {
                    break;
                }
            }
        }
        run.clear();
    };
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            flush_wide(&mut wide, &mut terms);
            if ch != '_' && ch != '-' {
                ascii.push(ch);
            } else {
                flush_ascii(&mut ascii, &mut terms);
            }
        } else if !ch.is_ascii() && ch.is_alphanumeric() {
            flush_ascii(&mut ascii, &mut terms);
            wide.push(ch);
        } else {
            flush_ascii(&mut ascii, &mut terms);
            flush_wide(&mut wide, &mut terms);
        }
        if terms.len() >= 32 {
            break;
        }
    }
    flush_ascii(&mut ascii, &mut terms);
    flush_wide(&mut wide, &mut terms);
    const SYNONYM_GROUPS: &[&[&str]] = &[
        &["发布", "发版", "上线", "release", "deploy", "部署"],
        &["测试", "验证", "test", "verify"],
        &["数据库", "db", "database"],
        &["迁移", "migrate", "migration"],
        &["备份", "backup"],
        &["登录", "认证", "login", "auth"],
        &["接口", "api", "endpoint"],
        &["设置", "配置", "settings", "config"],
        &["按钮", "button"],
        &["偏好", "风格", "preference", "style"],
        &["阻塞", "卡住", "卡在", "卡点", "blocker", "blocked", "等待", "waiting"],
        &["缓存", "cache"],
        &["文档", "docs", "documentation"],
        &["规则", "约束", "rule", "constraint"],
        &["依赖", "dependency", "deps"],
        &["刷新", "refresh"],
    ];
    let contains_member = |member: &str| -> bool {
        if member.is_ascii() {
            lower
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .any(|part| part == member)
        } else {
            lower.contains(member)
        }
    };
    for group in SYNONYM_GROUPS {
        if group.iter().any(|member| contains_member(member)) {
            for member in group.iter() {
                if !terms.iter().any(|existing| existing == member) && terms.len() < 40 {
                    terms.push((*member).to_string());
                }
            }
        }
    }
    terms.truncate(40);
    terms
}

fn score_recall_entry(entry: &IndexEntry, terms: &[String], now: i64) -> Option<f64> {
    let heading = entry.heading.to_lowercase();
    let summary = entry.summary.to_lowercase();
    let tags: Vec<String> = entry.tags.iter().map(|tag| tag.to_lowercase()).collect();
    let mut score = 0.0f64;
    let mut matched = 0usize;
    let mut strong = false;
    for term in terms {
        if text_contains_term(&heading, term) {
            score += 2.0;
            matched += 1;
            strong = true;
        } else if tags
            .iter()
            .any(|tag| tag == term || text_contains_term(tag, term))
        {
            score += 1.8;
            matched += 1;
            strong = true;
        } else if entry.keywords.iter().any(|keyword| keyword == term) {
            score += 1.2;
            matched += 1;
            strong = true;
        } else if text_contains_term(&summary, term) {
            score += 1.0;
            matched += 1;
        }
    }
    if matched == 0 {
        return None;
    }
    // A single weak summary match is too noisy for unattended injection; require
    // either a strong field match or more than one matched term.
    if matched == 1 && !strong {
        return None;
    }
    score += f64::from(entry.importance) * 0.4;
    if entry.pinned {
        score += 0.8;
    }
    if let Some(confidence) = entry.confidence {
        score += (confidence.clamp(0.0, 1.0) - 0.5) * 1.5;
    }
    score -= f64::from(entry.neg_streak.min(3)) * 0.25;
    if entry.use_count > 0 {
        score += ((1.0 + f64::from(entry.use_count)).ln() * 0.2).min(0.6);
    }
    let age_days = ((now - entry.updated_at_ms).max(0) as f64) / 86_400_000.0;
    score += (1.0 - age_days / 30.0).max(0.0) * 0.5;
    Some(score)
}

fn query_terms(query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    if !query.is_empty() {
        terms.push(query.to_string());
    }
    for part in query.split(|ch: char| {
        ch.is_whitespace()
            || matches!(ch, ',' | '.' | ';' | ':' | '/' | '\\' | '|' | '(' | ')' | '，' | '。' | '、')
    }) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !terms.iter().any(|term| term == part) {
            terms.push(part.to_string());
        }
    }
    // CJK queries also match on character bigrams so partial phrases hit.
    let wide: Vec<char> = query.chars().filter(|ch| !ch.is_ascii()).collect();
    if wide.len() >= 2 {
        for pair in wide.windows(2) {
            let term: String = pair.iter().collect();
            if !terms.iter().any(|existing| existing == &term) {
                terms.push(term);
            }
        }
    }
    terms
}

/// ASCII terms must match whole word-ish tokens so `api` does not match
/// `capital`, `auth` does not match `author`, and `test` does not match
/// `contest`. CJK terms keep substring matching because they are bigrams.
fn text_contains_term(text: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    if !term.is_ascii() {
        return text.contains(term);
    }
    text.match_indices(term).any(|(index, _)| {
        let before = text[..index].chars().next_back();
        let after = text[index + term.len()..].chars().next();
        before.is_none_or(|ch| !ch.is_ascii_alphanumeric())
            && after.is_none_or(|ch| !ch.is_ascii_alphanumeric())
    })
}

fn score_entry(entry: &IndexEntry, query: &str, terms: &[String], now: i64) -> Option<f64> {
    let heading = entry.heading.to_lowercase();
    let summary = entry.summary.to_lowercase();
    let tags: Vec<String> = entry.tags.iter().map(|tag| tag.to_lowercase()).collect();
    let mut score = 0.0f64;
    if query.is_empty() {
        score += 0.5;
    } else {
        let mut matched = false;
        if !query.is_empty()
            && (text_contains_term(&heading, query) || text_contains_term(&summary, query))
        {
            score += 1.5;
            matched = true;
        }
        for term in terms {
            let mut term_hit = false;
            if text_contains_term(&heading, term) {
                score += 2.0;
                term_hit = true;
            }
            if text_contains_term(&summary, term) {
                score += 1.0;
                term_hit = true;
            }
            if tags
                .iter()
                .any(|tag| tag == term || text_contains_term(tag, term))
            {
                score += 1.0;
                term_hit = true;
            }
            if !term_hit && entry.keywords.iter().any(|keyword| keyword == term) {
                score += 0.75;
                term_hit = true;
            }
            if term_hit {
                matched = true;
            }
        }
        if !matched {
            return None;
        }
    }
    score += f64::from(entry.importance) * 0.5;
    if entry.pinned {
        score += 1.0;
    }
    if let Some(confidence) = entry.confidence {
        score += (confidence.clamp(0.0, 1.0) - 0.5) * 2.0;
    }
    if entry.status == "probation" {
        score -= 0.8;
    }
    score -= f64::from(entry.neg_streak.min(3)) * 0.25;
    if entry.use_count > 0 {
        score += ((1.0 + f64::from(entry.use_count)).ln() * 0.25).min(0.75);
    }
    let age_days = ((now - entry.updated_at_ms).max(0) as f64) / 86_400_000.0;
    score += (1.0 - age_days / 30.0).max(0.0);
    if score <= 0.4 {
        return None;
    }
    Some(score)
}

/// Deterministic, rebuildable retrieval terms: ASCII words plus CJK bigrams.
/// No LLM/embedding dependency; keeps full-body detail searchable beyond the
/// 200-char summary line.
fn extract_keywords(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut output = Vec::new();
    let mut ascii_word = String::new();
    let mut wide_run: Vec<char> = Vec::new();
    let flush_ascii = |word: &mut String, output: &mut Vec<String>| {
        if word.len() >= 2 && !output.iter().any(|existing| existing == word) {
            output.push(word.clone());
        }
        word.clear();
    };
    let flush_wide = |run: &mut Vec<char>, output: &mut Vec<String>| {
        if run.len() >= 2 {
            for pair in run.windows(2) {
                let term: String = pair.iter().collect();
                if !output.iter().any(|existing| existing == &term) {
                    output.push(term);
                }
            }
        }
        run.clear();
    };
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            flush_wide(&mut wide_run, &mut output);
            if ch != '_' && ch != '-' {
                ascii_word.push(ch);
            } else {
                flush_ascii(&mut ascii_word, &mut output);
            }
        } else if !ch.is_ascii() && !ch.is_whitespace() {
            flush_ascii(&mut ascii_word, &mut output);
            if ch.is_alphanumeric() {
                wide_run.push(ch);
            } else {
                flush_wide(&mut wide_run, &mut output);
            }
        } else {
            flush_ascii(&mut ascii_word, &mut output);
            flush_wide(&mut wide_run, &mut output);
        }
        if output.len() >= 256 {
            break;
        }
    }
    flush_ascii(&mut ascii_word, &mut output);
    flush_wide(&mut wide_run, &mut output);
    output.truncate(256);
    output
}

fn estimate_tokens_line(line: &str) -> usize {
    let mut ascii = 0usize;
    let mut wide = 0usize;
    for ch in line.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            wide += 1;
        }
    }
    ascii.div_ceil(4) + wide + 1
}

fn truncate_to_tokens(text: &str, budget: usize) -> (String, bool) {
    let mut ascii = 0usize;
    let mut wide = 0usize;
    let mut end = 0usize;
    for (index, ch) in text.char_indices() {
        let next_ascii = ascii + usize::from(ch.is_ascii());
        let next_wide = wide + usize::from(!ch.is_ascii());
        if next_ascii.div_ceil(4) + next_wide > budget.saturating_sub(12).max(1) {
            let mut truncated: String = text[..index].to_string();
            truncated.push_str("\n…（已截断）");
            return (truncated, true);
        }
        ascii = next_ascii;
        wide = next_wide;
        end = index + ch.len_utf8();
    }
    (text[..end].to_string(), false)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    text.chars().take(limit).collect()
}

fn assemble_sections(
    sections: Vec<(String, String)>,
    total_budget: usize,
    mut truncated: bool,
) -> String {
    let note_cost = estimate_tokens_line(TRUNCATED_NOTE);
    let effective_budget = if truncated {
        total_budget.saturating_sub(note_cost + 2)
    } else {
        total_budget
    };
    let mut output = String::new();
    for (title, body) in sections {
        let header = format!("### {title}\n");
        let current = estimate_tokens_line(&output);
        let header_cost = estimate_tokens_line(&header);
        let remaining = effective_budget.saturating_sub(current + header_cost + 2);
        if remaining < 20 {
            truncated = true;
            break;
        }
        let (body, was_truncated) = truncate_to_tokens(&body, remaining);
        if was_truncated {
            truncated = true;
        }
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&header);
        output.push_str(&body);
        output.push('\n');
    }
    if output.is_empty() {
        return String::new();
    }
    if truncated {
        output.push_str(TRUNCATED_NOTE);
    }
    output.trim_end().to_string()
}

fn hash_text(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Contract caller (`docs/personal-agent-contract.md` §7): the Bridge binds
/// `role`/`session_id`/`project_id` from session records, never from tool
/// parameters. `root` is the caller's canonical project root (informational).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    pub role: String,
    pub session_id: String,
    pub project_id: Option<String>,
    pub root: Option<String>,
}

impl Caller {
    pub fn to_memory_caller(&self) -> Result<MemoryCaller, MemoryError> {
        let role = AgentRole::parse(&self.role).ok_or_else(|| {
            MemoryError::new(
                MemoryError::INVALID,
                format!("unknown caller role: {}", self.role),
            )
        })?;
        Ok(MemoryCaller {
            role,
            session_id: self.session_id.clone(),
            project_id: self.project_id.clone(),
        })
    }
}

fn error_string(error: MemoryError) -> String {
    let payload = serde_json::to_string(&error.to_json()).unwrap_or(error.message);
    format!("{}: {payload}", error.code)
}

fn json_result<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("{}: {error}", MemoryError::INVALID))
}

fn grant_from_args(args: &Value) -> Result<Option<MemoryGrant>, MemoryError> {
    if let Some(grant) = args.get("grant").filter(|value| value.is_object()) {
        let text = |key: &str| {
            grant
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let topics = grant.get("topics").and_then(Value::as_array).map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let include = grant
            .get("include")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                vec!["MEMORY.md".into(), "topics/".into(), "archive/".into()]
            });
        return Ok(Some(MemoryGrant {
            grant_id: text("grant_id"),
            from_project_id: text("from_project_id"),
            target_project_id: text("target_project_id"),
            active: grant.get("active").and_then(Value::as_bool).unwrap_or(true),
            topics,
            include,
            include_sessions: grant
                .get("include_sessions")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            include_daily: grant
                .get("include_daily")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }));
    }
    if let Some(grant_id) = args
        .get("grant_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        return Err(MemoryError::new(
            MemoryError::SCOPE_AUTH_REQUIRED,
            format!("grant {grant_id} must be resolved by the Bridge into a grant object"),
        )
        .with_hint(json!({
            "required": {"grant_id": grant_id, "ops": ["read"]},
            "how_to_authorize": ["Bridge 解析 grant_id 后把 grant 对象（只读）传给 memory_*"],
            "request_tool": "request_cross_project_access",
        })));
    }
    Ok(None)
}

pub(crate) fn search_at(store: &MemoryStore, caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let request = SearchRequest {
        query: args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        scope: args
            .get("scope")
            .and_then(Value::as_str)
            .map(str::to_string),
        kind: args
            .get("kind")
            .and_then(Value::as_str)
            .map(str::to_string),
        limit: args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize),
        grant: grant_from_args(args).map_err(error_string)?,
        as_of_ms: args.get("as_of_ms").and_then(Value::as_i64),
    };
    let hits = store.search(&caller, request).map_err(error_string)?;
    Ok(json!({"hits": hits}))
}

pub(crate) fn save_at(store: &MemoryStore, caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let request = SaveRequest {
        text: args
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        scope: args
            .get("scope")
            .and_then(Value::as_str)
            .map(str::to_string),
        key: args
            .get("key")
            .and_then(Value::as_str)
            .map(str::to_string),
        topic: args
            .get("topic")
            .and_then(Value::as_str)
            .map(str::to_string),
        title: args
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string),
        tags: args
            .get("tags")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        importance: args
            .get("importance")
            .and_then(Value::as_u64)
            .map(|value| value as u8),
        pinned: args.get("pinned").and_then(Value::as_bool).unwrap_or(false),
        kind: args
            .get("kind")
            .and_then(Value::as_str)
            .map(str::to_string),
        promote_hint: args
            .get("promote_hint")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        source: args
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_string),
        source_project: args
            .get("source_project")
            .and_then(Value::as_str)
            .map(str::to_string),
        confirmed_by: args
            .get("confirmed_by")
            .and_then(Value::as_str)
            .map(str::to_string),
        evidence: args
            .get("evidence")
            .and_then(Value::as_str)
            .map(str::to_string),
        visibility: args
            .get("visibility")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at_ms: args.get("expires_at_ms").and_then(Value::as_i64),
    };
    let saved = store.save(&caller, request).map_err(error_string)?;
    json_result(saved)
}

pub(crate) fn update_at(store: &MemoryStore, caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let request = UpdateRequest {
        id: args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        text: args.get("text").and_then(Value::as_str).map(str::to_string),
        title: args
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string),
        pinned: args.get("pinned").and_then(Value::as_bool),
        importance: args
            .get("importance")
            .and_then(Value::as_u64)
            .map(|value| value as u8),
        tags: args.get("tags").and_then(Value::as_array).map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        }),
        status: args
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at_ms: args.get("expires_at_ms").and_then(Value::as_i64),
    };
    store.update(&caller, request).map_err(error_string)?;
    Ok(json!({"ok": true}))
}

pub(crate) fn forget_at(store: &MemoryStore, caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    store.forget(&caller, id).map_err(error_string)?;
    Ok(json!({"ok": true}))
}

pub(crate) fn read_at(store: &MemoryStore, caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let request = ReadRequest {
        file: args
            .get("file")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        heading: args
            .get("heading")
            .and_then(Value::as_str)
            .map(str::to_string),
        offset: args
            .get("offset")
            .and_then(Value::as_u64)
            .map(|value| value as usize),
        limit: args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize),
        grant: grant_from_args(args).map_err(error_string)?,
    };
    let result = store.read(&caller, request).map_err(error_string)?;
    json_result(result)
}

pub(crate) fn promote_candidates_at(
    store: &MemoryStore,
    caller: &Caller,
    args: &Value,
) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let action = args
        .get("action")
        .or_else(|| args.get("op"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if args.get("candidate_id").is_none() && args.get("entry_id").is_none() {
                Some("candidates".to_string())
            } else if args.get("signal").is_some() {
                Some("feedback".to_string())
            } else if args.get("entry_id").is_some() {
                Some("demote".to_string())
            } else if args.get("reason").is_some() && args.get("target").is_none() {
                Some("reject".to_string())
            } else {
                Some("promote".to_string())
            }
        });
    match action.as_deref() {
        Some("candidates") => {
            let candidates = store
                .candidates(
                    &caller,
                    args.get("limit").and_then(Value::as_u64).map(|v| v as usize),
                    args.get("kind").and_then(Value::as_str),
                )
                .map_err(error_string)?;
            Ok(json!({"candidates": candidates}))
        }
        Some("promote") => {
            let request = PromoteRequest {
                candidate_id: args
                    .get("candidate_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                target: args
                    .get("target")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                edits: args.get("edits").cloned().filter(|value| value.is_object()),
                resolution: args
                    .get("resolution")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            };
            let promoted = store.promote(&caller, request).map_err(error_string)?;
            json_result(promoted)
        }
        Some("reject") => {
            let candidate_id = args
                .get("candidate_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            store
                .reject(&caller, candidate_id, args.get("reason").and_then(Value::as_str))
                .map_err(error_string)?;
            Ok(json!({"ok": true}))
        }
        Some("feedback") => {
            let entry_id = args
                .get("entry_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let signal = args
                .get("signal")
                .and_then(Value::as_str)
                .unwrap_or_default();
            store
                .feedback(&caller, entry_id, signal, args.get("note").and_then(Value::as_str))
                .map_err(error_string)?;
            Ok(json!({"ok": true}))
        }
        Some("demote") => {
            let entry_id = args
                .get("entry_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            store
                .demote(&caller, entry_id, args.get("reason").and_then(Value::as_str))
                .map_err(error_string)?;
            Ok(json!({"ok": true}))
        }
        other => Err(format!(
            "{}: unknown promotion action: {}",
            MemoryError::INVALID,
            other.unwrap_or_default()
        )),
    }
}

pub(crate) fn archive_before_compact_at(
    store: &MemoryStore,
    caller: &Caller,
    payload: &Value,
) -> Result<(), String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let messages = payload
        .get("messages")
        .cloned()
        .unwrap_or_else(|| payload.clone());
    store
        .archive_compaction(&caller, &messages)
        .map_err(error_string)?;
    Ok(())
}

pub(crate) fn write_compact_summary_at(
    store: &MemoryStore,
    caller: &Caller,
    payload: &Value,
) -> Result<(), String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let summary = payload
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "{}: compact summary is empty",
                MemoryError::INVALID
            )
        })?;
    store.record_summary(&caller, summary).map_err(error_string)?;
    Ok(())
}

/// `before_agent_start` dynamic section (`copie_memory`). Empty string means
/// the extension must not add the section.
pub fn inject_block(caller: &Caller) -> String {
    let store = MemoryStore::at_default();
    inject_block_at(&store, caller)
}

pub fn inject_block_at(store: &MemoryStore, caller: &Caller) -> String {
    match caller.to_memory_caller() {
        Ok(caller) => store.injection(&caller).unwrap_or_default(),
        Err(_) => String::new(),
    }
}

pub fn search(caller: &Caller, query: &Value) -> Result<Value, String> {
    search_at(&MemoryStore::at_default(), caller, query)
}

pub fn save(caller: &Caller, args: &Value) -> Result<Value, String> {
    save_at(&MemoryStore::at_default(), caller, args)
}

pub fn update(caller: &Caller, args: &Value) -> Result<Value, String> {
    update_at(&MemoryStore::at_default(), caller, args)
}

pub fn forget(caller: &Caller, args: &Value) -> Result<Value, String> {
    forget_at(&MemoryStore::at_default(), caller, args)
}

pub fn read(caller: &Caller, args: &Value) -> Result<Value, String> {
    read_at(&MemoryStore::at_default(), caller, args)
}

pub fn topics(caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let store = MemoryStore::at_default();
    let topics = store
        .topics(&caller, args.get("scope").and_then(Value::as_str))
        .map_err(error_string)?;
    Ok(json!({"topics": topics}))
}

/// Promotion queue RPC (`memory_candidates`/`memory_promote`/`memory_reject`/
/// `memory_feedback`/`memory_demote`). Dispatch by `action` (or `op`), with
/// argument-shape fallbacks when the Bridge forwards the plain RPC params.
pub(crate) fn doctor_at(store: &MemoryStore, caller: &Caller, args: &Value) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let scope = args.get("scope").and_then(Value::as_str);
    store.doctor(&caller, scope).map_err(error_string)
}

pub(crate) fn consolidate_at(
    store: &MemoryStore,
    caller: &Caller,
    args: &Value,
) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let scope = args.get("scope").and_then(Value::as_str);
    let apply = args.get("apply").and_then(Value::as_bool).unwrap_or(false);
    store.consolidate(&caller, scope, apply).map_err(error_string)
}

pub(crate) fn topics_at(
    store: &MemoryStore,
    caller: &Caller,
    args: &Value,
) -> Result<Value, String> {
    let caller = caller.to_memory_caller().map_err(error_string)?;
    let topics = store
        .topics(&caller, args.get("scope").and_then(Value::as_str))
        .map_err(error_string)?;
    Ok(json!({"topics": topics}))
}

pub fn promote_candidates(caller: &Caller, args: &Value) -> Result<Value, String> {
    promote_candidates_at(&MemoryStore::at_default(), caller, args)
}

pub fn archive_before_compact(caller: &Caller, payload: &Value) -> Result<(), String> {
    archive_before_compact_at(&MemoryStore::at_default(), caller, payload)
}

pub fn write_compact_summary(caller: &Caller, payload: &Value) -> Result<(), String> {
    write_compact_summary_at(&MemoryStore::at_default(), caller, payload)
}

/// Audit directory: `~/.copie/audit` (override with `$COPIE_AUDIT_DIR`).
pub fn audit_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("COPIE_AUDIT_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    MemoryStore::default_root()
        .parent()
        .map(|parent| parent.join("audit"))
        .unwrap_or_else(|| std::env::temp_dir().join("copie").join("audit"))
}

/// Append a test-integrity audit entry to `~/.copie/audit/test_integrity.jsonl`
/// with a rolling cap (≤5MB, last 10k lines). Never records secrets or full
/// logs: callers pass only the structured decision fields.
pub fn audit_test_integrity(entry: &Value) {
    audit_test_integrity_at(&audit_dir(), entry);
}

pub fn audit_test_integrity_at(dir: &Path, entry: &Value) {
    let _ = fs::create_dir_all(dir);
    let path = dir.join("test_integrity.jsonl");
    let mut record = entry.clone();
    if let Some(object) = record.as_object_mut() {
        object.entry("ts_ms".to_string()).or_insert_with(|| json!(now_ms()));
    }
    let line = serde_json::to_string(&record).unwrap_or_else(|_| "{}".into());
    let Ok(metadata) = fs::metadata(&path) else {
        let _ = atomic_write(&path, format!("{line}\n").as_bytes());
        return;
    };
    const MAX_BYTES: u64 = 5 * 1024 * 1024;
    const MAX_LINES: usize = 10_000;
    if metadata.len() > MAX_BYTES {
        let text = fs::read_to_string(&path).unwrap_or_default();
        let mut lines: Vec<&str> = text.lines().collect();
        if lines.len() > MAX_LINES {
            lines = lines.split_off(lines.len() - MAX_LINES);
        }
        let mut rewritten = lines.join("\n");
        if !rewritten.is_empty() {
            rewritten.push('\n');
        }
        rewritten.push_str(&line);
        rewritten.push('\n');
        let _ = atomic_write(&path, rewritten.as_bytes());
        return;
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, MemoryStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path().join("memory"));
        (dir, store)
    }

    #[test]
    fn memory_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("memory");
        let caller = MemoryCaller::project("a-session", "proj-a");
        {
            let store = MemoryStore::new(root.clone());
            store
                .save(
                    &caller,
                    SaveRequest {
                        text: "登录接口兼容旧 token".into(),
                        topic: Some("interfaces".into()),
                        title: Some("登录接口".into()),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let reopened = MemoryStore::new(root);
        let hits = reopened
            .search(
                &caller,
                SearchRequest {
                    query: "旧 token".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].heading, "登录接口");
    }

    #[test]
    fn scope_isolation_blocks_cross_project_access() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");
        let project_b = MemoryCaller::project("b-session", "proj-b");
        let worker = MemoryCaller::worker("w-session");

        // Personal writes global + project memory.
        let global = store
            .save(
                &personal,
                SaveRequest {
                    text: "回答先给结论".into(),
                    scope: Some("global".into()),
                    topic: Some("preferences".into()),
                    title: Some("回答风格".into()),
                    tags: vec!["style".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(global.scope, "global");
        let project_a_entry = store
            .save(
                &project_a,
                SaveRequest {
                    text: "登录接口兼容旧 token".into(),
                    topic: Some("interfaces".into()),
                    title: Some("登录接口".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(project_a_entry.scope, "project:proj-a");
        assert_eq!(project_a_entry.file, "topics/interfaces.md");

        // Project A's memory lives in its own subtree and is searchable there.
        let hits = store
            .search(
                &project_a,
                SearchRequest {
                    query: "旧 token".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].scope, "project:proj-a");

        // Project B cannot see it by default.
        let hits_b = store
            .search(
                &project_b,
                SearchRequest {
                    query: "旧 token".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(hits_b.is_empty());
        assert!(dir_exists(&store.root().join("projects").join("proj-a")));
        assert!(!store.root().join("projects").join("proj-b").join("topics").join("interfaces.md").exists());

        // Project B searching project A without a grant -> E_SCOPE_AUTH_REQUIRED.
        let denied = store
            .search(
                &project_b,
                SearchRequest {
                    query: "旧 token".into(),
                    scope: Some("project:proj-a".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(denied.code, MemoryError::SCOPE_AUTH_REQUIRED);
        let hint = denied.hint.expect("auth hint");
        assert_eq!(hint["request_tool"], "request_cross_project_access");
        assert_eq!(hint["required"]["target_project_id"], "proj-a");

        // Project B reading project A's file without grant -> E_SCOPE_AUTH_REQUIRED.
        let denied_read = store
            .read(
                &project_b,
                ReadRequest {
                    file: "project:proj-a/topics/interfaces.md".into(),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(denied_read.code, MemoryError::SCOPE_AUTH_REQUIRED);

        // Project B writing project A / global is always denied.
        for scope in ["project:proj-a", "global"] {
            let error = store
                .save(
                    &project_b,
                    SaveRequest {
                        text: "不该写入".into(),
                        scope: Some(scope.into()),
                        ..Default::default()
                    },
                )
                .unwrap_err();
            assert_eq!(error.code, MemoryError::SCOPE_DENIED, "scope {scope}");
        }
        // Project B cannot update/forget project A's entry.
        let update_error = store
            .update(
                &project_b,
                UpdateRequest {
                    id: project_a_entry.id.clone(),
                    text: Some("篡改".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(update_error.code, MemoryError::NOT_FOUND);
        let forget_error = store.forget(&project_b, &project_a_entry.id).unwrap_err();
        assert_eq!(forget_error.code, MemoryError::NOT_FOUND);

        // Project sessions can read global (read-only) but not list other projects.
        let global_hits = store
            .search(
                &project_a,
                SearchRequest {
                    query: "结论".into(),
                    scope: Some("global".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(global_hits.len(), 1);
        assert_eq!(global_hits[0].scope, "global");
        let all_error = store
            .search(
                &project_a,
                SearchRequest {
                    scope: Some("all".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(all_error.code, MemoryError::SCOPE_DENIED);

        // Personal can explicitly search any project (for coordination).
        let personal_all = store
            .search(
                &personal,
                SearchRequest {
                    query: "旧 token".into(),
                    scope: Some("all".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(personal_all.len(), 1);
        assert_eq!(personal_all[0].scope, "project:proj-a");

        // Workers have no memory tools at all.
        assert_eq!(
            store
                .save(
                    &worker,
                    SaveRequest {
                        text: "x".into(),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::SCOPE_DENIED
        );
        assert_eq!(
            store
                .search(&worker, SearchRequest::default())
                .unwrap_err()
                .code,
            MemoryError::SCOPE_DENIED
        );
        assert_eq!(
            store
                .read(
                    &worker,
                    ReadRequest {
                        file: "MEMORY.md".into(),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::SCOPE_DENIED
        );
        assert_eq!(store.injection(&worker).unwrap(), "");
    }

    fn dir_exists(path: &Path) -> bool {
        path.is_dir()
    }

    #[test]
    fn read_only_grant_allows_target_memory_only() {
        let (_dir, store) = store();
        let project_a = MemoryCaller::project("a-session", "proj-a");
        let project_b = MemoryCaller::project("b-session", "proj-b");

        store
            .save(
                &project_a,
                SaveRequest {
                    text: "接口契约：POST /login 返回 token".into(),
                    topic: Some("interfaces".into()),
                    title: Some("登录契约".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "内部密钥轮换流程".into(),
                    topic: Some("secrets".into()),
                    title: Some("轮换流程".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "今天的日常记录".into(),
                    topic: Some("daily".into()),
                    title: Some("daily".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .record_summary(&project_a, "项目 A 会话摘要")
            .unwrap();

        // Grant limited to the interfaces topic.
        let mut grant = MemoryGrant::read_only("grant-1", "proj-b", "proj-a");
        grant.topics = Some(vec!["interfaces".into()]);

        let hits = store
            .search(
                &project_b,
                SearchRequest {
                    query: "接口契约".into(),
                    scope: Some("project:proj-a".into()),
                    grant: Some(grant.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].scope, "project:proj-a");

        // Topic outside the allowlist is not visible.
        let other = store
            .search(
                &project_b,
                SearchRequest {
                    query: "轮换".into(),
                    scope: Some("project:proj-a".into()),
                    grant: Some(grant.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(other.is_empty());

        // Reading the allowed topic works; a non-allowlisted topic is denied.
        let read = store
            .read(
                &project_b,
                ReadRequest {
                    file: "project:proj-a/topics/interfaces.md".into(),
                    grant: Some(grant.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(read.text.contains("POST /login"));
        let denied = store
            .read(
                &project_b,
                ReadRequest {
                    file: "project:proj-a/topics/secrets.md".into(),
                    grant: Some(grant.clone()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(denied.code, MemoryError::SCOPE_DENIED);

        // Sessions and daily are excluded by default even with a broad grant.
        let broad = MemoryGrant::read_only("grant-2", "proj-b", "proj-a");
        for file in [
            "project:proj-a/sessions/a-session/summary.md",
            "project:proj-a/daily/2099-01-01.md",
        ] {
            let error = store
                .read(
                    &project_b,
                    ReadRequest {
                        file: file.into(),
                        grant: Some(broad.clone()),
                        ..Default::default()
                    },
                )
                .unwrap_err();
            assert_eq!(error.code, MemoryError::SCOPE_DENIED, "file {file}");
        }
        let summary_hits = store
            .search(
                &project_b,
                SearchRequest {
                    query: "摘要".into(),
                    scope: Some("project:proj-a".into()),
                    grant: Some(broad),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(summary_hits.is_empty());

        // Grants never allow writing the target project.
        let write_error = store
            .save(
                &project_b,
                SaveRequest {
                    text: "跨项目写".into(),
                    scope: Some("project:proj-a".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(write_error.code, MemoryError::SCOPE_DENIED);

        // Inactive or mismatched grants are refused.
        let mut inactive = MemoryGrant::read_only("grant-3", "proj-b", "proj-a");
        inactive.active = false;
        let error = store
            .search(
                &project_b,
                SearchRequest {
                    scope: Some("project:proj-a".into()),
                    grant: Some(inactive),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(error.code, MemoryError::SCOPE_DENIED);
        let wrong_from = MemoryGrant::read_only("grant-4", "proj-x", "proj-a");
        let error = store
            .search(
                &project_b,
                SearchRequest {
                    scope: Some("project:proj-a".into()),
                    grant: Some(wrong_from),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(error.code, MemoryError::SCOPE_DENIED);
    }

    #[test]
    fn injection_respects_budgets_and_isolates_projects() {
        let (dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");
        let project_b = MemoryCaller::project("b-session", "proj-b");

        fs::create_dir_all(store.root()).unwrap();
        fs::write(store.root().join("MEMORY.md"), "核心".repeat(2000)).unwrap();
        fs::write(store.root().join("USER.md"), "用户偏好".repeat(1000)).unwrap();
        fs::write(store.root().join("RULES.md"), "铁律".repeat(500)).unwrap();
        let personal_session = store.root().join("sessions").join("personal-1");
        fs::create_dir_all(&personal_session).unwrap();
        fs::write(personal_session.join("active-work.md"), "在办".repeat(1000)).unwrap();

        let injected = store.injection(&personal).unwrap();
        let tokens = super::estimate_tokens_line(&injected);
        assert!(
            tokens <= MEMORY_INJECT_BUDGET_PERSONAL_TOKENS,
            "personal injection is {tokens} tokens"
        );
        assert!(injected.contains("### 核心记忆"));
        assert!(injected.contains("### 用户档案"));
        assert!(injected.contains("### 工作台账"));
        assert!(injected.contains("### 索引提示") || injected.contains("memory_search"));
        assert!(injected.contains(TRUNCATED_NOTE));

        // Project memory is written into its own subtree and never injected
        // into Personal or another project.
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "A 项目秘密架构".into(),
                    topic: Some("architecture".into()),
                    title: Some("架构".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        fs::write(
            store.project_dir("proj-a").join("MEMORY.md"),
            "项目A核心".repeat(1000),
        )
        .unwrap();
        let project_session = store
            .project_dir("proj-a")
            .join("sessions")
            .join("a-session");
        fs::create_dir_all(&project_session).unwrap();
        fs::write(project_session.join("active-work.md"), "项目A台账".repeat(500)).unwrap();

        let injected_a = store.injection(&project_a).unwrap();
        let tokens_a = super::estimate_tokens_line(&injected_a);
        assert!(
            tokens_a <= MEMORY_INJECT_BUDGET_PROJECT_TOKENS,
            "project injection is {tokens_a} tokens"
        );
        assert!(injected_a.contains("### 项目记忆"));
        assert!(injected_a.contains("### 用户档案（只读）"));
        assert!(injected_a.contains("### 工作台账"));
        // Project A gets its own core, not global MEMORY.md.
        assert!(injected_a.contains("项目A核心"));
        assert!(!injected_a.contains("核心核心核心"));

        let injected_b = store.injection(&project_b).unwrap();
        assert!(!injected_b.contains("项目A核心"));
        assert!(!injected_b.contains("架构"));

        let injected_personal = store.injection(&personal).unwrap();
        assert!(!injected_personal.contains("项目A核心"));
        assert!(!injected_personal.contains("A 项目秘密架构"));

        // Empty store injects nothing (keeps the prompt prefix stable).
        let empty_dir = tempfile::tempdir().unwrap();
        let empty = MemoryStore::new(empty_dir.path().join("memory"));
        assert_eq!(empty.injection(&personal).unwrap(), "");
        let _ = dir;
    }

    #[test]
    fn archive_and_summary_hooks_write_to_own_scope() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");
        let worker = MemoryCaller::worker("w-session");

        let messages = json!([
            {"role": "user", "content": "把登录页改成记住我"},
            {"role": "assistant", "content": [{"type": "text", "text": "好的，先看 auth 模块"}]}
        ]);
        let archive = store.archive_compaction(&personal, &messages).unwrap();
        let relative = archive
            .strip_prefix(store.root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        assert!(
            relative.starts_with("sessions/personal-1/compaction-archive/0001-"),
            "archive path {relative}"
        );
        let text = fs::read_to_string(&archive).unwrap();
        assert!(text.contains("把登录页改成记住我"));
        assert!(text.contains("好的，先看 auth 模块"));

        // A second compaction gets the next sequence number.
        let second = store.archive_compaction(&personal, &messages).unwrap();
        assert!(second.file_name().unwrap().to_string_lossy().starts_with("0002-"));

        // Archive search stays inside the caller's own session archive.
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "记住我".into(),
                    scope: Some("archive".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].scope, "archive");
        assert!(hits[0].file.starts_with("sessions/personal-1/compaction-archive/"));

        // Project lead archives land under the project subtree.
        let project_archive = store.archive_compaction(&project_a, &messages).unwrap();
        let project_relative = project_archive
            .strip_prefix(store.root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        assert!(
            project_relative.starts_with("projects/proj-a/sessions/a-session/compaction-archive/"),
            "project archive path {project_relative}"
        );

        // record_summary writes summary.md + active-work.md and indexes a session entry.
        let summary = store.record_summary(&project_a, "目标：记住我；下一步：改 token 过期").unwrap();
        assert_eq!(summary.file_name().unwrap(), "summary.md");
        let session_dir = store
            .project_dir("proj-a")
            .join("sessions")
            .join("a-session");
        assert!(session_dir.join("active-work.md").exists());
        let injected = store.injection(&project_a).unwrap();
        assert!(injected.contains("记住我"));
        let indexed = store
            .search(
                &project_a,
                SearchRequest {
                    query: "记住我".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            indexed.iter().any(|hit| hit.kind == "summary" && hit.file == "sessions/a-session/summary.md"),
            "summary entry indexed: {indexed:?}"
        );

        // Workers cannot archive or record summaries.
        assert_eq!(
            store.archive_compaction(&worker, &messages).unwrap_err().code,
            MemoryError::SCOPE_DENIED
        );
        assert_eq!(
            store.record_summary(&worker, "x").unwrap_err().code,
            MemoryError::SCOPE_DENIED
        );
    }

    #[test]
    fn promotion_candidates_dedupe_promote_and_audit() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");
        let project_b = MemoryCaller::project("b-session", "proj-b");

        let saved_a = store
            .save(
                &project_a,
                SaveRequest {
                    text: "发布前跑全量测试".into(),
                    topic: Some("lessons".into()),
                    title: Some("发布前跑全量测试".into()),
                    tags: vec!["testing".into(), "release".into()],
                    kind: Some("rule".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let candidate_id = saved_a.candidate_id.clone().expect("candidate created");
        let candidates = store.candidates(&personal, None, None).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].status, "pending");
        assert_eq!(candidates[0].source_projects, vec!["proj-a"]);
        assert_eq!(candidates[0].confidence, 0.5);

        // Project sessions cannot list or promote candidates.
        assert_eq!(
            store.candidates(&project_a, None, None).unwrap_err().code,
            MemoryError::SCOPE_DENIED
        );
        assert_eq!(
            store
                .promote(
                    &project_a,
                    PromoteRequest {
                        candidate_id: candidate_id.clone(),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::SCOPE_DENIED
        );

        // Same key from the same project merges (recurrence) without duplicating.
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "发布前跑全量测试".into(),
                    topic: Some("lessons".into()),
                    title: Some("发布前跑全量测试".into()),
                    tags: vec!["release".into(), "testing".into()],
                    kind: Some("rule".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let candidates = store.candidates(&personal, None, None).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].recurrence_count, 2);

        // Same key from a second project merges and raises confidence.
        store
            .save(
                &project_b,
                SaveRequest {
                    text: "发布前跑全量测试".into(),
                    topic: Some("lessons".into()),
                    title: Some("发布前跑全量测试".into()),
                    tags: vec!["testing".into(), "release".into()],
                    kind: Some("rule".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let candidates = store.candidates(&personal, None, None).unwrap();
        assert_eq!(candidates.len(), 1);
        let merged = &candidates[0];
        assert_eq!(merged.source_projects.len(), 2);
        assert_eq!(merged.distinct_projects_count, 2);
        // 0.5 + 0.15 (2 projects) + 0.10 (2 repeats) = 0.75
        assert!((merged.confidence - 0.75).abs() < 1e-9, "confidence {}", merged.confidence);

        // Promote writes global memory with provenance, backup and audit.
        let promoted = store
            .promote(
                &personal,
                PromoteRequest {
                    candidate_id: candidate_id.clone(),
                    target: Some("topics/lessons".into()),
                    edits: None,
                    resolution: None,
                },
            )
            .unwrap();
        assert_eq!(promoted.file, "topics/lessons.md");
        let lessons = fs::read_to_string(store.root().join("topics").join("lessons.md")).unwrap();
        assert!(lessons.contains("发布前跑全量测试"));
        assert!(lessons.contains("copie-meta"));
        assert!(lessons.contains("proj-a"));
        assert!(lessons.contains("proj-b"));
        assert!(lessons.contains(&candidate_id));
        let backup_dir = store.root().join("backups");
        assert!(backup_dir.is_dir());
        let audit = fs::read_to_string(store.root().join("promotion").join("audit.log")).unwrap();
        assert!(audit.contains("\"promote\""));

        // Source project entries are marked promoted.
        let project_lessons = fs::read_to_string(
            store.project_dir("proj-a").join("topics").join("lessons.md"),
        )
        .unwrap();
        assert!(project_lessons.contains(&promoted.entry_id));

        // The promoted global entry is searchable and no longer pending.
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "全量测试".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(hits.iter().any(|hit| hit.id == promoted.entry_id));
        assert!(store.candidates(&personal, None, None).unwrap().is_empty());
        assert!(matches!(
            store.promote(
                &personal,
                PromoteRequest {
                    candidate_id: candidate_id.clone(),
                    ..Default::default()
                },
            ),
            Err(MemoryError { code: MemoryError::INVALID, .. })
        ));

        // Reject path.
        let saved_reject = store
            .save(
                &project_a,
                SaveRequest {
                    text: "项目特定做法".into(),
                    topic: Some("lessons".into()),
                    title: Some("项目特定做法".into()),
                    kind: Some("lesson".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let reject_id = saved_reject.candidate_id.unwrap();
        store.reject(&personal, &reject_id, Some("太项目特定")).unwrap();
        assert!(store.candidates(&personal, None, None).unwrap().is_empty());

        // Feedback adjusts confidence and downgrades after repeated negatives.
        store.feedback(&personal, &promoted.entry_id, "helpful", None).unwrap();
        let lessons = fs::read_to_string(store.root().join("topics").join("lessons.md")).unwrap();
        assert!(lessons.contains("\"confidence\":0.85"), "helpful raises confidence: {lessons}");
        store.feedback(&personal, &promoted.entry_id, "wrong", None).unwrap();
        store.feedback(&personal, &promoted.entry_id, "wrong", None).unwrap();
        let lessons = fs::read_to_string(store.root().join("topics").join("lessons.md")).unwrap();
        assert!(lessons.contains("\"status\":\"probation\""));

        // Demote hides the entry from default search.
        store.demote(&personal, &promoted.entry_id, Some("过期")).unwrap();
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "全量测试".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!hits.iter().any(|hit| hit.id == promoted.entry_id));
        assert_eq!(
            store.demote(&project_a, &promoted.entry_id, None).unwrap_err().code,
            MemoryError::SCOPE_DENIED
        );

        // Secrets never reach memory or candidates.
        let secret = store
            .save(
                &project_a,
                SaveRequest {
                    text: "api key is sk-abcdef123456".into(),
                    kind: Some("lesson".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(secret.code, MemoryError::SECRET_REFUSED);
    }

    #[test]
    fn search_scores_filters_and_limits() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");

        for index in 0..25 {
            store
                .save(
                    &personal,
                    SaveRequest {
                        text: format!("构建发布检查项 {index}"),
                        topic: Some("release".into()),
                        title: Some(format!("发布检查 {index}")),
                        tags: vec!["release".into()],
                        importance: Some(3),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        store
            .save(
                &personal,
                SaveRequest {
                    text: "构建发布检查项 特别重要".into(),
                    topic: Some("release".into()),
                    title: Some("构建发布".into()),
                    pinned: true,
                    ..Default::default()
                },
            )
            .unwrap();

        // Default limit 8, explicit cap 20.
        let default_hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "发布检查".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(default_hits.len(), MEMORY_SEARCH_DEFAULT_LIMIT);
        let capped = store
            .search(
                &personal,
                SearchRequest {
                    query: "发布检查".into(),
                    limit: Some(100),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(capped.len(), MEMORY_SEARCH_MAX_LIMIT);
        assert!(capped[0].summary.chars().count() <= MEMORY_SUMMARY_MAX_CHARS);

        // Kind filter.
        let none = store
            .search(
                &personal,
                SearchRequest {
                    query: "发布检查".into(),
                    kind: Some("lesson".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(none.is_empty());

        // Cross-scope Personal search labels project hits.
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "发布检查在项目 A 的特殊步骤".into(),
                    topic: Some("release".into()),
                    title: Some("项目A发布".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let all = store
            .search(
                &personal,
                SearchRequest {
                    query: "特殊步骤".into(),
                    scope: Some("all".into()),
                    limit: Some(20),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(all.iter().any(|hit| hit.scope == "project:proj-a"));
        let all_global = store
            .search(
                &personal,
                SearchRequest {
                    query: "发布检查".into(),
                    scope: Some("all".into()),
                    limit: Some(20),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(all_global.iter().any(|hit| hit.scope == "global"));
    }

    #[test]
    fn read_enforces_paths_heading_and_budget() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");

        store
            .save(
                &personal,
                SaveRequest {
                    text: "第一段内容".into(),
                    topic: Some("guide".into()),
                    title: Some("段落一".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &personal,
                SaveRequest {
                    text: "第二段内容".into(),
                    topic: Some("guide".into()),
                    title: Some("段落二".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &personal,
                SaveRequest {
                    text: "长内容".repeat(120),
                    topic: Some("long".into()),
                    title: Some("长条目".into()),
                    ..Default::default()
                },
            )
            .unwrap();

        // Heading selection.
        let read = store
            .read(
                &personal,
                ReadRequest {
                    file: "topics/guide.md".into(),
                    heading: Some("段落二".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(read.text.contains("第二段内容"));
        assert!(!read.text.contains("第一段内容"));
        assert_eq!(read.heading.as_deref(), Some("段落二"));

        // Missing heading and missing file.
        assert_eq!(
            store
                .read(
                    &personal,
                    ReadRequest {
                        file: "topics/guide.md".into(),
                        heading: Some("不存在".into()),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::NOT_FOUND
        );
        assert_eq!(
            store
                .read(
                    &personal,
                    ReadRequest {
                        file: "topics/none.md".into(),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::NOT_FOUND
        );

        // Path traversal and absolute paths are denied.
        for file in ["../MEMORY.md", "/etc/passwd", "topics/../../x.md", "C:\\x.md", "~/x.md"] {
            let error = store
                .read(
                    &personal,
                    ReadRequest {
                        file: file.into(),
                        ..Default::default()
                    },
                )
                .unwrap_err();
            assert_eq!(error.code, MemoryError::SCOPE_DENIED, "file {file}");
        }

        // Over-budget reads truncate with an offset for continuation.
        let first = store
            .read(
                &personal,
                ReadRequest {
                    file: "topics/long.md".into(),
                    limit: Some(100),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(first.truncated);
        assert!(first.tokens <= 100);
        assert!(first.next_offset.is_some());
        let offset = first.next_offset.unwrap();
        let second = store
            .read(
                &personal,
                ReadRequest {
                    file: "topics/long.md".into(),
                    offset: Some(offset),
                    limit: Some(100),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!second.text.is_empty());

        // Project sessions read global files read-only and their own files.
        fs::write(store.root().join("USER.md"), "用户偏好：中文").unwrap();
        let global = store
            .read(
                &project_a,
                ReadRequest {
                    file: "USER.md".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(global.text.contains("用户偏好：中文"));
        let foreign = store
            .read(
                &project_a,
                ReadRequest {
                    file: "projects/proj-b/MEMORY.md".into(),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(foreign.code, MemoryError::SCOPE_AUTH_REQUIRED);
    }

    #[test]
    fn entry_validation_update_forget_and_topics() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("a-session", "proj-a");

        // Empty and over-long entries are rejected.
        assert_eq!(
            store
                .save(
                    &personal,
                    SaveRequest {
                        text: "   ".into(),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::INVALID
        );
        let long = "长".repeat(MEMORY_ENTRY_MAX_CHARS + 1);
        assert_eq!(
            store
                .save(
                    &personal,
                    SaveRequest {
                        text: long,
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
            MemoryError::INVALID
        );
        for secret in [
            "sk-123456",
            "ghp_abcdef",
            "password=123",
            "密码是 123456",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            assert_eq!(
                store
                    .save(
                        &personal,
                        SaveRequest {
                            text: secret.into(),
                            ..Default::default()
                        },
                    )
                    .unwrap_err()
                    .code,
                MemoryError::SECRET_REFUSED,
                "secret {secret}"
            );
        }

        let saved = store
            .save(
                &personal,
                SaveRequest {
                    text: "偏好：中文回复".into(),
                    topic: Some("preferences".into()),
                    title: Some("语言偏好".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let updated = store
            .update(
                &personal,
                UpdateRequest {
                    id: saved.id.clone(),
                    text: Some("偏好：中文回复，结论先行".into()),
                    importance: Some(3),
                    ..Default::default()
                },
            );
        assert!(updated.is_ok());
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "结论先行".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].importance, 3);

        // Topics listing.
        let topics = store.topics(&personal, None).unwrap();
        assert!(topics.iter().any(|topic| topic.path == "topics/preferences.md"));

        // Project topics stay private.
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "项目 A 主题".into(),
                    topic: Some("architecture".into()),
                    title: Some("架构".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let project_topics = store.topics(&project_a, None).unwrap();
        assert!(project_topics.iter().any(|topic| topic.heading == "架构"));
        let personal_topics = store.topics(&personal, None).unwrap();
        assert!(!personal_topics.iter().any(|topic| topic.heading == "架构"));

        // Forget removes the entry from search and files.
        store.forget(&personal, &saved.id).unwrap();
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "结论先行".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(hits.is_empty());
        assert_eq!(
            store.forget(&personal, &saved.id).unwrap_err().code,
            MemoryError::NOT_FOUND
        );
    }

    #[test]
    fn contract_json_wrappers_validate_and_serialize() {
        let (dir, store) = store();
        let personal = Caller {
            role: "personal".into(),
            session_id: "personal-1".into(),
            project_id: None,
            root: None,
        };
        let project_a = Caller {
            role: "project".into(),
            session_id: "a-session".into(),
            project_id: Some("proj-a".into()),
            root: Some("/repo/a".into()),
        };
        let project_b = Caller {
            role: "project".into(),
            session_id: "b-session".into(),
            project_id: Some("proj-b".into()),
            root: Some("/repo/b".into()),
        };
        let worker = Caller {
            role: "worker".into(),
            session_id: "w-session".into(),
            project_id: None,
            root: None,
        };

        // Save returns the entry shape and writes into the caller's scope.
        let saved = save_at(
            &store,
            &project_a,
            &json!({
                "text": "登录接口兼容旧 token",
                "topic": "interfaces",
                "title": "登录接口",
                "tags": ["auth"]
            }),
        )
        .unwrap();
        assert_eq!(saved["scope"], "project:proj-a");
        assert_eq!(saved["file"], "topics/interfaces.md");
        let entry_id = saved["id"].as_str().unwrap().to_string();

        // Search and read round trip.
        let hits = search_at(&store, &project_a, &json!({"query": "旧 token"})).unwrap();
        assert_eq!(hits["hits"].as_array().unwrap().len(), 1);
        assert_eq!(hits["hits"][0]["scope"], "project:proj-a");
        let read = read_at(&store, &project_a, &json!({"file": "topics/interfaces.md"})).unwrap();
        assert!(read["text"].as_str().unwrap().contains("旧 token"));
        assert_eq!(read["truncated"], false);

        // Cross-project read needs a resolved grant object.
        let no_grant = search_at(
            &store,
            &project_b,
            &json!({"query": "旧 token", "scope": "project:proj-a"}),
        )
        .unwrap_err();
        assert!(no_grant.starts_with("E_SCOPE_AUTH_REQUIRED: "), "{no_grant}");
        let unresolved = search_at(
            &store,
            &project_b,
            &json!({"query": "旧 token", "scope": "project:proj-a", "grant_id": "grant-1"}),
        )
        .unwrap_err();
        assert!(unresolved.starts_with("E_SCOPE_AUTH_REQUIRED: "), "{unresolved}");
        let granted = search_at(
            &store,
            &project_b,
            &json!({
                "query": "旧 token",
                "scope": "project:proj-a",
                "grant": {
                    "grant_id": "grant-1",
                    "from_project_id": "proj-b",
                    "target_project_id": "proj-a",
                    "active": true,
                    "include": ["MEMORY.md", "topics/", "archive/"]
                }
            }),
        )
        .unwrap();
        assert_eq!(granted["hits"].as_array().unwrap().len(), 1);
        let grant_read = read_at(
            &store,
            &project_b,
            &json!({
                "file": "project:proj-a/topics/interfaces.md",
                "grant": {
                    "grant_id": "grant-1",
                    "from_project_id": "proj-b",
                    "target_project_id": "proj-a",
                    "active": true
                }
            }),
        )
        .unwrap();
        assert!(grant_read["text"].as_str().unwrap().contains("旧 token"));

        // Worker errors are E_SCOPE_DENIED strings with JSON payload.
        let denied = search_at(&store, &worker, &json!({"query": "旧 token"})).unwrap_err();
        assert!(denied.starts_with("E_SCOPE_DENIED: "), "{denied}");
        assert!(denied.contains("\"error\":\"E_SCOPE_DENIED\""));
        assert_eq!(inject_block_at(&store, &worker), "");
        assert!(inject_block_at(&store, &personal).is_empty());

        // Update and forget.
        update_at(
            &store,
            &project_a,
            &json!({"id": entry_id, "text": "登录接口兼容旧 token 与刷新"}),
        )
        .unwrap();
        let read = read_at(&store, &project_a, &json!({"file": "topics/interfaces.md"})).unwrap();
        assert!(read["text"].as_str().unwrap().contains("刷新"));

        // Promotion queue via promote_candidates: hint -> candidates -> promote.
        let hinted = save_at(
            &store,
            &project_a,
            &json!({
                "text": "发布前跑全量测试",
                "topic": "lessons",
                "title": "发布前跑全量测试",
                "tags": ["testing"],
                "kind": "rule",
                "promote_hint": true
            }),
        )
        .unwrap();
        let candidate_id = hinted["candidate_id"].as_str().unwrap().to_string();
        let listed = promote_candidates_at(&store, &personal, &json!({})).unwrap();
        assert_eq!(listed["candidates"].as_array().unwrap().len(), 1);
        let listed = promote_candidates_at(
            &store,
            &personal,
            &json!({"action": "candidates", "kind": "rule"}),
        )
        .unwrap();
        assert_eq!(listed["candidates"][0]["candidate_id"], candidate_id);
        let rejected_by_project = promote_candidates_at(&store, &project_a, &json!({})).unwrap_err();
        assert!(rejected_by_project.starts_with("E_SCOPE_DENIED: "));
        let promoted = promote_candidates_at(
            &store,
            &personal,
            &json!({"action": "promote", "candidate_id": candidate_id, "target": "topics/lessons"}),
        )
        .unwrap();
        assert_eq!(promoted["file"], "topics/lessons.md");
        let promoted_id = promoted["entry_id"].as_str().unwrap().to_string();
        promote_candidates_at(
            &store,
            &personal,
            &json!({"action": "feedback", "entry_id": promoted_id, "signal": "helpful"}),
        )
        .unwrap();
        promote_candidates_at(
            &store,
            &personal,
            &json!({"action": "demote", "entry_id": promoted_id, "reason": "过期"}),
        )
        .unwrap();

        // Compaction hooks.
        archive_before_compact_at(
            &store,
            &project_a,
            &json!({"messages": [{"role": "user", "content": "记住我"}]}),
        )
        .unwrap();
        write_compact_summary_at(&store, &project_a, &json!({"summary": "摘要内容"})).unwrap();
        assert!(
            write_compact_summary_at(&store, &project_a, &json!({"summary": "  "}))
                .unwrap_err()
                .starts_with("E_INVALID: ")
        );
        assert!(archive_before_compact_at(&store, &worker, &json!({})).is_err());
        let injected = inject_block_at(&store, &project_a);
        assert!(injected.contains("摘要内容"), "injection: {injected}");

        forget_at(&store, &project_a, &json!({"id": entry_id})).unwrap();
        let hits = search_at(&store, &project_a, &json!({"query": "旧 token"})).unwrap();
        assert!(hits["hits"].as_array().unwrap().is_empty());

        // Test-integrity audit is append-only JSONL with timestamps.
        let audit_dir = dir.path().join("audit");
        audit_test_integrity_at(
            &audit_dir,
            &json!({"event": "reject", "code": "E_TEST_INTEGRITY", "session_id": "a-session"}),
        );
        audit_test_integrity_at(
            &audit_dir,
            &json!({"event": "reject", "code": "E_TEST_EVIDENCE_REQUIRED"}),
        );
        let log = fs::read_to_string(audit_dir.join("test_integrity.jsonl")).unwrap();
        let lines: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["code"], "E_TEST_INTEGRITY");
        assert!(lines[0]["ts_ms"].as_i64().unwrap() > 0);
        assert_eq!(lines[1]["code"], "E_TEST_EVIDENCE_REQUIRED");
    }
    #[test]
    fn save_routes_user_rules_memory_and_upserts_same_key() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project = MemoryCaller::project("lead-1", "proj-a");

        let user = store
            .save(
                &personal,
                SaveRequest {
                    text: "回答先给结论，再给依据".into(),
                    topic: Some("user".into()),
                    title: Some("回答风格".into()),
                    kind: Some("preference".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(user.file, "USER.md");
        let rules = store
            .save(
                &personal,
                SaveRequest {
                    text: "删除文件前先确认".into(),
                    topic: Some("rules".into()),
                    title: Some("删除规则".into()),
                    kind: Some("rule".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rules.file, "RULES.md");
        // Preference + confirmed_by=user also routes to USER.md without an explicit topic.
        let confirmed = store
            .save(
                &personal,
                SaveRequest {
                    text: "默认使用中文回复".into(),
                    title: Some("语言偏好".into()),
                    kind: Some("preference".into()),
                    confirmed_by: Some("user".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(confirmed.file, "USER.md");

        // Same key updates in place rather than appending duplicates.
        let first = store
            .save(
                &personal,
                SaveRequest {
                    text: "第一版：回答简洁".into(),
                    key: Some("pref-concise".into()),
                    topic: Some("user".into()),
                    title: Some("简洁偏好".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let cutoff = now_ms();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = store
            .save(
                &personal,
                SaveRequest {
                    text: "第二版：回答先结论后依据".into(),
                    key: Some("pref-concise".into()),
                    topic: Some("user".into()),
                    title: Some("简洁偏好".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_ne!(first.id, second.id);
        let user_file = fs::read_to_string(store.root().join("USER.md")).unwrap();
        assert!(user_file.contains("第二版"));
        // Superseded history stays on disk, never silently overwritten.
        assert!(user_file.contains("第一版"));
        assert!(user_file.contains("superseded"));
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "简洁偏好".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            hits.iter().filter(|hit| hit.heading == "简洁偏好").count(),
            1
        );
        assert_eq!(hits[0].id, second.id);
        let old_hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "第一版".into(),
                    as_of_ms: Some(cutoff),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(old_hits.iter().any(|hit| hit.id == first.id));

        // Moving the same key to another topic supersedes the old file too.
        let moved = store
            .save(
                &personal,
                SaveRequest {
                    text: "第三版：迁移到 topics".into(),
                    key: Some("pref-concise".into()),
                    topic: Some("style".into()),
                    title: Some("简洁偏好".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(moved.file, "topics/style.md");
        let moved_hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "简洁偏好".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            moved_hits
                .iter()
                .filter(|hit| hit.heading == "简洁偏好")
                .count(),
            1
        );
        assert_eq!(moved_hits[0].id, moved.id);

        // Project pinned entries go to the project's own MEMORY.md.
        let pinned = store
            .save(
                &project,
                SaveRequest {
                    text: "项目A：先写测试再改实现".into(),
                    pinned: true,
                    title: Some("项目铁律".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(pinned.file, "MEMORY.md");
        let project_memory = fs::read_to_string(store.project_dir("proj-a").join("MEMORY.md")).unwrap();
        assert!(project_memory.contains("先写测试"));

        // Deprecated and expired entries are excluded from injection; metadata is stripped.
        let injected = store.injection(&personal).unwrap();
        assert!(injected.contains("回答先给结论"));
        assert!(injected.contains("删除文件前先确认"));
        assert!(!injected.contains("第一版：回答简洁"));
        assert!(!injected.contains("第二版：回答先结论后依据"));
        assert!(injected.contains("简洁偏好"));
        assert!(!injected.contains("copie-meta"));
        store
            .update(
                &personal,
                UpdateRequest {
                    id: second.id.clone(),
                    status: Some("deprecated".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &personal,
                SaveRequest {
                    text: "临时偏好：明天失效".into(),
                    title: Some("临时".into()),
                    expires_at_ms: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        let injected = store.injection(&personal).unwrap();
        assert!(!injected.contains("第二版：回答先结论后依据"));
        assert!(!injected.contains("临时偏好"));
        assert!(!injected.contains("copie-meta"));
    }

    #[test]
    fn project_injection_has_rules_and_hint_and_personal_all_sees_project_progress() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project = MemoryCaller::project("lead-1", "proj-a");
        store
            .save(
                &personal,
                SaveRequest {
                    text: "所有项目都不得跳过测试".into(),
                    topic: Some("rules".into()),
                    title: Some("全局测试规则".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &project,
                SaveRequest {
                    text: "项目A使用事件总线通信".into(),
                    topic: Some("architecture".into()),
                    title: Some("项目A架构".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .record_summary(&project, "项目A秘密摘要：迁移尚未完成")
            .unwrap();
        let injected = store.injection(&project).unwrap();
        assert!(injected.contains("### 规则（只读）"));
        assert!(injected.contains("所有项目都不得跳过测试"));
        assert!(injected.contains("### 索引提示"));
        assert!(injected.contains("项目A架构"));

        // Personal can see project progress/topics across projects...
        let topic_hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "事件总线".into(),
                    scope: Some("all".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(topic_hits.iter().any(|hit| hit.scope == "project:proj-a"));
        // Personal also sees project session summaries for cross-project progress.
        let progress_hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "秘密摘要".into(),
                    scope: Some("all".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(progress_hits.iter().any(|hit| hit.scope.starts_with("project:proj-a")));
    }

    #[test]
    fn compaction_archive_redacts_secrets_and_stays_bounded() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let messages = json!([
            {"role": "user", "content": "配置里 api_key=sk-verysecret123 不要外传"},
            {"role": "assistant", "content": "好的，已检查登录流程"}
        ]);
        let archive = store.archive_compaction(&personal, &messages).unwrap();
        let text = fs::read_to_string(&archive).unwrap();
        assert!(!text.contains("sk-verysecret123"));
        assert!(text.contains("已脱敏"));
        assert!(text.contains("已检查登录流程"));

        let archive_dir = store
            .root()
            .join("sessions")
            .join("personal-1")
            .join("compaction-archive");
        for _ in 0..(MEMORY_ARCHIVE_MAX_FILES + 3) {
            store.archive_compaction(&personal, &messages).unwrap();
        }
        let count = fs::read_dir(&archive_dir).unwrap().count();
        assert!(count <= MEMORY_ARCHIVE_MAX_FILES, "archive files: {count}");
    }

    #[test]
    fn summary_capture_creates_candidates_without_llm_and_search_usage_persists() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project = MemoryCaller::project("lead-1", "proj-a");
        store
            .record_summary(
                &project,
                "## 目标\n完成登录改造\n## 待保存事实\n- [decision] 登录接口保留旧 token 兼容\n- [rule] 禁止在日志打印密码\n## 可晋升候选\n- [lesson] 跨项目接口先读契约",
            )
            .unwrap();
        let candidates = store.candidates(&personal, None, None).unwrap();
        assert_eq!(candidates.len(), 3);
        assert!(candidates.iter().all(|candidate| candidate.origin == "capture"));
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.kind == "decision" && candidate.target_scope == "project:proj-a")
        );
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.trigger == "compaction_promotion")
        );

        // Search usage counters are persisted and preserved across index rebuilds.
        store
            .save(
                &project,
                SaveRequest {
                    text: "登录接口兼容旧 token".into(),
                    topic: Some("interfaces".into()),
                    title: Some("登录接口".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let hits = store
            .search(
                &project,
                SearchRequest {
                    query: "旧 token".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(hits.iter().any(|hit| hit.heading == "登录接口"));
        let index_path = store.project_dir("proj-a").join("index.json");
        let index: Value = serde_json::from_str(&fs::read_to_string(&index_path).unwrap()).unwrap();
        let entry = index["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["heading"] == "登录接口")
            .unwrap();
        assert_eq!(entry["use_count"], 1);
        assert!(entry["last_used_at_ms"].as_i64().is_some());

        // Another write rebuilds the index; the usage counters survive.
        store
            .save(
                &project,
                SaveRequest {
                    text: "接口错误统一返回 code/message".into(),
                    topic: Some("interfaces".into()),
                    title: Some("错误格式".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let index: Value = serde_json::from_str(&fs::read_to_string(&index_path).unwrap()).unwrap();
        let entry = index["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["heading"] == "登录接口")
            .unwrap();
        assert_eq!(entry["use_count"], 1);
    }

    #[test]
    fn keywords_doctor_and_hardened_secret_checks() {
        let (_dir, store) = store();
        let root = store.root().to_path_buf();
        let personal = MemoryCaller::personal("personal-1");

        // Full-body detail beyond the 200-char summary is still searchable via
        // deterministic keywords (no LLM/embedding).
        let long_body = format!("开头说明 {} uniqueterm42", "填充内容 ".repeat(70));
        store
            .save(
                &personal,
                SaveRequest {
                    text: long_body,
                    topic: Some("topics".into()),
                    title: Some("长记录".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "uniqueterm42".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].heading, "长记录");

        // JWT / URL credentials are rejected as secrets; control/bidi as invalid.
        for bad in [
            "token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijklmnop",
            "postgres://user:pass@example.com/db",
        ] {
            let error = store
                .save(
                    &personal,
                    SaveRequest {
                        text: bad.into(),
                        ..Default::default()
                    },
                )
                .unwrap_err();
            assert_eq!(error.code, MemoryError::SECRET_REFUSED);
        }
        let error = store
            .save(
                &personal,
                SaveRequest {
                    text: "normal\u{202e}reversed".into(),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(error.code, MemoryError::INVALID);

        let healthy = store.doctor(&personal, Some("global")).unwrap();
        assert_eq!(healthy["ok"], true);
        // Corrupt metadata is reported, not silently repaired.
        let corrupt = root.join("topics").join("corrupt.md");
        fs::write(
            &corrupt,
            "## broken\n<!-- copie-meta: {not json} -->\nbody\n",
        )
        .unwrap();
        let report = store.doctor(&personal, Some("global")).unwrap();
        assert_eq!(report["ok"], false);
        assert!(report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "invalid_meta"));
    }

    #[test]
    fn auto_recall_benchmark_finds_topics_within_budget_and_isolates_projects() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("lead-a", "proj-a");
        let project_b = MemoryCaller::project("lead-b", "proj-b");

        // Core USER.md entries are already injected; auto recall must not duplicate them.
        store
            .save(
                &personal,
                SaveRequest {
                    text: "回答先给结论".into(),
                    topic: Some("user".into()),
                    title: Some("回答风格".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        // Filler topics push the relevant topic out of the 20-title index hint.
        for index in 0..24 {
            store
                .save(
                    &personal,
                    SaveRequest {
                        text: format!("填充记录 {index}"),
                        topic: Some(format!("filler{index}")),
                        title: Some(format!("填充{index:02}")),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        store
            .save(
                &personal,
                SaveRequest {
                    text: "发布前必须先跑 smoke 测试".into(),
                    topic: Some("deployment".into()),
                    title: Some("部署约定".into()),
                    tags: vec!["deploy".into(), "release".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &personal,
                SaveRequest {
                    text: "数据库迁移前先备份".into(),
                    topic: Some("database".into()),
                    title: Some("数据库迁移".into()),
                    tags: vec!["db".into(), "backup".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &project_a,
                SaveRequest {
                    text: "登录接口兼容旧 token".into(),
                    topic: Some("interfaces".into()),
                    title: Some("登录接口".into()),
                    tags: vec!["auth".into(), "api".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save(
                &project_b,
                SaveRequest {
                    text: "设置页使用胶囊按钮".into(),
                    topic: Some("ui".into()),
                    title: Some("设置页".into()),
                    ..Default::default()
                },
            )
            .unwrap();

        let hint = store
            .index_hint(&personal, MemoryScope::Global, MEMORY_INDEX_HINT_BUDGET_TOKENS)
            .unwrap();
        assert!(!hint.contains("部署约定"), "index hint is truncated by filler titles");

        let recall = store
            .auto_recall(&personal, "发布前 smoke 测试需要做什么")
            .unwrap();
        assert!(recall.contains("部署约定"), "{recall}");
        assert!(recall.contains("发布前必须先跑 smoke 测试"), "{recall}");
        assert!(!recall.contains("数据库迁移"), "{recall}");
        assert!(!recall.contains("回答风格"), "{recall}");
        assert!(
            estimate_tokens_line(&recall) <= MEMORY_RECALL_BUDGET_TOKENS,
            "recall exceeds budget: {} tokens",
            estimate_tokens_line(&recall)
        );

        let db = store
            .auto_recall(&personal, "数据库迁移注意什么")
            .unwrap();
        assert!(db.contains("数据库迁移"), "{db}");
        assert!(!db.contains("部署约定"), "{db}");

        let project_recall = store
            .auto_recall(&project_a, "登录接口 token 兼容")
            .unwrap();
        assert!(project_recall.contains("登录接口"), "{project_recall}");
        assert!(!project_recall.contains("设置页"), "{project_recall}");

        // Project isolation: project B's topic is never auto-recalled for project A.
        let isolated = store.auto_recall(&project_a, "设置页胶囊按钮").unwrap();
        assert!(!isolated.contains("设置页"), "{isolated}");

        // Greetings / continuations with no meaningful terms do not inject noise.
        assert!(store.auto_recall(&personal, "继续").unwrap().is_empty());
        assert!(store
            .auto_recall(&personal, "回答先给结论")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn consolidate_dry_run_apply_is_scoped_reversible_and_expires_stale_candidates() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project = MemoryCaller::project("lead-1", "proj-a");
        let worker = MemoryCaller::worker("worker-1");

        let expired = store
            .save(
                &personal,
                SaveRequest {
                    text: "临时规则：过期后不再有效".into(),
                    topic: Some("temporary".into()),
                    title: Some("临时规则".into()),
                    expires_at_ms: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        let project_expired = store
            .save(
                &project,
                SaveRequest {
                    text: "项目临时约定：过期后不再有效".into(),
                    topic: Some("temporary".into()),
                    title: Some("项目临时约定".into()),
                    expires_at_ms: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        // A stale pending candidate in the promotion queue.
        let project_live = store
            .save(
                &project,
                SaveRequest {
                    text: "项目经验：迁移前先备份".into(),
                    topic: Some("lessons".into()),
                    title: Some("迁移经验".into()),
                    kind: Some("lesson".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(project_live.candidate_id.is_some());
        let mut candidates = store.load_candidates().unwrap();
        for candidate in &mut candidates.candidates {
            candidate.updated_at_ms = now_ms() - 61 * 86_400_000;
        }
        store.save_candidates(&mut candidates).unwrap();

        // Project lead can only consolidate its own project, never global entries.
        let project_dry = store.consolidate(&project, None, false).unwrap();
        assert_eq!(project_dry["dry_run"], true);
        assert_eq!(project_dry["summary"]["expired_entries"], 1);
        assert_eq!(project_dry["summary"]["stale_candidates"], 0);
        let global_file = store.root().join("topics").join("temporary.md");
        let project_file = store
            .project_dir("proj-a")
            .join("topics")
            .join("temporary.md");
        assert!(fs::read_to_string(&global_file).unwrap().contains("\"active\""));
        assert!(fs::read_to_string(&project_file).unwrap().contains("\"active\""));

        // Dry-run is read-only.
        let global_dry = store.consolidate(&personal, Some("all"), false).unwrap();
        assert_eq!(global_dry["summary"]["expired_entries"], 2);
        assert_eq!(global_dry["summary"]["stale_candidates"], 1);
        assert!(fs::read_to_string(&global_file).unwrap().contains("\"active\""));
        assert!(store.candidates(&personal, None, None).unwrap().len() == 1);

        // Apply expires entries and stale candidates, with backups/audit.
        let applied = store.consolidate(&personal, Some("all"), true).unwrap();
        assert_eq!(applied["applied"], true);
        assert_eq!(applied["summary"]["expired_entries"], 2);
        assert_eq!(applied["summary"]["stale_candidates"], 1);
        assert!(fs::read_to_string(&global_file).unwrap().contains("\"expired\""));
        assert!(fs::read_to_string(&project_file).unwrap().contains("\"expired\""));
        assert!(store.candidates(&personal, None, None).unwrap().is_empty());
        let after = store.doctor(&personal, Some("all")).unwrap();
        assert_eq!(after["ok"], true, "{after}");
        // Hidden from search and injection after expiry.
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "临时规则".into(),
                    scope: Some("all".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(hits.is_empty(), "{hits:?}");

        // Reversible: restoring the entry via update makes it active again.
        store
            .update(
                &personal,
                UpdateRequest {
                    id: expired.id.clone(),
                    status: Some("active".into()),
                    expires_at_ms: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
        let restored = store
            .search(
                &personal,
                SearchRequest {
                    query: "临时规则".into(),
                    scope: Some("global".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(restored.len(), 1);
        assert!(store.consolidate(&worker, None, false).is_err());
        let _ = project_expired;
    }

    #[test]
    fn promotion_conflict_resolves_by_replace_or_key_edit() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project_a = MemoryCaller::project("lead-a", "proj-a");
        let project_b = MemoryCaller::project("lead-b", "proj-b");

        let saved = store
            .save(
                &project_a,
                SaveRequest {
                    text: "发布前跑单元测试".into(),
                    topic: Some("lessons".into()),
                    title: Some("发布规则".into()),
                    tags: vec!["release".into()],
                    kind: Some("rule".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let candidate_id = saved.candidate_id.clone().unwrap();
        let old = store
            .promote(
                &personal,
                PromoteRequest {
                    candidate_id: candidate_id.clone(),
                    target: Some("topics/lessons".into()),
                    ..Default::default()
                },
            )
            .unwrap();

        // A new proposal with the same key but different body becomes a
        // conflict candidate whose body reflects the new proposal.
        store
            .save(
                &project_b,
                SaveRequest {
                    text: "发布前跑全量测试和 smoke".into(),
                    topic: Some("lessons".into()),
                    title: Some("发布规则".into()),
                    tags: vec!["release".into()],
                    kind: Some("rule".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let candidates = store.candidates(&personal, None, None).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].status, "conflict");
        assert_eq!(candidates[0].body, "发布前跑全量测试和 smoke");
        assert_eq!(candidates[0].conflict_with, vec![old.entry_id.clone()]);

        // Default still refuses to overwrite silently.
        let conflict = store
            .promote(
                &personal,
                PromoteRequest {
                    candidate_id: candidate_id.clone(),
                    target: Some("topics/lessons".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(conflict.code, MemoryError::INVALID);
        assert!(conflict.message.contains("conflict"), "{}", conflict.message);

        // resolution=replace supersedes the old entry and keeps history.
        let replaced = store
            .promote(
                &personal,
                PromoteRequest {
                    candidate_id: candidate_id.clone(),
                    target: Some("topics/lessons".into()),
                    resolution: Some("replace".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_ne!(replaced.entry_id, old.entry_id);
        let lessons = fs::read_to_string(store.root().join("topics").join("lessons.md")).unwrap();
        assert!(lessons.contains("发布前跑单元测试"));
        assert!(lessons.contains("发布前跑全量测试和 smoke"));
        assert!(lessons.contains("\"superseded\""));
        assert!(lessons.contains(&format!("\"superseded_by\":\"{}\"", replaced.entry_id)));
        assert!(lessons.contains(&format!("\"supersedes\":\"{}\"", old.entry_id)));
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "发布规则".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, replaced.entry_id);

        // Editing the key avoids a conflict and keeps both active entries.
        let saved_v2 = store
            .save(
                &project_a,
                SaveRequest {
                    text: "发布前跑全量测试、smoke 和回归".into(),
                    topic: Some("lessons".into()),
                    title: Some("发布规则".into()),
                    tags: vec!["release".into()],
                    kind: Some("rule".into()),
                    promote_hint: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let candidate_v2 = saved_v2.candidate_id.unwrap();
        let edited = store
            .promote(
                &personal,
                PromoteRequest {
                    candidate_id: candidate_v2,
                    target: Some("topics/lessons".into()),
                    edits: Some(json!({"key": "release-rule-v2"})),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_ne!(edited.entry_id, replaced.entry_id);
        let hits = store
            .search(
                &personal,
                SearchRequest {
                    query: "发布规则".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn ascii_terms_match_on_token_boundaries() {
        assert!(text_contains_term("使用 api 接口", "api"));
        assert!(text_contains_term("api-v2 endpoint", "api"));
        assert!(!text_contains_term("capital allocation", "api"));
        assert!(!text_contains_term("author guidelines", "auth"));
        assert!(!text_contains_term("contest results", "test"));
        assert!(text_contains_term("smoke 测试", "测试"));
    }

    #[test]
    fn auto_recall_caps_hits_and_stops_before_the_token_budget() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-budget");
        for index in 0..3 {
            store
                .save(
                    &personal,
                    SaveRequest {
                        text: format!("长文本测试{index}{}", "内容".repeat(190)),
                        topic: Some(format!("long{index}")),
                        title: Some(format!("长文本测试{index}{}", "长".repeat(68))),
                        tags: vec!["long".into()],
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let prompt = "长文本测试";
        let hits = store.auto_recall_hits(&personal, prompt).unwrap();
        assert_eq!(hits.len(), MEMORY_RECALL_MAX_HITS);
        let rendered = store.auto_recall(&personal, prompt).unwrap();
        let tokens = estimate_tokens_line(&rendered);
        assert!(tokens <= MEMORY_RECALL_BUDGET_TOKENS, "tokens {tokens}");
        assert!(rendered.contains(&hits[0].heading), "{rendered}");
        assert!(
            rendered.lines().count() < hits.len() + 1,
            "budget must drop lines that do not fit: {rendered}"
        );
    }

    #[test]
    fn copie_recall_eval_fixture_meets_quality_budget_and_isolation() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../assets/memory_recall_eval.json"
        ))
        .expect("valid recall eval fixture");
        assert_eq!(fixture["version"], 2, "fixture schema version");
        let entries = fixture["entries"].as_array().expect("entries");
        let queries = fixture["queries"].as_array().expect("queries");
        assert!(entries.len() >= 30, "fixture should have enough entries");
        assert!(queries.len() >= 25, "fixture should have enough queries");

        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-eval");
        let caller_for = |name: &str| -> MemoryCaller {
            if name == "personal" {
                personal.clone()
            } else if name == "worker" {
                MemoryCaller::worker("worker-eval")
            } else if let Some(project_id) = name.strip_prefix("project:") {
                MemoryCaller::project(&format!("lead-{project_id}"), project_id)
            } else {
                panic!("unsupported fixture caller: {name}");
            }
        };
        let caller_for_scope = |scope: &str| -> MemoryCaller {
            if scope == "global" {
                personal.clone()
            } else if let Some(project_id) = scope.strip_prefix("project:") {
                MemoryCaller::project(&format!("lead-{project_id}"), project_id)
            } else {
                panic!("unsupported fixture scope: {scope}");
            }
        };

        let mut ref_to_id: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for entry in entries {
            let ref_name = entry["ref"].as_str().expect("entry ref").to_string();
            let scope = entry["scope"].as_str().expect("entry scope");
            let caller = caller_for_scope(scope);
            let tags: Vec<String> = entry["tags"]
                .as_array()
                .map(|tags| {
                    tags.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let saved = store
                .save(
                    &caller,
                    SaveRequest {
                        text: entry["text"].as_str().unwrap_or_default().to_string(),
                        scope: Some(scope.to_string()),
                        key: entry["key"].as_str().map(str::to_string),
                        topic: entry["topic"].as_str().map(str::to_string),
                        title: entry["title"].as_str().map(str::to_string),
                        kind: entry["kind"].as_str().map(str::to_string),
                        tags,
                        confirmed_by: entry["confirmed_by"].as_str().map(str::to_string),
                        expires_at_ms: entry["expires_at_ms"].as_i64(),
                        ..Default::default()
                    },
                )
                .unwrap_or_else(|error| panic!("save fixture entry {ref_name}: {error}"));
            if let Some(signals) = entry["feedback"].as_array() {
                for signal in signals.iter().filter_map(Value::as_str) {
                    store
                        .feedback(&caller, &saved.id, signal, None)
                        .unwrap_or_else(|error| {
                            panic!("feedback {signal} for {ref_name}: {error}")
                        });
                }
            }
            assert!(
                ref_to_id.insert(ref_name.clone(), saved.id).is_none(),
                "duplicate fixture ref {ref_name}"
            );
        }

        let resolve_ref = |name: &str| -> String {
            ref_to_id
                .get(name)
                .cloned()
                .unwrap_or_else(|| panic!("unknown fixture ref {name}"))
        };

        let now = now_ms();
        let mut expected_total = 0usize;
        let mut expected_found = 0usize;
        let mut top_total = 0usize;
        let mut top_found = 0usize;
        let mut total_hits = 0usize;
        let mut relevant_hits = 0usize;
        let mut nonempty_tokens: Vec<usize> = Vec::new();
        let mut max_tokens = 0usize;
        let mut empty_queries = 0usize;
        let mut empty_pass = 0usize;
        let mut missing: Vec<String> = Vec::new();
        let mut top_misses: Vec<String> = Vec::new();
        let mut forbidden_list: Vec<String> = Vec::new();
        let mut forbidden_hits = 0usize;
        let mut isolation_violations: Vec<String> = Vec::new();
        let mut exclusion_violations: Vec<String> = Vec::new();
        let mut empty_violations: Vec<String> = Vec::new();
        let mut budget_violations: Vec<String> = Vec::new();
        let mut render_mismatches: Vec<String> = Vec::new();

        for (index, query) in queries.iter().enumerate() {
            let qid = query["id"].as_str().unwrap_or("unnamed");
            let caller_name = query["caller"].as_str().expect("caller");
            let caller = caller_for(caller_name);
            let prompt = query["prompt"].as_str().unwrap_or_default();
            let rendered = store.auto_recall(&caller, prompt).unwrap();
            let hits = store.auto_recall_hits(&caller, prompt).unwrap();
            assert!(
                hits.len() <= MEMORY_RECALL_MAX_HITS,
                "q{index} {qid} returned {} hits > max {}",
                hits.len(),
                MEMORY_RECALL_MAX_HITS
            );
            let tokens = if rendered.is_empty() {
                0
            } else {
                estimate_tokens_line(&rendered)
            };
            if tokens > 0 {
                nonempty_tokens.push(tokens);
            }
            max_tokens = max_tokens.max(tokens);
            if tokens > MEMORY_RECALL_BUDGET_TOKENS {
                budget_violations.push(format!(
                    "q{index} {qid} tokens {tokens} > {}",
                    MEMORY_RECALL_BUDGET_TOKENS
                ));
            }

            for hit in &hits {
                total_hits += 1;
                if !hit.active(now) {
                    exclusion_violations.push(format!(
                        "q{index} {qid} returned inactive entry {} ({})",
                        hit.id, hit.status
                    ));
                }
                if hit.status == "probation"
                    || hit.confidence.is_some_and(|confidence| confidence < 0.25)
                {
                    exclusion_violations.push(format!(
                        "q{index} {qid} returned probation/low-confidence entry {}",
                        hit.id
                    ));
                }
                if matches!(hit.file.as_str(), "USER.md" | "RULES.md" | "MEMORY.md")
                    || hit.file == "active-work.md"
                    || hit.file.ends_with("/active-work.md")
                {
                    exclusion_violations.push(format!(
                        "q{index} {qid} returned core file entry {} ({})",
                        hit.id, hit.file
                    ));
                }
                let allowed_scope = match caller.role {
                    AgentRole::Personal => {
                        hit.scope == "global" || hit.scope.starts_with("project:")
                    }
                    AgentRole::Project => {
                        hit.scope == "global"
                            || hit.scope
                                == format!(
                                    "project:{}",
                                    caller.project_id.clone().unwrap_or_default()
                                )
                    }
                    AgentRole::Worker => false,
                };
                if !allowed_scope {
                    isolation_violations.push(format!(
                        "q{index} {qid} caller {caller_name} received scope {} ({})",
                        hit.scope, hit.heading
                    ));
                }
                if !rendered.contains(&hit.heading) {
                    render_mismatches.push(format!(
                        "q{index} {qid} hit {} heading `{}` missing from rendered recall",
                        hit.id, hit.heading
                    ));
                }
            }

            let expect_ids: Vec<String> = query["expect"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|value| resolve_ref(value.as_str().unwrap_or_default()))
                .collect();
            for expected_id in &expect_ids {
                expected_total += 1;
                if hits.iter().any(|hit| hit.id == expected_id.as_str()) {
                    expected_found += 1;
                } else {
                    missing.push(format!(
                        "q{index} {qid} missing expected {} in [{}]",
                        expected_id,
                        hits.iter()
                            .map(|hit| hit.heading.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            }
            relevant_hits += hits
                .iter()
                .filter(|hit| expect_ids.contains(&hit.id))
                .count();

            if let Some(top_ref) = query["top"].as_str() {
                top_total += 1;
                let top_id = resolve_ref(top_ref);
                if hits.first().is_some_and(|hit| hit.id == top_id) {
                    top_found += 1;
                } else {
                    top_misses.push(format!(
                        "q{index} {qid} top expected {top_ref} got {:?}",
                        hits.first().map(|hit| hit.heading.clone())
                    ));
                }
            }

            for forbid_ref in query["forbid"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let forbidden_id = resolve_ref(forbid_ref);
                if hits.iter().any(|hit| hit.id == forbidden_id) {
                    forbidden_hits += 1;
                    forbidden_list.push(format!(
                        "q{index} {qid} injected forbidden {forbid_ref}"
                    ));
                }
            }

            if query["expect_empty"].as_bool().unwrap_or(false) {
                empty_queries += 1;
                if hits.is_empty() && rendered.is_empty() {
                    empty_pass += 1;
                } else {
                    empty_violations.push(format!(
                        "q{index} {qid} expected empty, got hits={} rendered={rendered:?}",
                        hits.len()
                    ));
                }
            }
        }

        let recall_rate = expected_found as f64 / expected_total.max(1) as f64;
        let top1_rate = top_found as f64 / top_total.max(1) as f64;
        let avg_tokens = nonempty_tokens.iter().sum::<usize>() as f64
            / nonempty_tokens.len().max(1) as f64;
        let labeled_hit_share = relevant_hits as f64 / total_hits.max(1) as f64;
        eprintln!(
            "Copie recall eval v2: entries={} queries={} recall@3={:.1}% ({}/{}) top1={:.1}% ({}/{}) forbidden={} isolation_violations={} empty={}/{} avg_nonempty_tokens={:.1} max_tokens={} avg_hits={:.2} labeled_hit_share={:.1}%",
            entries.len(),
            queries.len(),
            recall_rate * 100.0,
            expected_found,
            expected_total,
            top1_rate * 100.0,
            top_found,
            top_total,
            forbidden_hits,
            isolation_violations.len(),
            empty_pass,
            empty_queries,
            avg_tokens,
            max_tokens,
            total_hits as f64 / queries.len().max(1) as f64,
            labeled_hit_share * 100.0
        );

        assert!(missing.is_empty(), "recall eval misses:\n{}", missing.join("\n"));
        assert!(
            top_misses.is_empty(),
            "recall eval rank misses:\n{}",
            top_misses.join("\n")
        );
        assert!(
            forbidden_list.is_empty(),
            "forbidden entries injected:\n{}",
            forbidden_list.join("\n")
        );
        assert_eq!(forbidden_hits, 0, "forbidden entries injected");
        assert!(
            isolation_violations.is_empty(),
            "scope isolation violations:\n{}",
            isolation_violations.join("\n")
        );
        assert!(
            exclusion_violations.is_empty(),
            "exclusion invariant violations:\n{}",
            exclusion_violations.join("\n")
        );
        assert!(
            empty_violations.is_empty(),
            "negative query violations:\n{}",
            empty_violations.join("\n")
        );
        assert!(
            budget_violations.is_empty(),
            "budget violations:\n{}",
            budget_violations.join("\n")
        );
        assert!(
            render_mismatches.is_empty(),
            "render mismatches:\n{}",
            render_mismatches.join("\n")
        );
        assert_eq!(empty_pass, empty_queries, "all negative queries must stay empty");
        assert!(avg_tokens <= 180.0, "avg recall tokens too high: {avg_tokens}");
        assert!(max_tokens <= MEMORY_RECALL_BUDGET_TOKENS);
    }

    #[test]
    fn health_summary_reports_issues_and_pending_candidates() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-health");
        store
            .save(
                &personal,
                SaveRequest {
                    text: "正常记忆".into(),
                    topic: Some("general".into()),
                    title: Some("正常".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let clean = MemoryStore::health_summary_for(&store);
        assert_eq!(clean["ok"], true);
        assert_eq!(clean["summary"]["entries_scanned"], 1);
        assert_eq!(clean["summary"]["pending_candidates"], 0);

        store
            .save(
                &personal,
                SaveRequest {
                    text: "过期但未标记".into(),
                    topic: Some("temporary".into()),
                    title: Some("临时".into()),
                    expires_at_ms: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .record_summary(&personal, "## 待保存事实\n- [lesson] 迁移前先备份")
            .unwrap();
        let report = MemoryStore::health_summary_for(&store);
        assert_eq!(report["ok"], false);
        assert!(report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "expired_unmarked"));
        assert!(
            report["summary"]["pending_candidates"]
                .as_u64()
                .unwrap()
                >= 1
        );
    }

    #[test]
    fn save_assigns_source_aware_initial_confidence() {
        let (_dir, store) = store();
        let personal = MemoryCaller::personal("personal-1");
        let project = MemoryCaller::project("lead-1", "proj-a");

        store
            .save(
                &personal,
                SaveRequest {
                    text: "个人默认偏好".into(),
                    topic: Some("user".into()),
                    title: Some("默认偏好".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let user_file = fs::read_to_string(store.root().join("USER.md")).unwrap();
        assert!(user_file.contains("\"confidence\":0.7"), "{user_file}");

        store
            .save(
                &personal,
                SaveRequest {
                    text: "用户确认的规则".into(),
                    topic: Some("rules".into()),
                    title: Some("确认规则".into()),
                    confirmed_by: Some("user".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let rules_file = fs::read_to_string(store.root().join("RULES.md")).unwrap();
        assert!(rules_file.contains("\"confidence\":0.9"), "{rules_file}");

        let project_saved = store
            .save(
                &project,
                SaveRequest {
                    text: "项目决策：保留旧 token 字段".into(),
                    key: Some("interfaces".into()),
                    topic: Some("interfaces".into()),
                    title: Some("接口约定".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let project_file = fs::read_to_string(
            store.project_dir("proj-a").join("topics").join("interfaces.md"),
        )
        .unwrap();
        assert!(project_file.contains("\"confidence\":0.6"), "{project_file}");
        // Superseding keeps the source confidence on the new active entry.
        let replacement = store
            .save(
                &project,
                SaveRequest {
                    key: Some("interfaces".into()),
                    text: "项目决策：新接口保留旧 token 兼容层".into(),
                    topic: Some("interfaces".into()),
                    title: Some("接口约定".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_ne!(project_saved.id, replacement.id);
        let project_file = fs::read_to_string(
            store.project_dir("proj-a").join("topics").join("interfaces.md"),
        )
        .unwrap();
        let sections = parse_sections(&project_file);
        assert_eq!(sections.len(), 2, "supersede keeps old section as history");
        let old_meta = sections[0].meta.as_ref().expect("old meta");
        let new_meta = sections[1].meta.as_ref().expect("new meta");
        assert_eq!(old_meta.id, project_saved.id);
        assert_eq!(old_meta.status, "superseded");
        assert_eq!(old_meta.confidence, Some(0.6));
        assert_eq!(new_meta.id, replacement.id);
        assert_eq!(new_meta.status, "active");
        assert_eq!(new_meta.confidence, Some(0.6));
        assert_eq!(new_meta.supersedes.as_deref(), Some(project_saved.id.as_str()));
    }

}
