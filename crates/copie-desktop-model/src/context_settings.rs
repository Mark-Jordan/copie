//! Per-session context controls shared with the pi runtime extension.
//!
//! The desktop owns `<agent-dir>/copie-context.json`; the bundled extension
//! reads it before every provider request (image retention) and after a turn
//! settles (auto-compaction threshold). Values are validated here so a corrupt
//! or hand-edited file can never make the runtime compact or prune wildly.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE_NAME: &str = "copie-context.json";
/// Hard ceiling for a user-supplied window; far above any real model.
pub const MAX_CONTEXT_WINDOW: u64 = 10_000_000;
/// Hard ceiling for retained images; the UI only offers small counts.
pub const MAX_KEEP_RECENT_IMAGES: u32 = 1_000;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionContextSettings {
    /// Session-only context window override. `None` follows the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Keep only the newest N images in model context. `None` keeps all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_recent_images: Option<u32>,
}

impl SessionContextSettings {
    fn sanitize(mut self) -> Self {
        self.context_window = self
            .context_window
            .filter(|window| (1..=MAX_CONTEXT_WINDOW).contains(window));
        self.keep_recent_images = self
            .keep_recent_images
            .filter(|keep| *keep <= MAX_KEEP_RECENT_IMAGES);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.context_window.is_none() && self.keep_recent_images.is_none()
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ContextFile {
    sessions: BTreeMap<String, SessionContextSettings>,
}

pub fn path_at(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

fn read_at(dir: &Path) -> ContextFile {
    let Ok(text) = fs::read_to_string(path_at(dir)) else {
        return ContextFile::default();
    };
    serde_json::from_str::<ContextFile>(&text)
        .map(|file| ContextFile {
            sessions: file
                .sessions
                .into_iter()
                .filter(|(id, _)| !id.trim().is_empty())
                .map(|(id, settings)| (id, settings.sanitize()))
                .filter(|(_, settings)| !settings.is_empty())
                .collect(),
        })
        .unwrap_or_default()
}

/// Read one session's overrides. Missing or corrupt files fall back to defaults.
pub fn load_at(dir: &Path, session_id: &str) -> SessionContextSettings {
    if session_id.trim().is_empty() {
        return SessionContextSettings::default();
    }
    read_at(dir)
        .sessions
        .remove(session_id)
        .unwrap_or_default()
}

/// Persist one session's overrides. Empty settings remove the session entry.
pub fn save_at(
    dir: &Path,
    session_id: &str,
    settings: &SessionContextSettings,
) -> Result<(), String> {
    if session_id.trim().is_empty() {
        return Err("session id is empty".to_string());
    }
    let settings = settings.clone().sanitize();
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    write_locked(dir, session_id, settings)
}

/// Update only the fields the caller touches, preserving concurrent changes
/// from the other writer (desktop UI and session worker share this file).
pub fn update_at(
    dir: &Path,
    session_id: &str,
    update: impl FnOnce(&mut SessionContextSettings),
) -> Result<(), String> {
    if session_id.trim().is_empty() {
        return Err("session id is empty".to_string());
    }
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let mut settings = read_at(dir).sessions.remove(session_id).unwrap_or_default();
    update(&mut settings);
    write_locked(dir, session_id, settings.sanitize())
}

fn write_locked(
    dir: &Path,
    session_id: &str,
    settings: SessionContextSettings,
) -> Result<(), String> {
    let mut file = read_at(dir);
    if settings.is_empty() {
        file.sessions.remove(session_id);
    } else {
        file.sessions.insert(session_id.to_string(), settings);
    }
    if let Err(error) = fs::create_dir_all(dir) {
        return Err(format!("could not create agent directory: {error}"));
    }
    let text = serde_json::to_string_pretty(&file)
        .map_err(|error| format!("could not encode context settings: {error}"))?;
    fs::write(path_at(dir), text)
        .map_err(|error| format!("could not save context settings: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_one_session_without_touching_others() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        save_at(
            dir,
            "a",
            &SessionContextSettings {
                context_window: Some(360_000),
                keep_recent_images: Some(1),
            },
        )
        .unwrap();
        save_at(
            dir,
            "b",
            &SessionContextSettings {
                context_window: Some(1_000_000),
                keep_recent_images: None,
            },
        )
        .unwrap();
        assert_eq!(
            load_at(dir, "a"),
            SessionContextSettings {
                context_window: Some(360_000),
                keep_recent_images: Some(1),
            }
        );
        assert_eq!(
            load_at(dir, "b"),
            SessionContextSettings {
                context_window: Some(1_000_000),
                keep_recent_images: None,
            }
        );
        assert_eq!(load_at(dir, "missing"), SessionContextSettings::default());
    }

    #[test]
    fn empty_settings_remove_the_entry_and_invalid_values_are_ignored() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        save_at(
            dir,
            "a",
            &SessionContextSettings {
                context_window: Some(200_000),
                keep_recent_images: Some(2),
            },
        )
        .unwrap();
        save_at(dir, "a", &SessionContextSettings::default()).unwrap();
        assert_eq!(load_at(dir, "a"), SessionContextSettings::default());

        fs::write(
            path_at(dir),
            r#"{"sessions":{"a":{"context_window":0,"keep_recent_images":99999},"b":{"context_window":400000}}}"#,
        )
        .unwrap();
        assert_eq!(load_at(dir, "a"), SessionContextSettings::default());
        assert_eq!(
            load_at(dir, "b"),
            SessionContextSettings {
                context_window: Some(400_000),
                keep_recent_images: None,
            }
        );
    }

    #[test]
    fn update_keeps_fields_the_caller_did_not_touch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        save_at(
            dir,
            "a",
            &SessionContextSettings {
                context_window: None,
                keep_recent_images: Some(2),
            },
        )
        .unwrap();
        update_at(dir, "a", |settings| settings.context_window = Some(360_000)).unwrap();
        assert_eq!(
            load_at(dir, "a"),
            SessionContextSettings {
                context_window: Some(360_000),
                keep_recent_images: Some(2),
            }
        );
    }

    #[test]
    fn corrupt_files_fall_back_to_defaults() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(path_at(temp.path()), "{ not json").unwrap();
        assert_eq!(load_at(temp.path(), "a"), SessionContextSettings::default());
        assert!(save_at(temp.path(), "", &SessionContextSettings::default()).is_err());
    }
}
