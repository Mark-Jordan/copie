//! Lightweight file-touch coordination for sessions sharing a project tree.
//!
//! The Bridge is a single process that already sees every extension hook and
//! every control RPC, so a small in-memory table is enough: tools report
//! successful modifications, and before a modification the extension asks
//! whether another session in the same project root recently touched the file.
//! Notices are advisory (optimistic concurrency); nothing is locked or blocked.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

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
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        for entries in inner.values_mut() {
            entries.retain(|touch| touch.session_id != session_id);
        }
        inner.retain(|_, entries| !entries.is_empty());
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
}
