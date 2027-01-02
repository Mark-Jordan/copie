//! Project registry, the Personal Agent record, and the shared canonical root.
//!
//! The registry is the blackboard for "which projects exist, who leads them
//! and what happened last". The Bridge is its only writer: every record is one
//! JSON file under `<state>/projects/`, written atomically so a crash never
//! leaves a half record behind. `canonical_root` is defined once here and
//! reused by the extension path policy and the sidebar grouping.

use super::subagents::{now_ms, state_dir};

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Project origins: a project a person registered versus one the Personal
/// Agent created through `project_create`.
pub const ORIGIN_USER: &str = "user";
pub const ORIGIN_AGENT: &str = "agent";

/// Project status values. `waiting_agent` waits for Personal; `waiting_user`
/// waits for the person. Only `ask_user` / a direct user reply reaches
/// `waiting_user`.
pub const STATUS_STARTING: &str = "starting";
pub const STATUS_IDLE: &str = "idle";
pub const STATUS_WORKING: &str = "working";
pub const STATUS_BLOCKED: &str = "blocked";
pub const STATUS_WAITING_AGENT: &str = "waiting_agent";
pub const STATUS_WAITING_USER: &str = "waiting_user";
pub const STATUS_DONE: &str = "done";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_ARCHIVED: &str = "archived";

/// `project_id` is `proj-<8hex>`: stable across renames and never derived from
/// the root, so moving a directory keeps the same project identity.
pub(super) fn new_id(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    let sequence = SEQ.fetch_add(1, Ordering::Relaxed);
    // SplitMix-style mix so ids from the same millisecond still differ.
    let mut mixed = nanos ^ (sequence.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    mixed ^= mixed >> 33;
    mixed = mixed.wrapping_mul(0xff51_afd7_ed55_8ccd);
    mixed ^= mixed >> 33;
    format!("{prefix}-{:08x}", (mixed & 0xffff_ffff) as u32)
}

/// Normalize a path string the way both repos compare roots: forward slashes
/// and a lowercase Windows drive letter.
pub fn normalize_path_string(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    // `fs::canonicalize` on Windows returns a `\\?\` verbatim prefix; strip it
    // so a canonical root compares equal to the same path spelled normally.
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw).to_string();
    let mut chars: Vec<char> = raw.chars().collect();
    if chars.len() >= 2 && chars[1] == ':' && chars[0].is_ascii_uppercase() {
        chars[0] = chars[0].to_ascii_lowercase();
    }
    let mut text: String = chars.into_iter().collect();
    while text.len() > 1 && text.ends_with('/') {
        text.pop();
    }
    text
}

/// Canonical project root: the git toplevel when the directory is inside a
/// repository, otherwise the canonicalized directory itself.
pub fn canonical_root(path: &Path) -> String {
    let absolute = fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    });
    let directory = if absolute.is_file() {
        absolute
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| absolute.clone())
    } else {
        absolute.clone()
    };
    if let Ok(output) = crate::platform::no_console_window(&mut std::process::Command::new("git"))
        .arg("-C")
        .arg(&directory)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        && output.status.success()
    {
        let toplevel = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !toplevel.is_empty() {
            return normalize_path_string(Path::new(&toplevel));
        }
    }
    normalize_path_string(&absolute)
}

/// Clean a project name into one directory component.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "project".into()
    } else {
        slug.chars().take(48).collect()
    }
}

fn has_parent_component(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

/// Resolve where a new project lives. `created_dir` reports whether this call
/// created the directory (拍板 3: creating a project may create its folder).
pub fn resolve_project_root(
    personal_cwd: &Path,
    name: &str,
    explicit_root: Option<&str>,
) -> Result<(PathBuf, bool), String> {
    let explicit = explicit_root
        .map(str::trim)
        .filter(|root| !root.is_empty());
    let (path, relative_to_personal) = match explicit {
        Some(root) => {
            let raw = PathBuf::from(root);
            if has_parent_component(&raw) {
                return Err(format!("E_LIMIT: project root may not contain '..': {root}"));
            }
            let relative = raw.is_relative();
            (if relative { personal_cwd.join(raw) } else { raw }, relative)
        }
        None => (personal_cwd.join(slugify(name)), true),
    };
    let existed = path.exists();
    if existed {
        if !path.is_dir() {
            return Err(format!(
                "E_LIMIT: project root is not a directory: {}",
                path.display()
            ));
        }
    } else {
        fs::create_dir_all(&path)
            .map_err(|error| format!("could not create project directory {}: {error}", path.display()))?;
    }
    let canonical = fs::canonicalize(&path)
        .map_err(|error| format!("could not resolve project root {}: {error}", path.display()))?;
    // A relative or generated root must stay under the Personal Agent's cwd:
    // a symlink or `..` that escaped it is refused, never silently accepted.
    if relative_to_personal {
        let base = fs::canonicalize(personal_cwd).map_err(|error| {
            format!(
                "could not resolve personal directory {}: {error}",
                personal_cwd.display()
            )
        })?;
        if !canonical.starts_with(&base) {
            let _ = fs::remove_dir(&canonical);
            return Err(format!(
                "E_LIMIT: project root escapes the personal directory: {}",
                canonical.display()
            ));
        }
    }
    Ok((canonical, !existed))
}

/// One registered project. `agent_session_id` is its Project Lead session.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProjectRecord {
    pub project_id: String,
    pub name: String,
    pub goal: String,
    pub root: String,
    /// `user` when a person registered it, `agent` when `project_create` did.
    pub origin: String,
    pub created_dir: bool,
    pub created_by_session_id: Option<String>,
    pub agent_session_id: String,
    pub agent_session_file: Option<String>,
    /// `starting`, `idle`, `working`, `blocked`, `waiting_agent`,
    /// `waiting_user`, `done`, `failed`, or `archived`.
    pub status: String,
    pub last_summary: String,
    pub model: Option<String>,
    /// The task id of the latest Personal dispatch; token usage and the task
    /// budget are attributed to it until the next dispatch.
    pub active_task_id: Option<String>,
    /// Overrides the default 3 active workers; valid range 1..=4.
    pub worker_limit: Option<u32>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub archived: bool,
}

impl ProjectRecord {
    /// What `project_list`/`project_status` show: never the worker list.
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "project_id": self.project_id,
            "name": self.name,
            "goal": self.goal,
            "root": self.root,
            "origin": self.origin,
            "status": self.status,
            "last_summary": self.last_summary,
            "agent_session_id": self.agent_session_id,
            "updated_at_ms": self.updated_at_ms,
        })
    }
}

/// The Personal Agent's own session record (`<state>/personal.json`). It is
/// not a project and never appears under `projects/`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PersonalRecord {
    pub session_id: String,
    pub session_file: Option<String>,
    pub cwd: String,
    /// Sessions replaced by a directory switch; kept in history, never hidden.
    pub previous_session_ids: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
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

fn write_json_atomic(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("could not serialize {}: {error}", path.display()))?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)
        .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path)
        .map_err(|error| format!("could not replace {}: {error}", path.display()))
}

pub fn personal_path_in(directory: &Path) -> PathBuf {
    directory.join("personal.json")
}

pub fn load_personal_at(directory: &Path) -> Option<PersonalRecord> {
    let text = fs::read_to_string(personal_path_in(directory)).ok()?;
    let record: PersonalRecord = serde_json::from_str(&text).ok()?;
    (!record.session_id.trim().is_empty()).then_some(record)
}

pub fn save_personal_at(directory: &Path, record: &PersonalRecord) -> Result<(), String> {
    write_json_atomic(&personal_path_in(directory), record)
}

pub fn load_personal() -> Option<PersonalRecord> {
    load_personal_at(&state_dir())
}

pub fn save_personal(record: &PersonalRecord) -> Result<(), String> {
    save_personal_at(&state_dir(), record)
}

/// The project registry under `<state>/projects/`.
pub struct ProjectStore {
    directory: PathBuf,
    entries: Mutex<std::collections::HashMap<String, ProjectRecord>>,
}

impl Default for ProjectStore {
    fn default() -> Self {
        Self::with_directory(state_dir().join("projects"))
    }
}

impl ProjectStore {
    pub fn with_directory(directory: PathBuf) -> Self {
        Self {
            directory,
            entries: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn path_for(&self, project_id: &str) -> PathBuf {
        self.directory
            .join(format!("{}.json", safe_id(project_id)))
    }

    pub fn get(&self, project_id: &str) -> Option<ProjectRecord> {
        if let Some(record) = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(project_id)
            .cloned()
        {
            return Some(record);
        }
        let text = fs::read_to_string(self.path_for(project_id)).ok()?;
        let record: ProjectRecord = serde_json::from_str(&text).ok()?;
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(project_id.to_string(), record.clone());
        Some(record)
    }

    /// Every registered project, newest activity first.
    pub fn list(&self) -> Vec<ProjectRecord> {
        let mut records: std::collections::HashMap<String, ProjectRecord> =
            std::collections::HashMap::new();
        if let Ok(entries) = fs::read_dir(&self.directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("json") {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(record) = serde_json::from_str::<ProjectRecord>(&text) else {
                    continue;
                };
                records.insert(record.project_id.clone(), record);
            }
        }
        for (id, record) in self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
        {
            records.insert(id.clone(), record.clone());
        }
        let mut list: Vec<ProjectRecord> = records.into_values().collect();
        list.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.project_id.cmp(&b.project_id))
        });
        list
    }

    pub fn put(&self, record: ProjectRecord) -> Result<(), String> {
        write_json_atomic(&self.path_for(&record.project_id), &record)?;
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(record.project_id.clone(), record);
        Ok(())
    }

    /// Apply `update` to one record and persist it, returning the new value.
    pub fn update(
        &self,
        project_id: &str,
        update: impl FnOnce(&mut ProjectRecord),
    ) -> Option<ProjectRecord> {
        let mut record = self.get(project_id)?;
        update(&mut record);
        record.updated_at_ms = now_ms();
        let _ = self.put(record.clone());
        Some(record)
    }

    pub fn remove(&self, project_id: &str) -> Option<ProjectRecord> {
        let removed = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(project_id)
            .or_else(|| self.get(project_id));
        let _ = fs::remove_file(self.path_for(project_id));
        removed
    }

    /// The project already registered at this canonical root, if any.
    pub fn find_by_root(&self, root: &str) -> Option<ProjectRecord> {
        self.list()
            .into_iter()
            .find(|record| record.root == root && !record.archived)
    }

    pub fn find_by_agent_session(&self, session_id: &str) -> Option<ProjectRecord> {
        self.list()
            .into_iter()
            .find(|record| record.agent_session_id == session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_and_old_files_default_new_fields() {
        let directory = tempfile::tempdir().unwrap();
        let store = ProjectStore::with_directory(directory.path().join("projects"));
        let record = ProjectRecord {
            project_id: "proj-1".into(),
            name: "Demo".into(),
            goal: "ship".into(),
            root: "/tmp/demo".into(),
            origin: ORIGIN_AGENT.into(),
            created_dir: true,
            created_by_session_id: Some("personal-1".into()),
            agent_session_id: "lead-1".into(),
            status: STATUS_STARTING.into(),
            created_at_ms: 1,
            updated_at_ms: 2,
            ..Default::default()
        };
        store.put(record.clone()).unwrap();
        let reopened = ProjectStore::with_directory(directory.path().join("projects"));
        assert_eq!(reopened.get("proj-1").unwrap(), record);

        let legacy = serde_json::json!({"project_id": "proj-old", "name": "Old", "root": "/tmp/old"});
        let parsed: ProjectRecord = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.origin, "");
        assert!(!parsed.created_dir);
        assert_eq!(parsed.agent_session_id, "");
    }

    #[test]
    fn root_lookup_is_idempotent_and_archived_projects_do_not_match() {
        let directory = tempfile::tempdir().unwrap();
        let store = ProjectStore::with_directory(directory.path().join("projects"));
        let mut record = ProjectRecord {
            project_id: "proj-1".into(),
            root: "/tmp/demo".into(),
            ..Default::default()
        };
        store.put(record.clone()).unwrap();
        assert_eq!(store.find_by_root("/tmp/demo").unwrap().project_id, "proj-1");
        assert!(store.find_by_root("/tmp/other").is_none());
        record.project_id = "proj-2".into();
        record.archived = true;
        store.put(record).unwrap();
        assert_eq!(store.find_by_root("/tmp/demo").unwrap().project_id, "proj-1");
    }

    #[test]
    fn canonical_root_prefers_git_toplevel_and_normalizes_separators() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repo");
        fs::create_dir_all(root.join("nested")).unwrap();
        // Not a repository yet: the canonical directory itself is the root.
        let plain = canonical_root(&root.join("nested"));
        assert_eq!(plain, normalize_path_string(&fs::canonicalize(root.join("nested")).unwrap()));
        assert!(!plain.contains('\\'));
        if std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
        {
            let nested = canonical_root(&root.join("nested"));
            assert_eq!(nested, normalize_path_string(&fs::canonicalize(&root).unwrap()));
        }
    }

    #[test]
    fn project_root_is_created_under_personal_cwd_and_rejects_escapes() {
        let directory = tempfile::tempdir().unwrap();
        let personal = directory.path().join("home");
        fs::create_dir_all(&personal).unwrap();
        let (root, created) = resolve_project_root(&personal, "My New Project!", None).unwrap();
        assert!(created);
        assert_eq!(root.file_name().unwrap(), "my-new-project");
        assert!(root.starts_with(fs::canonicalize(&personal).unwrap()));

        // An existing directory is registered without creating anything.
        let (again, created) = resolve_project_root(&personal, "My New Project!", None).unwrap();
        assert!(!created);
        assert_eq!(again, root);

        // `..` and relative escapes are refused.
        assert!(resolve_project_root(&personal, "x", Some("../outside")).is_err());
        assert!(resolve_project_root(&personal, "x", Some("a/../../outside")).is_err());

        // An explicit absolute directory outside the personal cwd is allowed.
        let elsewhere = directory.path().join("elsewhere");
        let (explicit, created) =
            resolve_project_root(&personal, "x", Some(elsewhere.to_str().unwrap())).unwrap();
        assert!(created);
        assert_eq!(explicit, fs::canonicalize(&elsewhere).unwrap());

        // A file is not a project root.
        let file = personal.join("file.txt");
        fs::write(&file, "x").unwrap();
        assert!(resolve_project_root(&personal, "x", Some(file.to_str().unwrap())).is_err());
    }

    #[test]
    fn personal_record_round_trips_and_needs_a_session() {
        let directory = tempfile::tempdir().unwrap();
        assert!(load_personal_at(directory.path()).is_none());
        let record = PersonalRecord {
            session_id: "personal-1".into(),
            session_file: Some("/tmp/personal.jsonl".into()),
            cwd: "/home/user".into(),
            previous_session_ids: vec!["personal-0".into()],
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        save_personal_at(directory.path(), &record).unwrap();
        assert_eq!(load_personal_at(directory.path()).unwrap(), record);
        fs::write(personal_path_in(directory.path()), r#"{"session_id":""}"#).unwrap();
        assert!(load_personal_at(directory.path()).is_none());
    }

    #[test]
    fn ids_are_prefixed_and_unique() {
        let first = new_id("proj");
        let second = new_id("proj");
        assert!(first.starts_with("proj-"));
        assert_eq!(first.len(), "proj-".len() + 8);
        assert_ne!(first, second);
    }
}
