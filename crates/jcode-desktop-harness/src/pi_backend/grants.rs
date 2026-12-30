//! Cross-project execution grants: the soft boundary around a project root.
//!
//! A project works inside its own root by default. Working in another
//! project's directory needs an explicit grant: from a Personal dispatch, a
//! user instruction, or a user confirmation. Lifetime is bound to the task
//! (`expiry_mode=task` by default, not a fixed 2h TTL) with a 24h idle fallback
//! and a 7d maximum. Every allow, deny, grant, revoke and expiry is audited.

use super::projects::new_id;
use super::subagents::{now_ms, state_dir};

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const OPS: [&str; 3] = ["read", "write", "exec"];
pub const DEFAULT_STALE_TTL_MS: i64 = 24 * 60 * 60 * 1000;
pub const DEFAULT_MAX_LIFETIME_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Audit rolling bounds: 5 MB and 10k lines.
pub const AUDIT_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const AUDIT_MAX_LINES: usize = 10_000;

pub const GRANTED_BY_PERSONAL: &str = "personal";
pub const GRANTED_BY_USER: &str = "user";
pub const GRANTED_BY_USER_CONFIRM: &str = "user_confirm";
pub const GRANTED_BY_PROJECT_LINK: &str = "project_link";

pub const EXPIRY_TASK: &str = "task";
pub const EXPIRY_ONCE: &str = "once";
pub const EXPIRY_SESSION: &str = "session";
pub const EXPIRY_LONG_TERM: &str = "long_term";

pub const STATUS_ACTIVE: &str = "active";
pub const STATUS_USED: &str = "used";
pub const STATUS_EXPIRED: &str = "expired";
pub const STATUS_REVOKED: &str = "revoked";

/// Why a grant stopped being valid. Written to the audit trail.
pub const REASON_TASK_END: &str = "task_end";
pub const REASON_SESSION_END: &str = "session_end";
pub const REASON_ONCE_USED: &str = "once_used";
pub const REASON_STALE: &str = "stale";
pub const REASON_MAX_LIFETIME: &str = "max_lifetime";
pub const REASON_REVOKED: &str = "revoked";
pub const REASON_ARCHIVE: &str = "archive";
pub const REASON_ROOT_CHANGED: &str = "root_changed";
pub const REASON_EXPIRED: &str = "expired";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MemoryAccess {
    pub scope: String,
    /// Always `read_only`: a grant never allows writing another project's memory.
    pub mode: String,
    pub include: Vec<String>,
    pub topics: Vec<String>,
}

impl MemoryAccess {
    pub fn read_only(project_id: &str, topics: Vec<String>) -> Self {
        Self {
            scope: format!("project:{project_id}"),
            mode: "read_only".into(),
            include: vec![
                "MEMORY.md".into(),
                "topics/".into(),
                "archive/".into(),
            ],
            topics,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GrantEvidence {
    pub message_id: Option<String>,
    pub question_id: Option<String>,
    pub quote: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CrossProjectGrant {
    pub grant_id: String,
    pub from_project_id: String,
    pub target_project_id: Option<String>,
    pub target_root: String,
    /// Paths relative to `target_root`; empty means the whole root.
    pub allowed_paths: Vec<String>,
    pub ops: Vec<String>,
    pub memory_access: Option<MemoryAccess>,
    /// `personal`, `user`, `user_confirm`, or `project_link`.
    pub granted_by: String,
    pub evidence: GrantEvidence,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub parent_grant_id: Option<String>,
    /// `task`, `once`, `session`, or `long_term`.
    pub expiry_mode: String,
    pub stale_ttl_ms: i64,
    pub max_lifetime_ms: i64,
    pub last_used_at_ms: i64,
    pub created_at_ms: i64,
    /// Absolute deadline for modes that have one; 0 means none.
    pub expires_at_ms: i64,
    pub expired_reason: Option<String>,
    /// `active`, `used`, `expired`, or `revoked`.
    pub status: String,
    pub revoked_by: Option<String>,
}

impl CrossProjectGrant {
    pub fn is_active(&self) -> bool {
        self.status == STATUS_ACTIVE
    }
}

/// A Project Lead's request for access that still needs Personal or the person
/// to approve it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PendingAccessRequest {
    pub pending_id: String,
    pub from_project_id: String,
    pub target_project_id: Option<String>,
    pub target_root: String,
    pub ops: Vec<String>,
    pub paths: Vec<String>,
    pub topics: Vec<String>,
    pub reason: String,
    pub expiry_mode: String,
    pub session_id: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct GrantFile {
    version: u32,
    grants: Vec<CrossProjectGrant>,
    pending: Vec<PendingAccessRequest>,
}

impl Default for GrantFile {
    fn default() -> Self {
        Self {
            version: 1,
            grants: Vec::new(),
            pending: Vec::new(),
        }
    }
}

/// Normalize a grant-relative path: reject `..`, drop `.` and leading slashes.
pub fn normalize_relative_path(path: &str) -> Result<String, String> {
    let raw = path.trim().replace('\\', "/");
    if raw.is_empty() {
        return Ok(String::new());
    }
    let mut parts = Vec::new();
    for component in Path::new(&raw).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "E_SCOPE_DENIED: path may not escape the granted root: {path}"
                ));
            }
        }
    }
    Ok(parts.join("/"))
}

/// Validate `ops` from a request or grant: a non-empty subset of read/write/exec.
pub fn parse_ops(params: &Value) -> Result<Vec<String>, String> {
    let Some(raw) = params.get("ops").filter(|value| !value.is_null()) else {
        return Ok(OPS.iter().map(|op| op.to_string()).collect());
    };
    let Some(items) = raw.as_array() else {
        return Err("E_LIMIT: ops must be an array".into());
    };
    if items.is_empty() {
        return Err("E_LIMIT: ops may not be empty".into());
    }
    let mut ops = Vec::new();
    for item in items {
        let op = item.as_str().unwrap_or_default().trim();
        if !OPS.contains(&op) {
            return Err(format!("E_LIMIT: unknown op {op}"));
        }
        if !ops.iter().any(|existing| existing == op) {
            ops.push(op.to_string());
        }
    }
    Ok(ops)
}

/// Does `path` (absolute or relative to `target_root`) fall inside the grant?
pub fn path_within_grant(grant: &CrossProjectGrant, target_root: &str, path: &str) -> bool {
    let root = Path::new(target_root);
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        root.join(path)
    };
    let Ok(relative) = candidate.strip_prefix(root) else {
        return false;
    };
    let Ok(relative) = normalize_relative_path(&relative.to_string_lossy()) else {
        return false;
    };
    if grant.allowed_paths.is_empty() {
        return true;
    }
    grant.allowed_paths.iter().any(|allowed| {
        let allowed = normalize_relative_path(allowed).unwrap_or_default();
        allowed.is_empty()
            || relative == allowed
            || relative.starts_with(&format!("{allowed}/"))
    })
}

/// The `E_SCOPE_AUTH_REQUIRED` payload: what is needed and how to authorize it.
pub fn scope_auth_required(required: Value) -> String {
    let payload = json!({
        "error": "E_SCOPE_AUTH_REQUIRED",
        "message": "跨项目/跨目录访问需要明确授权：请让 Personal 派发时声明涉及项目，或由用户直接指令/确认。",
        "required": required,
        "how_to_authorize": [
            "Personal 调用 project_dispatch(..., involved_projects=[...], allowed_roots=[...], ops=[...], task=...)",
            "用户在本对话明确指示：去 <项目/路径> 改 <文件>",
            "调用 request_cross_project_access 发起授权请求，由用户确认",
            "阶段 2：ProjectLink 仅可只读共享记忆，不能执行文件操作"
        ],
        "request_tool": "request_cross_project_access",
    });
    format!("E_SCOPE_AUTH_REQUIRED: {payload}")
}

/// Grants persisted at `<state>/grants/cross_project.json`, written atomically
/// by the Bridge alone.
pub struct GrantStore {
    directory: PathBuf,
    state: Mutex<GrantFile>,
}

impl Default for GrantStore {
    fn default() -> Self {
        Self::with_directory(state_dir().join("grants"))
    }
}

impl GrantStore {
    pub fn with_directory(directory: PathBuf) -> Self {
        let state = Self::load(&directory);
        Self {
            directory,
            state: Mutex::new(state),
        }
    }

    fn grants_path(&self) -> PathBuf {
        self.directory.join("cross_project.json")
    }

    fn audit_file(&self) -> PathBuf {
        self.directory.join("audit")
    }

    fn load(directory: &Path) -> GrantFile {
        fs::read_to_string(directory.join("cross_project.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<GrantFile>(&text).ok())
            .unwrap_or_default()
    }

    fn persist(&self, state: &GrantFile) {
        if fs::create_dir_all(&self.directory).is_err() {
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(state) else {
            return;
        };
        let path = self.grants_path();
        let temporary = path.with_extension("json.tmp");
        if fs::write(&temporary, text).is_ok() {
            let _ = fs::rename(&temporary, &path);
        }
    }

    pub fn list(&self) -> Vec<CrossProjectGrant> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .grants
            .clone()
    }

    pub fn get(&self, grant_id: &str) -> Option<CrossProjectGrant> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .grants
            .iter()
            .find(|grant| grant.grant_id == grant_id)
            .cloned()
    }

    pub fn pending_requests(&self) -> Vec<PendingAccessRequest> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pending
            .clone()
    }

    fn audit(&self, mut entry: Value) {
        if let Some(object) = entry.as_object_mut() {
            object.insert("ts".into(), json!(now_ms()));
        }
        super::messages::append_audit_line_at(
            &self.audit_file(),
            "cross_project.jsonl",
            &entry,
            AUDIT_MAX_BYTES,
            AUDIT_MAX_LINES,
        );
    }

    /// Record a grant. A worker child grant must narrow its parent: same
    /// target, ops and paths no wider, and the same expiry mode.
    pub fn create(&self, mut grant: CrossProjectGrant, now: i64) -> Result<CrossProjectGrant, String> {
        if grant.ops.is_empty() || grant.ops.iter().any(|op| !OPS.contains(&op.as_str())) {
            return Err("E_LIMIT: grant ops must be a non-empty subset of read/write/exec".into());
        }
        if !matches!(
            grant.expiry_mode.as_str(),
            EXPIRY_TASK | EXPIRY_ONCE | EXPIRY_SESSION | EXPIRY_LONG_TERM
        ) {
            return Err(format!(
                "E_LIMIT: unknown grant expiry_mode {}",
                grant.expiry_mode
            ));
        }
        if grant.stale_ttl_ms <= 0 {
            grant.stale_ttl_ms = DEFAULT_STALE_TTL_MS;
        }
        if grant.max_lifetime_ms <= 0 {
            grant.max_lifetime_ms = DEFAULT_MAX_LIFETIME_MS;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(parent_id) = grant.parent_grant_id.clone() {
            let parent = state
                .grants
                .iter()
                .find(|existing| existing.grant_id == parent_id)
                .cloned()
                .ok_or_else(|| format!("E_SCOPE_DENIED: parent grant {parent_id} does not exist"))?;
            if !parent.is_active() {
                return Err(format!(
                    "E_SCOPE_DENIED: parent grant {parent_id} is {}",
                    parent.status
                ));
            }
            if parent.target_root != grant.target_root {
                return Err("E_SCOPE_DENIED: a child grant may not change the target root".into());
            }
            if grant.ops.iter().any(|op| !parent.ops.contains(op)) {
                return Err("E_SCOPE_DENIED: a child grant may not widen ops".into());
            }
            if !parent.allowed_paths.is_empty() {
                for allowed in &grant.allowed_paths {
                    let normalized = normalize_relative_path(allowed)?;
                    if !parent.allowed_paths.iter().any(|parent_path| {
                        let parent_path = normalize_relative_path(parent_path).unwrap_or_default();
                        parent_path.is_empty()
                            || normalized == parent_path
                            || normalized.starts_with(&format!("{parent_path}/"))
                    }) {
                        return Err(format!(
                            "E_SCOPE_DENIED: child grant path {allowed} is outside the parent grant"
                        ));
                    }
                }
                if grant.allowed_paths.is_empty() {
                    return Err(
                        "E_SCOPE_DENIED: a child grant may not widen allowed paths to the whole root"
                            .into(),
                    );
                }
            }
            if grant.expiry_mode != parent.expiry_mode {
                return Err("E_SCOPE_DENIED: a child grant must keep its parent's expiry mode".into());
            }
            grant.stale_ttl_ms = grant.stale_ttl_ms.min(parent.stale_ttl_ms);
            grant.max_lifetime_ms = grant.max_lifetime_ms.min(parent.max_lifetime_ms);
        }
        if grant.grant_id.trim().is_empty() {
            grant.grant_id = new_id("grant");
        }
        grant.created_at_ms = now;
        grant.last_used_at_ms = now;
        grant.updated_at(now);
        grant.status = STATUS_ACTIVE.into();
        grant.expired_reason = None;
        grant.revoked_by = None;
        let audit = json!({
            "grant_id": grant.grant_id,
            "actor_role": "bridge",
            "actor_session_id": grant.session_id.clone().unwrap_or_default(),
            "from_project_id": grant.from_project_id,
            "target_project_id": grant.target_project_id,
            "target_path": grant.target_root,
            "op": grant.ops.join(","),
            "tool": "grant",
            "task_id": grant.task_id,
            "message_id": grant.evidence.message_id,
            "granted_by": grant.granted_by,
            "decision": "grant",
            "reason": grant.expiry_mode,
            "evidence": grant.evidence,
        });
        state.grants.push(grant.clone());
        self.persist(&state);
        drop(state);
        self.audit(audit);
        Ok(grant)
    }

    /// Expire grants past their idle window or maximum lifetime.
    pub fn expire(&self, now: i64) -> Vec<CrossProjectGrant> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut expired = Vec::new();
        for grant in state.grants.iter_mut() {
            if !grant.is_active() {
                continue;
            }
            let reason = if grant.expires_at_ms > 0 && now >= grant.expires_at_ms {
                Some(REASON_MAX_LIFETIME)
            } else if grant.expiry_mode != EXPIRY_LONG_TERM
                && now.saturating_sub(grant.last_used_at_ms) > grant.stale_ttl_ms
            {
                Some(REASON_STALE)
            } else {
                None
            };
            if let Some(reason) = reason {
                grant.status = STATUS_EXPIRED.into();
                grant.expired_reason = Some(reason.to_string());
                expired.push(grant.clone());
            }
        }
        if !expired.is_empty() {
            self.persist(&state);
        }
        drop(state);
        for grant in &expired {
            self.audit(json!({
                "grant_id": grant.grant_id,
                "actor_role": "bridge",
                "from_project_id": grant.from_project_id,
                "target_project_id": grant.target_project_id,
                "target_path": grant.target_root,
                "op": grant.ops.join(","),
                "tool": "grant",
                "decision": "expire",
                "reason": grant.expired_reason,
            }));
        }
        expired
    }

    /// The active grant that authorizes `from_project_id` to `op` inside
    /// `target_root`/`path`. A stale grant is expired first.
    pub fn authorize(
        &self,
        from_project_id: &str,
        target_project_id: Option<&str>,
        target_root: &str,
        op: &str,
        path: &str,
        now: i64,
    ) -> Option<CrossProjectGrant> {
        self.expire(now);
        let state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state
            .grants
            .iter()
            .filter(|grant| grant.is_active())
            .filter(|grant| grant.from_project_id == from_project_id)
            .filter(|grant| grant.ops.iter().any(|candidate| candidate == op))
            .filter(|grant| {
                grant.target_root == target_root
                    || target_project_id
                        .is_some_and(|id| grant.target_project_id.as_deref() == Some(id))
            })
            .filter(|grant| path_within_grant(grant, target_root, path))
            .cloned()
            .next()
    }

    /// Record that a grant was used: slide the idle window and consume a
    /// `once` grant.
    pub fn note_used(&self, grant_id: &str, now: i64) -> Option<CrossProjectGrant> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let grant = state
            .grants
            .iter_mut()
            .find(|grant| grant.grant_id == grant_id)?;
        if !grant.is_active() {
            return None;
        }
        grant.last_used_at_ms = now;
        if grant.expiry_mode == EXPIRY_ONCE {
            grant.status = STATUS_USED.into();
            grant.expired_reason = Some(REASON_ONCE_USED.into());
        }
        let updated = grant.clone();
        self.persist(&state);
        drop(state);
        if updated.expiry_mode == EXPIRY_ONCE {
            self.audit(json!({
                "grant_id": updated.grant_id,
                "actor_role": "bridge",
                "from_project_id": updated.from_project_id,
                "target_project_id": updated.target_project_id,
                "target_path": updated.target_root,
                "op": updated.ops.join(","),
                "tool": "grant",
                "decision": "expire",
                "reason": REASON_ONCE_USED,
            }));
        }
        Some(updated)
    }

    /// Revoke a grant and every child grant that descends from it.
    pub fn revoke(&self, grant_id: &str, revoked_by: &str, now: i64) -> Vec<String> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut revoked = Vec::new();
        let mut frontier = vec![grant_id.to_string()];
        while let Some(current) = frontier.pop() {
            for grant in state.grants.iter_mut() {
                if grant.grant_id == current && grant.is_active() {
                    grant.status = STATUS_REVOKED.into();
                    grant.expired_reason = Some(REASON_REVOKED.into());
                    grant.revoked_by = Some(revoked_by.to_string());
                    grant.last_used_at_ms = now;
                    revoked.push(grant.grant_id.clone());
                } else if grant.parent_grant_id.as_deref() == Some(current.as_str())
                    && grant.is_active()
                {
                    frontier.push(grant.grant_id.clone());
                }
            }
        }
        if !revoked.is_empty() {
            self.persist(&state);
        }
        drop(state);
        for id in &revoked {
            let grant = self.get(id);
            self.audit(json!({
                "grant_id": id,
                "actor_role": "bridge",
                "from_project_id": grant.as_ref().map(|g| g.from_project_id.clone()).unwrap_or_default(),
                "target_project_id": grant.as_ref().and_then(|g| g.target_project_id.clone()),
                "target_path": grant.as_ref().map(|g| g.target_root.clone()).unwrap_or_default(),
                "op": grant.as_ref().map(|g| g.ops.join(",")).unwrap_or_default(),
                "tool": "grant",
                "decision": "revoke",
                "reason": REASON_REVOKED,
                "evidence": revoked_by,
            }));
        }
        revoked
    }

    /// Invalidate active grants matching a lifecycle event: a finished task, a
    /// closed session, or an archived project.
    pub fn invalidate_task(&self, task_id: &str, reason: &str, now: i64) -> Vec<CrossProjectGrant> {
        self.invalidate(
            |grant| grant.task_id.as_deref() == Some(task_id),
            reason,
            now,
        )
    }

    pub fn invalidate_session(&self, session_id: &str, reason: &str, now: i64) -> Vec<CrossProjectGrant> {
        self.invalidate(
            |grant| grant.session_id.as_deref() == Some(session_id),
            reason,
            now,
        )
    }

    pub fn invalidate_project(&self, project_id: &str, reason: &str, now: i64) -> Vec<CrossProjectGrant> {
        self.invalidate(
            |grant| {
                grant.from_project_id == project_id
                    || grant.target_project_id.as_deref() == Some(project_id)
            },
            reason,
            now,
        )
    }

    fn invalidate(
        &self,
        matches: impl Fn(&CrossProjectGrant) -> bool,
        reason: &str,
        now: i64,
    ) -> Vec<CrossProjectGrant> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut invalidated = Vec::new();
        for grant in state.grants.iter_mut() {
            if grant.is_active() && matches(grant) {
                grant.status = STATUS_EXPIRED.into();
                grant.expired_reason = Some(reason.to_string());
                grant.last_used_at_ms = now;
                invalidated.push(grant.clone());
            }
        }
        if !invalidated.is_empty() {
            self.persist(&state);
        }
        drop(state);
        for grant in &invalidated {
            self.audit(json!({
                "grant_id": grant.grant_id,
                "actor_role": "bridge",
                "from_project_id": grant.from_project_id,
                "target_project_id": grant.target_project_id,
                "target_path": grant.target_root,
                "op": grant.ops.join(","),
                "tool": "grant",
                "decision": "expire",
                "reason": reason,
            }));
        }
        invalidated
    }

    /// Queue a request that needs Personal or the person to approve it.
    pub fn request_access(&self, mut request: PendingAccessRequest, now: i64) -> PendingAccessRequest {
        if request.pending_id.trim().is_empty() {
            request.pending_id = new_id("req");
        }
        request.created_at_ms = now;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.pending.push(request.clone());
        self.persist(&state);
        drop(state);
        self.audit(json!({
            "grant_id": request.pending_id,
            "actor_role": "project",
            "actor_session_id": request.session_id.clone().unwrap_or_default(),
            "from_project_id": request.from_project_id,
            "target_project_id": request.target_project_id,
            "target_path": request.target_root,
            "op": request.ops.join(","),
            "tool": "request_cross_project_access",
            "decision": "request",
            "reason": request.reason,
        }));
        request
    }

    pub fn take_pending(&self, pending_id: &str) -> Option<PendingAccessRequest> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let index = state
            .pending
            .iter()
            .position(|request| request.pending_id == pending_id)?;
        let request = state.pending.remove(index);
        self.persist(&state);
        Some(request)
    }

    /// Record an allow/deny decision for one cross-project operation.
    pub fn audit_decision(
        &self,
        actor_role: &str,
        actor_session_id: &str,
        from_project_id: &str,
        target_project_id: Option<&str>,
        target_path: &str,
        op: &str,
        tool: &str,
        decision: &str,
        reason: Option<&str>,
        grant_id: Option<&str>,
    ) {
        self.audit(json!({
            "grant_id": grant_id,
            "actor_role": actor_role,
            "actor_session_id": actor_session_id,
            "from_project_id": from_project_id,
            "target_project_id": target_project_id,
            "target_path": target_path,
            "op": op,
            "tool": tool,
            "decision": decision,
            "reason": reason,
        }));
    }

    /// Read back the audit lines (tests and the phase-2 audit view).
    pub fn audit_lines(&self) -> Vec<Value> {
        fs::read_to_string(self.audit_file().join("cross_project.jsonl"))
            .map(|text| {
                text.lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl CrossProjectGrant {
    fn updated_at(&mut self, now: i64) {
        // `expires_at_ms` is the absolute maximum-lifetime deadline; `long_term`
        // grants have none and stay visible/revocable instead.
        if self.expiry_mode == EXPIRY_LONG_TERM {
            self.expires_at_ms = 0;
        } else if self.max_lifetime_ms > 0 {
            self.expires_at_ms = now + self.max_lifetime_ms;
        }
    }
}

/// Build a grant from a `project_dispatch` declaration.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_grant(
    from_project_id: &str,
    target_project_id: Option<String>,
    target_root: String,
    allowed_paths: Vec<String>,
    ops: Vec<String>,
    memory_topics: Vec<String>,
    task_id: Option<String>,
    session_id: Option<String>,
    message_id: Option<String>,
    expiry_mode: Option<String>,
    stale_ttl_ms: Option<i64>,
    max_lifetime_ms: Option<i64>,
) -> CrossProjectGrant {
    let memory_access = target_project_id
        .as_deref()
        .map(|id| MemoryAccess::read_only(id, memory_topics.clone()));
    CrossProjectGrant {
        from_project_id: from_project_id.to_string(),
        target_project_id: target_project_id.clone(),
        target_root,
        allowed_paths,
        ops,
        memory_access,
        granted_by: GRANTED_BY_PERSONAL.into(),
        evidence: GrantEvidence {
            message_id,
            question_id: None,
            quote: None,
        },
        task_id,
        session_id,
        expiry_mode: expiry_mode.unwrap_or_else(|| EXPIRY_TASK.into()),
        stale_ttl_ms: stale_ttl_ms.unwrap_or(DEFAULT_STALE_TTL_MS),
        max_lifetime_ms: max_lifetime_ms.unwrap_or(DEFAULT_MAX_LIFETIME_MS),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, GrantStore) {
        let directory = tempfile::tempdir().unwrap();
        let store = GrantStore::with_directory(directory.path().join("grants"));
        (directory, store)
    }

    fn grant(from: &str, target: &str, ops: &[&str]) -> CrossProjectGrant {
        CrossProjectGrant {
            from_project_id: from.into(),
            target_project_id: Some("proj-b".into()),
            target_root: target.into(),
            allowed_paths: vec!["src/api".into(), "contracts/".into()],
            ops: ops.iter().map(|op| op.to_string()).collect(),
            granted_by: GRANTED_BY_PERSONAL.into(),
            expiry_mode: EXPIRY_TASK.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_dispatch_grant_authorizes_only_its_paths_and_ops() {
        let (_directory, store) = store();
        let created = store.create(grant("proj-a", "/repo/b", &["read", "write"]), 1_000).unwrap();
        assert_eq!(created.status, STATUS_ACTIVE);
        assert!(created.expiry_mode == EXPIRY_TASK);
        // Default lifetime is not a 2h TTL: the idle window is 24h.
        assert_eq!(created.stale_ttl_ms, DEFAULT_STALE_TTL_MS);
        assert_eq!(created.expires_at_ms, 1_000 + DEFAULT_MAX_LIFETIME_MS);

        // Inside the granted paths and ops.
        let allowed = store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "write", "src/api/routes.rs", 2_000)
            .unwrap();
        assert_eq!(allowed.grant_id, created.grant_id);
        // Directory prefix boundary: `src/apiv2` is not `src/api`.
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "write", "src/apiv2/x.rs", 2_000)
            .is_none());
        // Outside the allowed paths.
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "write", "docs/x.md", 2_000)
            .is_none());
        // Op not granted.
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "exec", "src/api/x.rs", 2_000)
            .is_none());
        // Another project's grant does not apply.
        assert!(store
            .authorize("proj-c", Some("proj-b"), "/repo/b", "read", "src/api/x.rs", 2_000)
            .is_none());
        // Path traversal is refused.
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/../../secrets", 2_000)
            .is_none());
    }

    #[test]
    fn lifetime_is_bound_to_the_task_with_idle_and_maximum_fallbacks() {
        let (_directory, store) = store();
        let created = store.create(grant("proj-a", "/repo/b", &["read"]), 1_000).unwrap();
        // A long task keeps working past 2h because activity slides the window.
        let three_hours = 1_000 + 3 * 60 * 60 * 1000;
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/x", three_hours)
            .is_some());
        store.note_used(&created.grant_id, three_hours);
        let five_hours = three_hours + 2 * 60 * 60 * 1000;
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/x", five_hours)
            .is_some());

        // 24h idle expires it, with the reason audited.
        let idle = five_hours + DEFAULT_STALE_TTL_MS + 1;
        let expired = store.expire(idle);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].expired_reason.as_deref(), Some(REASON_STALE));
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/x", idle)
            .is_none());
        let reasons: Vec<String> = store
            .audit_lines()
            .iter()
            .filter(|line| line["decision"] == "expire")
            .filter_map(|line| line["reason"].as_str().map(str::to_string))
            .collect();
        assert!(reasons.contains(&REASON_STALE.to_string()), "{reasons:?}");

        // The 7d maximum lifetime expires an active grant even with use.
        let created = store
            .create(
                CrossProjectGrant {
                    expiry_mode: EXPIRY_SESSION.into(),
                    ..grant("proj-a", "/repo/b", &["read"])
                },
                1_000,
            )
            .unwrap();
        let mut now = 1_000;
        while now < 1_000 + DEFAULT_MAX_LIFETIME_MS {
            now += 60 * 60 * 1000;
            store.note_used(&created.grant_id, now);
        }
        let expired = store.expire(now + 1);
        assert!(expired
            .iter()
            .any(|grant| grant.expired_reason.as_deref() == Some(REASON_MAX_LIFETIME)));
    }

    #[test]
    fn a_once_grant_is_consumed_by_its_first_use() {
        let (_directory, store) = store();
        let created = store
            .create(
                CrossProjectGrant {
                    expiry_mode: EXPIRY_ONCE.into(),
                    ..grant("proj-a", "/repo/b", &["read"])
                },
                1_000,
            )
            .unwrap();
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/x", 2_000)
            .is_some());
        let used = store.note_used(&created.grant_id, 2_000).unwrap();
        assert_eq!(used.status, STATUS_USED);
        assert_eq!(used.expired_reason.as_deref(), Some(REASON_ONCE_USED));
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/x", 2_001)
            .is_none());
    }

    #[test]
    fn task_session_and_archive_events_invalidate_grants() {
        let (_directory, store) = store();
        let task_grant = store
            .create(
                CrossProjectGrant {
                    task_id: Some("task-1".into()),
                    session_id: Some("lead-1".into()),
                    ..grant("proj-a", "/repo/b", &["read"])
                },
                1_000,
            )
            .unwrap();
        let session_grant = store
            .create(
                CrossProjectGrant {
                    session_id: Some("lead-2".into()),
                    ..grant("proj-a", "/repo/c", &["read"])
                },
                1_000,
            )
            .unwrap();
        let invalidated = store.invalidate_task("task-1", REASON_TASK_END, 2_000);
        assert_eq!(invalidated.len(), 1);
        assert_eq!(store.get(&task_grant.grant_id).unwrap().status, STATUS_EXPIRED);
        assert_eq!(store.get(&session_grant.grant_id).unwrap().status, STATUS_ACTIVE);

        store.invalidate_session("lead-2", REASON_SESSION_END, 2_100);
        assert_eq!(store.get(&session_grant.grant_id).unwrap().status, STATUS_EXPIRED);

        let project_grant = store.create(grant("proj-a", "/repo/b", &["read"]), 1_000).unwrap();
        store.invalidate_project("proj-b", REASON_ARCHIVE, 2_200);
        assert_eq!(store.get(&project_grant.grant_id).unwrap().status, STATUS_EXPIRED);
        let reasons: Vec<String> = store
            .audit_lines()
            .iter()
            .filter(|line| line["decision"] == "expire")
            .filter_map(|line| line["reason"].as_str().map(str::to_string))
            .collect();
        assert!(reasons.contains(&REASON_TASK_END.to_string()));
        assert!(reasons.contains(&REASON_SESSION_END.to_string()));
        assert!(reasons.contains(&REASON_ARCHIVE.to_string()));
    }

    #[test]
    fn worker_child_grants_only_narrow_and_cascade_on_revoke() {
        let (_directory, store) = store();
        let parent = store.create(grant("proj-a", "/repo/b", &["read", "write"]), 1_000).unwrap();

        // Wider ops, wider paths, or a different expiry are refused.
        let wider_ops = store
            .create(
                CrossProjectGrant {
                    parent_grant_id: Some(parent.grant_id.clone()),
                    ..grant("proj-a", "/repo/b", &["read", "exec"])
                },
                1_100,
            )
            .unwrap_err();
        assert!(wider_ops.starts_with("E_SCOPE_DENIED:"), "{wider_ops}");
        let wider_paths = store
            .create(
                CrossProjectGrant {
                    parent_grant_id: Some(parent.grant_id.clone()),
                    allowed_paths: vec![],
                    ..grant("proj-a", "/repo/b", &["read"])
                },
                1_100,
            )
            .unwrap_err();
        assert!(wider_paths.starts_with("E_SCOPE_DENIED:"), "{wider_paths}");
        let other_mode = store
            .create(
                CrossProjectGrant {
                    parent_grant_id: Some(parent.grant_id.clone()),
                    expiry_mode: EXPIRY_SESSION.into(),
                    ..grant("proj-a", "/repo/b", &["read"])
                },
                1_100,
            )
            .unwrap_err();
        assert!(other_mode.starts_with("E_SCOPE_DENIED:"), "{other_mode}");

        let child = store
            .create(
                CrossProjectGrant {
                    parent_grant_id: Some(parent.grant_id.clone()),
                    allowed_paths: vec!["src/api".into()],
                    ops: vec!["read".into()],
                    ..grant("proj-a", "/repo/b", &["read"])
                },
                1_100,
            )
            .unwrap();
        assert_eq!(child.parent_grant_id.as_deref(), Some(parent.grant_id.as_str()));

        // Revoking the parent cascades to the child.
        let revoked = store.revoke(&parent.grant_id, "personal", 2_000);
        assert_eq!(revoked.len(), 2);
        assert_eq!(store.get(&parent.grant_id).unwrap().status, STATUS_REVOKED);
        assert_eq!(store.get(&child.grant_id).unwrap().status, STATUS_REVOKED);
        assert_eq!(
            store.get(&child.grant_id).unwrap().revoked_by.as_deref(),
            Some("personal")
        );
        assert!(store
            .authorize("proj-a", Some("proj-b"), "/repo/b", "read", "src/api/x", 2_001)
            .is_none());
        let decisions: Vec<String> = store
            .audit_lines()
            .iter()
            .filter_map(|line| line["decision"].as_str().map(str::to_string))
            .collect();
        assert!(decisions.contains(&"revoke".to_string()));
        assert!(decisions.contains(&"grant".to_string()));
    }

    #[test]
    fn grants_survive_a_restart_and_requests_are_queued() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("grants");
        {
            let store = GrantStore::with_directory(path.clone());
            store.create(grant("proj-a", "/repo/b", &["read"]), 1_000).unwrap();
            let request = store.request_access(
                PendingAccessRequest {
                    from_project_id: "proj-a".into(),
                    target_root: "/repo/b".into(),
                    ops: vec!["read".into()],
                    reason: "need the API contract".into(),
                    ..Default::default()
                },
                2_000,
            );
            assert!(request.pending_id.starts_with("req-"));
        }
        let store = GrantStore::with_directory(path);
        assert_eq!(store.list().len(), 1);
        let pending = store.pending_requests();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].reason, "need the API contract");
        assert!(store.take_pending(&pending[0].pending_id).is_some());
        assert!(store.pending_requests().is_empty());
    }

    #[test]
    fn error_payloads_and_paths_are_explicit() {
        let payload = scope_auth_required(json!({"target_root": "/repo/b", "ops": ["write"]}));
        assert!(payload.starts_with("E_SCOPE_AUTH_REQUIRED: "));
        let body: Value = serde_json::from_str(payload.split_once(": ").unwrap().1).unwrap();
        assert_eq!(body["error"], "E_SCOPE_AUTH_REQUIRED");
        assert_eq!(body["request_tool"], "request_cross_project_access");
        assert!(body["how_to_authorize"].as_array().unwrap().len() >= 3);

        assert_eq!(normalize_relative_path("src/api/").unwrap(), "src/api");
        assert_eq!(normalize_relative_path("./src/./api").unwrap(), "src/api");
        assert!(normalize_relative_path("../secrets").is_err());
        assert!(normalize_relative_path("/abs").is_err());
        assert_eq!(parse_ops(&json!({"ops": ["read"]})).unwrap(), vec!["read"]);
        assert_eq!(parse_ops(&json!({})).unwrap().len(), 3);
        assert!(parse_ops(&json!({"ops": ["admin"]})).is_err());
        assert!(parse_ops(&json!({"ops": []})).is_err());
    }

    #[test]
    fn dispatch_grants_carry_evidence_and_read_only_memory_access() {
        let (_directory, store) = store();
        let created = store
            .create(
                dispatch_grant(
                    "proj-a",
                    Some("proj-b".into()),
                    "/repo/b".into(),
                    vec!["src/api".into()],
                    vec!["read".into(), "write".into()],
                    vec!["interfaces".into()],
                    Some("task-1".into()),
                    Some("lead-1".into()),
                    Some("msg-1".into()),
                    None,
                    None,
                    None,
                ),
                5_000,
            )
            .unwrap();
        assert_eq!(created.granted_by, GRANTED_BY_PERSONAL);
        assert_eq!(created.evidence.message_id.as_deref(), Some("msg-1"));
        assert_eq!(created.expiry_mode, EXPIRY_TASK);
        let access = created.memory_access.unwrap();
        assert_eq!(access.mode, "read_only");
        assert_eq!(access.scope, "project:proj-b");
        assert!(access.include.contains(&"MEMORY.md".to_string()));
        assert!(!access.include.contains(&"sessions/".to_string()));
        assert_eq!(access.topics, vec!["interfaces".to_string()]);
    }
}
