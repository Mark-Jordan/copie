//! Lightweight file-touch coordination for sessions sharing a project tree.
//!
//! The Bridge is a single process that already sees every extension hook and
//! every control RPC, so a small in-memory table is enough: tools report
//! successful modifications, and before a modification the extension asks
//! whether another session in the same project root recently touched the file.
//! Notices are advisory (optimistic concurrency); nothing is locked or blocked.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Touches older than this are ignored and pruned.
pub const TOUCH_TTL_MS: i64 = 30 * 60 * 1000;
const MAX_TOUCHES_PER_PATH: usize = 32;
const MAX_NOTICE_PEERS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchOp {
    Edit,
    Write,
    Patch,
}

impl TouchOp {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "edit" => Some(Self::Edit),
            "write" => Some(Self::Write),
            "patch" | "apply_patch" => Some(Self::Patch),
            _ => None,
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Self::Edit => "edited",
            Self::Write => "wrote",
            Self::Patch => "patched",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTouch {
    pub session_id: String,
    pub label: String,
    /// Canonical project root (normalized like `projects::canonical_root`).
    pub root: String,
    /// Comparison key for the modified file (absolute, normalized).
    pub path_key: String,
    /// Short path shown in notices (relative to the project root when possible).
    pub display_path: String,
    pub op: TouchOp,
    pub timestamp_ms: i64,
}

impl FileTouch {
    pub fn new(
        session_id: &str,
        label: &str,
        root: &str,
        raw_path: &str,
        op: TouchOp,
        now_ms: i64,
    ) -> Option<Self> {
        let (path_key, display_path) = normalize_touch_path(root, raw_path)?;
        Some(Self {
            session_id: session_id.to_string(),
            label: label.to_string(),
            root: root.to_string(),
            path_key,
            display_path,
            op,
            timestamp_ms: now_ms,
        })
    }
}

#[derive(Default)]
pub struct FileTouches {
    inner: Mutex<HashMap<String, Vec<FileTouch>>>,
    /// Sessions that reported at least one modification. Kept separately from
    /// the TTL-pruned table so a long turn never forgets that it wrote.
    wrote: Mutex<HashSet<String>>,
    /// When a session last read a file through its `read` tool. A write to a
    /// file another session changed after this point is a stale write.
    seen: Mutex<HashMap<String, HashMap<String, i64>>>,
}

impl FileTouches {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a successful modification. Called only after the tool succeeded.
    pub fn record(&self, touch: FileTouch, now_ms: i64) {
        self.wrote
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(touch.session_id.clone());
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        expire_locked(&mut inner, now_ms);
        let entries = inner.entry(touch.path_key.clone()).or_default();
        entries.push(touch);
        if entries.len() > MAX_TOUCHES_PER_PATH {
            let excess = entries.len() - MAX_TOUCHES_PER_PATH;
            entries.drain(0..excess);
        }
    }

    /// Latest modification by another session in the same project root, newest
    /// first and deduplicated per session.
    pub fn peer_touches(
        &self,
        session_id: &str,
        root: &str,
        path_key: &str,
        now_ms: i64,
    ) -> Vec<FileTouch> {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        expire_locked(&mut inner, now_ms);
        let expected_root = root_key(root);
        let Some(entries) = inner.get(path_key) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut peers = Vec::new();
        for touch in entries.iter().rev() {
            if touch.session_id == session_id || expected_root != root_key(&touch.root) {
                continue;
            }
            if !seen.insert(touch.session_id.clone()) {
                continue;
            }
            peers.push(touch.clone());
            if peers.len() >= MAX_NOTICE_PEERS {
                break;
            }
        }
        peers
    }

    /// Forget every touch from a session (called when a session ends/forks).
    pub fn clear_session(&self, session_id: &str) {
        self.wrote
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(session_id);
        self.seen
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(session_id);
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        for entries in inner.values_mut() {
            entries.retain(|touch| touch.session_id != session_id);
        }
        inner.retain(|_, entries| !entries.is_empty());
    }

    /// Record that a session just read `path_key`, so a later write can tell
    /// whether another session changed the file in between.
    pub fn mark_seen(&self, session_id: &str, path_key: &str, now_ms: i64) {
        self.seen
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entry(session_id.to_string())
            .or_default()
            .insert(path_key.to_string(), now_ms);
    }

    /// The newest peer modification of `path_key` that happened after this
    /// session could last have known the file's content (its last read, or its
    /// own last write). `None` means the session is safe to write without
    /// re-reading.
    pub fn stale_peer(
        &self,
        session_id: &str,
        root: &str,
        path_key: &str,
        now_ms: i64,
    ) -> Option<FileTouch> {
        let expected_root = root_key(root);
        let seen_at = self
            .seen
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(session_id)
            .and_then(|paths| paths.get(path_key).copied());
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        expire_locked(&mut inner, now_ms);
        let entries = inner.get(path_key)?;
        let own_last = entries
            .iter()
            .filter(|touch| touch.session_id == session_id)
            .map(|touch| touch.timestamp_ms)
            .max();
        let known = match (seen_at, own_last) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        entries
            .iter()
            .rev()
            .find(|touch| {
                touch.session_id != session_id
                    && expected_root == root_key(&touch.root)
                    && known.is_none_or(|known| touch.timestamp_ms > known)
            })
            .cloned()
    }

    /// Last file a session modified, for the dynamic parallel-sessions section.
    pub fn latest_display_path(&self, session_id: &str, now_ms: i64) -> Option<String> {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        expire_locked(&mut inner, now_ms);
        inner
            .values()
            .flatten()
            .filter(|touch| touch.session_id == session_id)
            .max_by_key(|touch| touch.timestamp_ms)
            .map(|touch| touch.display_path.clone())
    }

    /// Whether this session reported changing a file. A result owes test
    /// evidence when this is true, whatever the worker calls itself.
    pub fn has_writes(&self, session_id: &str) -> bool {
        self.wrote
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(session_id)
    }

    #[cfg(test)]
    fn touch_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .map(Vec::len)
            .sum()
    }
}

fn expire_locked(inner: &mut HashMap<String, Vec<FileTouch>>, now_ms: i64) {
    let cutoff = now_ms.saturating_sub(TOUCH_TTL_MS);
    for entries in inner.values_mut() {
        entries.retain(|touch| touch.timestamp_ms >= cutoff);
    }
    inner.retain(|_, entries| !entries.is_empty());
}

/// Normalize a tool path against the project root. Returns the comparison key
/// and the display path relative to the root when it is inside the project.
pub fn normalize_touch_path(root: &str, raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized_root = normalize_absolute(root);
    let mut path = normalize_absolute(raw);
    if !is_absolute_path(raw) {
        let base = normalized_root.trim_end_matches('/');
        path = normalize_absolute(&format!("{base}/{raw}"));
    }
    if path.is_empty() {
        return None;
    }
    let key = compare_key(&path);
    let base = normalized_root.trim_end_matches('/');
    let display = if path.len() > base.len()
        && path[..base.len()].eq_ignore_ascii_case(base)
        && path.as_bytes().get(base.len()) == Some(&b'/')
    {
        path[base.len() + 1..].to_string()
    } else {
        path.clone()
    };
    Some((key, display))
}

fn normalize_absolute(raw: &str) -> String {
    let text = raw.trim().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let (prefix, rest) = if let Some(rest) = text.strip_prefix('/') {
        ("/".to_string(), rest.to_string())
    } else if text.len() >= 2 && text.as_bytes()[1] == b':' {
        let drive = text[..2].to_ascii_lowercase();
        let rest = text[2..].trim_start_matches('/').to_string();
        (format!("{drive}/"), rest)
    } else {
        (String::new(), text.to_string())
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if prefix == "/" {
        format!("/{}", parts.join("/"))
    } else if prefix.is_empty() {
        parts.join("/")
    } else {
        format!("{prefix}{}", parts.join("/"))
    }
}

fn is_absolute_path(raw: &str) -> bool {
    let text = raw.trim().replace('\\', "/");
    text.starts_with('/')
        || (text.len() >= 3 && text.as_bytes()[1] == b':' && text.as_bytes()[2] == b'/')
}

fn compare_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_ascii_lowercase()
    } else {
        path.to_string()
    }
}

fn root_key(root: &str) -> String {
    compare_key(normalize_absolute(root).trim_end_matches('/'))
}

/// True when two normalized project roots identify the same working tree.
pub fn roots_equal(left: &str, right: &str) -> bool {
    root_key(left) == root_key(right)
}

pub fn age_label(timestamp_ms: i64, now_ms: i64) -> String {
    let age = now_ms.saturating_sub(timestamp_ms).max(0);
    if age < 60_000 {
        "just now".to_string()
    } else if age < 60 * 60_000 {
        format!("{}m ago", age / 60_000)
    } else {
        format!("{}h ago", age / (60 * 60_000))
    }
}

/// Notice for the session that is about to modify a file another session
/// recently touched. Kept short and actionable; it never blocks the tool.
pub fn format_precheck_notice(peers: &[FileTouch], now_ms: i64) -> Option<String> {
    if peers.is_empty() {
        return None;
    }
    let lines = peers
        .iter()
        .map(|peer| {
            format!(
                "{} {} {} ({})",
                peer.label,
                peer.op.verb(),
                peer.display_path,
                age_label(peer.timestamp_ms, now_ms)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    Some(format!(
        "File activity: {lines}. Read the latest file and coordinate before editing; this is a notice, not a lock."
    ))
}

/// Notice sent to a peer that already touched the file.
pub fn format_peer_notice(label: &str, touch: &FileTouch) -> String {
    format!(
        "File activity: {label} just {} {}. Re-read it before your next edit and coordinate if the change overlaps.",
        touch.op.verb(),
        touch.display_path
    )
}

/// Explain why a grant was held back for a write that follows a stale read.
pub fn format_stale_notice(peer: &FileTouch, now_ms: i64) -> String {
    format!(
        "File activity: {} {} {} ({}). It changed after you last read it; read it again, then retry this edit.",
        peer.label,
        peer.op.verb(),
        peer.display_path,
        age_label(peer.timestamp_ms, now_ms)
    )
}

/// Notice for a write that waited out the lease window and continued.
pub fn format_lease_timeout_notice(holder: Option<&str>, display_path: &str) -> String {
    match holder {
        Some(holder) => format!(
            "File activity: waited for {holder} to finish writing {display_path}, then continued without the write lease. Re-read the file if its content matters."
        ),
        None => format!(
            "File activity: waited for another session to finish writing {display_path}, then continued without the write lease."
        ),
    }
}

/// A lease lapses if the holder's process dies mid-write.
pub const LEASE_TTL_MS: i64 = 60_000;
/// How long a modifying tool waits for an earlier session's lease.
pub const DEFAULT_LEASE_WAIT_MS: u64 = 10_000;
/// Ceiling for a single wait so a stalled holder cannot park a tool forever.
pub const MAX_LEASE_WAIT_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseOutcome {
    Granted { lease_id: String, waited_ms: i64 },
    TimedOut { holder: Option<String>, waiters_ahead: usize },
}

struct LeaseHolder {
    session_id: String,
    lease_id: String,
    since_ms: i64,
}

struct LeaseWaiter {
    session_id: String,
    ticket: u64,
}

#[derive(Default)]
struct LeasePath {
    holder: Option<LeaseHolder>,
    waiters: VecDeque<LeaseWaiter>,
}

#[derive(Default)]
struct LeaseState {
    next_ticket: u64,
    next_lease: u64,
    paths: HashMap<String, LeasePath>,
    /// session -> path_key -> lease_id, so a session can release exactly what
    /// it holds and a crashed worker releases nothing forever.
    held: HashMap<String, HashMap<String, String>>,
}

/// Exclusive short lease over one file while a modifying tool executes.
///
/// The write itself runs inside a pi subprocess, so a mutex in the Bridge can
/// never cover it. Instead the pi `tool_call` hook awaits the Bridge: the
/// request stays open while an earlier session is writing, and the tool runs
/// only once the lease is granted. FIFO order is kept by ticket so the second
/// writer waits behind the first instead of racing it.
pub struct FileLeases {
    state: Mutex<LeaseState>,
    ready: Condvar,
}

impl Default for FileLeases {
    fn default() -> Self {
        Self::new()
    }
}

impl FileLeases {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(LeaseState::default()),
            ready: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, LeaseState> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Take the lease for `path_key`, waiting at most `wait_ms` behind earlier
    /// writers. A free path grants immediately with `waited_ms: 0`.
    pub fn acquire(
        &self,
        session_id: &str,
        path_key: &str,
        wait_ms: u64,
        now_ms: i64,
    ) -> LeaseOutcome {
        let wait_ms = wait_ms.min(MAX_LEASE_WAIT_MS);
        let started = Instant::now();
        let mut state = self.lock();
        if expire_leases_locked(&mut state, now_ms) {
            self.ready.notify_all();
        }
        let free = state
            .paths
            .get(path_key)
            .is_none_or(|path| path.holder.is_none() && path.waiters.is_empty());
        if free {
            return LeaseOutcome::Granted {
                lease_id: grant_locked(&mut state, session_id, path_key, now_ms),
                waited_ms: 0,
            };
        }
        if wait_ms == 0 {
            let (holder, waiters_ahead) = holder_and_ahead_locked(&state, path_key);
            return LeaseOutcome::TimedOut {
                holder,
                waiters_ahead,
            };
        }
        let ticket = state.next_ticket;
        state.next_ticket += 1;
        state
            .paths
            .entry(path_key.to_string())
            .or_default()
            .waiters
            .push_back(LeaseWaiter {
                session_id: session_id.to_string(),
                ticket,
            });
        let deadline = started + Duration::from_millis(wait_ms);
        loop {
            let current = now_ms + started.elapsed().as_millis() as i64;
            if expire_leases_locked(&mut state, current) {
                self.ready.notify_all();
            }
            let my_turn = state.paths.get(path_key).is_some_and(|path| {
                path.holder.is_none()
                    && path
                        .waiters
                        .front()
                        .is_some_and(|waiter| waiter.ticket == ticket)
            });
            if my_turn {
                if let Some(path) = state.paths.get_mut(path_key) {
                    path.waiters.pop_front();
                }
                let lease_id = grant_locked(&mut state, session_id, path_key, current);
                return LeaseOutcome::Granted {
                    lease_id,
                    waited_ms: current - now_ms,
                };
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let (holder, waiters_ahead) =
                    abandon_waiter_locked(&mut state, path_key, session_id, ticket);
                return LeaseOutcome::TimedOut {
                    holder,
                    waiters_ahead,
                };
            }
            let (locked, _) = self
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(|error| error.into_inner());
            state = locked;
        }
    }

    /// Release a lease this session holds. Unknown ids and foreign sessions
    /// are ignored, so a retried release is harmless.
    pub fn release(&self, session_id: &str, lease_id: &str) -> bool {
        if lease_id.trim().is_empty() {
            return false;
        }
        let mut state = self.lock();
        let Some(path_key) = state
            .held
            .get(session_id)
            .and_then(|leases| {
                leases
                    .iter()
                    .find_map(|(key, id)| (id == lease_id).then(|| key.clone()))
            })
        else {
            return false;
        };
        if let Some(path) = state.paths.get_mut(&path_key)
            && path
                .holder
                .as_ref()
                .is_some_and(|holder| holder.lease_id == lease_id && holder.session_id == session_id)
        {
            path.holder = None;
        }
        if let Some(leases) = state.held.get_mut(session_id) {
            leases.remove(&path_key);
            if leases.is_empty() {
                state.held.remove(session_id);
            }
        }
        state
            .paths
            .retain(|_, path| path.holder.is_some() || !path.waiters.is_empty());
        self.ready.notify_all();
        true
    }

    /// Drop everything a finished session owned or queued for.
    pub fn clear_session(&self, session_id: &str) {
        let mut state = self.lock();
        let mut changed = false;
        for path in state.paths.values_mut() {
            if path
                .holder
                .as_ref()
                .is_some_and(|holder| holder.session_id == session_id)
            {
                path.holder = None;
                changed = true;
            }
            let before = path.waiters.len();
            path.waiters
                .retain(|waiter| waiter.session_id != session_id);
            changed |= before != path.waiters.len();
        }
        changed |= state.held.remove(session_id).is_some();
        state
            .paths
            .retain(|_, path| path.holder.is_some() || !path.waiters.is_empty());
        if changed {
            self.ready.notify_all();
        }
    }
}

fn grant_locked(state: &mut LeaseState, session_id: &str, path_key: &str, now_ms: i64) -> String {
    state.next_lease += 1;
    let lease_id = format!("{session_id}-{}", state.next_lease);
    let entry = state.paths.entry(path_key.to_string()).or_default();
    entry.holder = Some(LeaseHolder {
        session_id: session_id.to_string(),
        lease_id: lease_id.clone(),
        since_ms: now_ms,
    });
    state
        .held
        .entry(session_id.to_string())
        .or_default()
        .insert(path_key.to_string(), lease_id.clone());
    lease_id
}

fn holder_and_ahead_locked(state: &LeaseState, path_key: &str) -> (Option<String>, usize) {
    match state.paths.get(path_key) {
        Some(path) => (
            path.holder.as_ref().map(|holder| holder.session_id.clone()),
            path.waiters.len(),
        ),
        None => (None, 0),
    }
}

fn abandon_waiter_locked(
    state: &mut LeaseState,
    path_key: &str,
    session_id: &str,
    ticket: u64,
) -> (Option<String>, usize) {
    let mut ahead = 0;
    if let Some(path) = state.paths.get_mut(path_key) {
        ahead = path
            .waiters
            .iter()
            .position(|waiter| waiter.ticket == ticket)
            .unwrap_or(0);
        path.waiters
            .retain(|waiter| !(waiter.ticket == ticket && waiter.session_id == session_id));
    }
    let holder = state
        .paths
        .get(path_key)
        .and_then(|path| path.holder.as_ref().map(|holder| holder.session_id.clone()));
    state
        .paths
        .retain(|_, path| path.holder.is_some() || !path.waiters.is_empty());
    (holder, ahead)
}

fn expire_leases_locked(state: &mut LeaseState, now_ms: i64) -> bool {
    let cutoff = now_ms.saturating_sub(LEASE_TTL_MS);
    let expired: Vec<(String, String, String)> = state
        .paths
        .iter()
        .filter_map(|(key, path)| {
            let holder = path.holder.as_ref()?;
            (holder.since_ms < cutoff).then(|| {
                (key.clone(), holder.session_id.clone(), holder.lease_id.clone())
            })
        })
        .collect();
    let freed = !expired.is_empty();
    for (key, session_id, lease_id) in expired {
        if let Some(path) = state.paths.get_mut(&key)
            && path
                .holder
                .as_ref()
                .is_some_and(|holder| holder.lease_id == lease_id)
        {
            path.holder = None;
        }
        if let Some(leases) = state.held.get_mut(&session_id) {
            if leases.get(&key).is_some_and(|id| id == &lease_id) {
                leases.remove(&key);
            }
            if leases.is_empty() {
                state.held.remove(&session_id);
            }
        }
    }
    freed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_normalize_against_the_project_root() {
        let (key, display) = normalize_touch_path("C:\\Repo\\App", "src\\Parser.rs").unwrap();
        assert_eq!(display, "src/Parser.rs");
        if cfg!(windows) {
            assert_eq!(key, "c:/repo/app/src/parser.rs");
        } else {
            assert_eq!(key, "c:/Repo/App/src/Parser.rs");
        }
        let (same_key, _) = normalize_touch_path("c:/repo/app", "C:/Repo/App/src/../src/Parser.rs").unwrap();
        assert_eq!(key, same_key);
        assert!(normalize_touch_path("C:/repo", "  ").is_none());
    }

    #[test]
    fn peers_exclude_self_other_roots_and_expired_touches() {
        let touches = FileTouches::new();
        let now = 10_000_000;
        let path = normalize_touch_path("C:/repo", "src/lib.rs").unwrap().0;
        let a = FileTouch::new("a", "lead", "C:/repo", "src/lib.rs", TouchOp::Edit, now - 5_000).unwrap();
        let b = FileTouch::new("b", "worker", "C:/repo", "src/lib.rs", TouchOp::Write, now - 2_000).unwrap();
        let old = FileTouch::new("old", "old", "C:/repo", "src/lib.rs", TouchOp::Edit, now - TOUCH_TTL_MS - 1).unwrap();
        let other = FileTouch::new("other", "other", "C:/other", "src/lib.rs", TouchOp::Edit, now - 1_000).unwrap();
        for touch in [a, b, old, other] {
            touches.record(touch, now);
        }
        let peers = touches.peer_touches("a", "C:/repo", &path, now);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].session_id, "b");
        assert_eq!(peers[0].label, "worker");
        assert_eq!(touches.latest_display_path("a", now).as_deref(), Some("src/lib.rs"));

        touches.clear_session("b");
        assert!(touches.peer_touches("a", "C:/repo", &path, now).is_empty());
        assert!(touches.touch_count() <= 3);
    }

    #[test]
    fn notices_are_short_and_advisory() {
        let now = 10_000_000;
        let touch = FileTouch::new("b", "worker", "C:/repo", "src/lib.rs", TouchOp::Edit, now - 120_000).unwrap();
        let pre = format_precheck_notice(std::slice::from_ref(&touch), now).unwrap();
        assert!(pre.contains("worker edited src/lib.rs (2m ago)"), "{pre}");
        assert!(pre.contains("notice, not a lock"), "{pre}");
        let peer = format_peer_notice("lead", &touch);
        assert!(peer.contains("lead just edited src/lib.rs"), "{peer}");
        assert_eq!(age_label(now - 5_000, now), "just now");
        assert_eq!(age_label(now - 2 * 60 * 60_000, now), "2h ago");
    }

    #[test]
    fn stale_peer_tracks_changes_after_the_last_read_or_write() {
        let touches = FileTouches::new();
        let root = "C:/repo";
        let path = normalize_touch_path(root, "src/lib.rs").unwrap().0;
        let now = 10_000_000;
        assert!(touches.stale_peer("a", root, &path, now).is_none());

        touches.mark_seen("a", &path, now - 1_000);
        let peer = FileTouch::new("b", "worker", root, "src/lib.rs", TouchOp::Edit, now - 500).unwrap();
        touches.record(peer, now);
        let stale = touches.stale_peer("a", root, &path, now).unwrap();
        assert_eq!(stale.label, "worker");
        assert!(format_stale_notice(&stale, now).contains("changed after you last read it"));

        // Reading the file again clears the staleness.
        touches.mark_seen("a", &path, now);
        assert!(touches.stale_peer("a", root, &path, now).is_none());

        // The writer's own touch also counts as knowing the content.
        let own = FileTouch::new("a", "lead", root, "src/lib.rs", TouchOp::Edit, now + 1).unwrap();
        touches.record(own, now + 1);
        assert!(touches.stale_peer("a", root, &path, now + 1).is_none());

        // A session that never read the file is stale once a peer touched it.
        assert!(touches.stale_peer("c", root, &path, now + 1).is_some());
    }

    #[test]
    fn leases_are_exclusive_and_granted_in_arrival_order() {
        use std::sync::mpsc::channel;

        let leases = std::sync::Arc::new(FileLeases::new());
        let first = leases.acquire("a", "src/lib.rs", 1_000, 10);
        let lease_a = match first {
            LeaseOutcome::Granted { lease_id, waited_ms } => {
                assert_eq!(waited_ms, 0);
                lease_id
            }
            other => panic!("first acquire must win: {other:?}"),
        };

        let (tx, rx) = channel();
        let spawn_waiter = |session: &'static str| {
            let leases = leases.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                let outcome = leases.acquire(session, "src/lib.rs", 5_000, 10);
                tx.send((session, outcome)).unwrap();
            })
        };
        let waiter_b = spawn_waiter("b");
        std::thread::sleep(Duration::from_millis(60));
        let waiter_c = spawn_waiter("c");
        std::thread::sleep(Duration::from_millis(60));

        // Nobody can steal the lease while it is held.
        assert!(matches!(
            leases.acquire("d", "src/lib.rs", 0, 10),
            LeaseOutcome::TimedOut { holder: Some(holder), .. } if holder == "a"
        ));

        assert!(leases.release("a", &lease_a));
        let (session, outcome) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(session, "b", "the first waiter must be granted first");
        let lease_b = match outcome {
            LeaseOutcome::Granted { lease_id, waited_ms } => {
                assert!(waited_ms >= 0);
                lease_id
            }
            other => panic!("b must be granted: {other:?}"),
        };
        assert!(!leases.release("b", "not-a-lease"));
        assert!(leases.release("b", &lease_b));

        let (session, outcome) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(session, "c", "waiters are served in FIFO order");
        let lease_c = match outcome {
            LeaseOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("c must be granted: {other:?}"),
        };
        assert!(leases.release("c", &lease_c));
        waiter_b.join().unwrap();
        waiter_c.join().unwrap();

        // Once every waiter is done the path is free again.
        assert!(matches!(
            leases.acquire("e", "src/lib.rs", 0, 10),
            LeaseOutcome::Granted { .. }
        ));
    }

    #[test]
    fn a_timed_out_waiter_leaves_the_queue_and_the_lease_expires() {
        let leases = FileLeases::new();
        let lease_a = match leases.acquire("a", "src/lib.rs", 0, 1_000) {
            LeaseOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("a must win: {other:?}"),
        };
        assert!(matches!(
            leases.acquire("b", "src/lib.rs", 40, 1_000),
            LeaseOutcome::TimedOut { holder: Some(holder), waiters_ahead: 0 } if holder == "a"
        ));
        // The timed-out waiter is gone, so a new writer sees only the holder.
        assert!(matches!(
            leases.acquire("c", "src/lib.rs", 0, 1_000),
            LeaseOutcome::TimedOut { holder: Some(holder), waiters_ahead: 0 } if holder == "a"
        ));

        // A lease left behind by a dead process expires after its TTL.
        let later = 1_000 + LEASE_TTL_MS + 1;
        let lease_b = match leases.acquire("b", "src/lib.rs", 0, later) {
            LeaseOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("expired lease must be reclaimed: {other:?}"),
        };
        assert!(!leases.release("a", &lease_a), "the expired holder is gone");
        assert!(leases.release("b", &lease_b));

        // Ending a session releases what it held and drops it from queues.
        let lease_c = match leases.acquire("c", "src/lib.rs", 0, later) {
            LeaseOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("c must be granted: {other:?}"),
        };
        leases.clear_session("c");
        assert!(!leases.release("c", &lease_c));
        assert!(matches!(
            leases.acquire("d", "src/lib.rs", 0, later),
            LeaseOutcome::Granted { .. }
        ));
    }

    #[test]
    fn only_one_path_is_held_per_call_and_other_paths_stay_free() {
        let leases = FileLeases::new();
        let lease_a = match leases.acquire("a", "src/a.rs", 0, 10) {
            LeaseOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("a must win: {other:?}"),
        };
        assert!(matches!(
            leases.acquire("b", "src/b.rs", 0, 10),
            LeaseOutcome::Granted { .. }
        ));
        assert!(matches!(
            leases.acquire("b", "src/a.rs", 0, 10),
            LeaseOutcome::TimedOut { holder: Some(holder), .. } if holder == "a"
        ));
        assert!(leases.release("a", &lease_a));
    }
}
