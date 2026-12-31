//! Per-user directories that resolve correctly on every desktop platform.
//!
//! Windows does not set `HOME`, so `$HOME/.local/state` style lookups returned
//! nothing (or a relative path) there. Diagnostics then landed in
//! `%TEMP%\.local\state\...` and other state silently went missing (#5).
//! Every Desktop path that means "the user's home" or "Desktop's durable
//! state" goes through these helpers instead of reading `HOME` directly.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The user's home directory: `HOME` when set and non-empty (Unix, and
/// MSYS/Cygwin shells on Windows), otherwise `USERPROFILE` on Windows, and
/// finally the platform's own lookup.
pub fn home_dir() -> Option<PathBuf> {
    home_dir_from(
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
        cfg!(windows),
    )
    .or_else(std::env::home_dir)
    .filter(|path| !path.as_os_str().is_empty())
}

fn home_dir_from(
    home: Option<OsString>,
    user_profile: Option<OsString>,
    windows: bool,
) -> Option<PathBuf> {
    let non_empty = |value: Option<OsString>| value.filter(|value| !value.is_empty());
    non_empty(home)
        .or_else(|| windows.then(|| non_empty(user_profile)).flatten())
        .map(PathBuf::from)
}

/// The home directory as a UTF-8 string, for shortening displayed paths.
pub fn home_string() -> Option<String> {
    home_dir()?.into_os_string().into_string().ok()
}

/// Jcode's own home (`$JCODE_HOME`, else `~/.jcode`), shared with the CLI.
pub fn jcode_home() -> Option<PathBuf> {
    std::env::var_os("JCODE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".jcode")))
}

/// Desktop's durable state directory: `~/.copie` on every platform.
///
/// `$XDG_STATE_HOME/copie` still wins when set, which isolated tests and
/// scripts use. On first launch the pre-`~/.copie` directory (for example
/// `%LOCALAPPDATA%\copie` on Windows or `~/.local/state/copie` elsewhere) is
/// migrated automatically.
pub fn state_dir() -> Option<PathBuf> {
    if let Some(base) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        let dir = PathBuf::from(base).join("copie");
        adopt_pre_rename_state_dir(&dir);
        return Some(dir);
    }
    let home = home_dir()?;
    let dir = home.join(".copie");
    migrate_state_dir(&dir, &legacy_state_dirs(&home));
    Some(dir)
}

fn legacy_state_dirs(home: &Path) -> Vec<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    legacy_state_dirs_from(local_app_data.as_deref(), home, Platform::current())
}

fn legacy_state_dirs_from(
    local_app_data: Option<&Path>,
    home: &Path,
    platform: Platform,
) -> Vec<PathBuf> {
    let root = match platform {
        Platform::Windows => local_app_data
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join("AppData/Local")),
        Platform::MacOs => home.join("Library/Application Support"),
        Platform::Unix => home.join(".local/state"),
    };
    // `pi-gui` is the pre-rename name; keep adopting it when no copie directory exists.
    vec![root.join("copie"), root.join("pi-gui")]
}

/// Move the old state directory to `~/.copie` once. Idempotent: an existing
/// `~/.copie` is never touched. A failed rename falls back to a recursive copy
/// and then removes the old directory, so the data lives in exactly one place.
/// Errors are recorded for the diagnostics log and never abort startup.
fn migrate_state_dir(target: &Path, legacy: &[PathBuf]) {
    if target.exists() {
        return;
    }
    for old in legacy {
        if !old.is_dir() {
            continue;
        }
        if let Some(parent) = target.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                record_migration_note(format!(
                    "copie: could not create {} for state migration: {error}",
                    parent.display()
                ));
                return;
            }
        }
        match std::fs::rename(old, target) {
            Ok(()) => {
                record_migration_note(format!(
                    "copie: moved state from {} to {}",
                    old.display(),
                    target.display()
                ));
                return;
            }
            Err(error) => {
                record_migration_note(format!(
                    "copie: could not move {} to {}: {error}; copying instead",
                    old.display(),
                    target.display()
                ));
                match copy_dir(old, target) {
                    Ok(()) => match std::fs::remove_dir_all(old) {
                        Ok(()) => record_migration_note(format!(
                            "copie: copied state to {} and removed {}",
                            target.display(),
                            old.display()
                        )),
                        Err(error) => record_migration_note(format!(
                            "copie: copied state to {} but kept {}: {error}",
                            target.display(),
                            old.display()
                        )),
                    },
                    Err(copy_error) => {
                        // Do not leave a half-copied target that would block the
                        // next attempt; the old directory is still intact.
                        let _ = std::fs::remove_dir_all(target);
                        record_migration_note(format!(
                            "copie: could not migrate state from {}: {copy_error}",
                            old.display()
                        ));
                    }
                }
                return;
            }
        }
    }
}

static MIGRATION_NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn record_migration_note(message: String) {
    eprintln!("{message}");
    MIGRATION_NOTES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(message);
}

/// Migration messages recorded before the diagnostics log opened, so the host
/// can write them into `~/.copie/copie.log` once stderr is redirected there.
pub fn take_state_migration_notes() -> Vec<String> {
    std::mem::take(
        &mut *MIGRATION_NOTES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// Config, sessions and provider overrides live under the state directory, so
/// move the directory the app used before it was renamed to `copie` instead of
/// starting empty. A pre-rename `pi-gui` process that is still running keeps
/// its directory open, which blocks the rename on Windows, so fall back to
/// copying its contents there and leave the old directory for the user.
fn adopt_pre_rename_state_dir(dir: &Path) {
    if dir.exists() {
        return;
    }
    let Some(legacy) = dir.parent().map(|parent| parent.join("pi-gui")) else {
        return;
    };
    if !legacy.is_dir() {
        return;
    }
    if std::fs::rename(&legacy, dir).is_err() {
        let _ = copy_dir(&legacy, dir);
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Windows,
    MacOs,
    Unix,
}

impl Platform {
    fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Unix
        }
    }
}

/// Replace a leading home directory with `~`, for compact path labels.
/// Accepts either separator after the home prefix, so Windows paths shorten.
pub fn tilde(path: &str) -> String {
    match home_string() {
        Some(home) => tilde_with(path, &home),
        None => path.to_owned(),
    }
}

fn tilde_with(path: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if home.is_empty() {
        return path.to_owned();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(value: &str) -> Option<OsString> {
        Some(value.into())
    }

    #[test]
    fn windows_home_falls_back_to_user_profile() {
        assert_eq!(
            home_dir_from(None, os(r"C:\Users\ada"), true),
            Some(PathBuf::from(r"C:\Users\ada"))
        );
        assert_eq!(
            home_dir_from(os(""), os(r"C:\Users\ada"), true),
            Some(PathBuf::from(r"C:\Users\ada"))
        );
        // MSYS shells export HOME, which wins.
        assert_eq!(
            home_dir_from(os("/c/Users/ada"), os(r"C:\Users\ada"), true),
            Some(PathBuf::from("/c/Users/ada"))
        );
        // USERPROFILE is meaningless off Windows.
        assert_eq!(home_dir_from(None, os("/x"), false), None);
    }

    #[test]
    fn legacy_directories_follow_each_platform() {
        let home = Path::new("/h");
        assert_eq!(
            legacy_state_dirs_from(Some(Path::new(r"C:\L")), home, Platform::Windows),
            vec![
                PathBuf::from(r"C:\L").join("copie"),
                PathBuf::from(r"C:\L").join("pi-gui"),
            ]
        );
        assert_eq!(
            legacy_state_dirs_from(None, home, Platform::Windows),
            vec![
                PathBuf::from("/h/AppData/Local/copie"),
                PathBuf::from("/h/AppData/Local/pi-gui"),
            ]
        );
        assert_eq!(
            legacy_state_dirs_from(Some(Path::new("/ignored")), home, Platform::Unix),
            vec![
                PathBuf::from("/h/.local/state/copie"),
                PathBuf::from("/h/.local/state/pi-gui"),
            ]
        );
        assert_eq!(
            legacy_state_dirs_from(None, home, Platform::MacOs),
            vec![
                PathBuf::from("/h/Library/Application Support/copie"),
                PathBuf::from("/h/Library/Application Support/pi-gui"),
            ]
        );
    }

    #[test]
    fn state_migration_moves_the_old_directory_and_is_idempotent() {
        let root = std::env::temp_dir().join(format!("copie-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let old = root.join("local/copie");
        std::fs::create_dir_all(old.join("agent/sessions")).unwrap();
        std::fs::write(old.join("config.toml"), "[workspace]\n").unwrap();
        std::fs::write(old.join("agent/sessions/a.jsonl"), "{}").unwrap();
        let target = home.join(".copie");

        migrate_state_dir(&target, &[old.clone()]);
        assert_eq!(std::fs::read_to_string(target.join("config.toml")).unwrap(), "[workspace]\n");
        assert_eq!(std::fs::read_to_string(target.join("agent/sessions/a.jsonl")).unwrap(), "{}");
        assert!(!old.exists(), "the old directory is moved, not duplicated");

        // A second call with a fresh legacy directory must not overwrite ~/.copie.
        let other = root.join("local2/copie");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("config.toml"), "stale").unwrap();
        migrate_state_dir(&target, &[other.clone()]);
        assert_eq!(std::fs::read_to_string(target.join("config.toml")).unwrap(), "[workspace]\n");
        assert!(other.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tilde_handles_both_separators() {
        assert_eq!(tilde_with("/home/a/src", "/home/a"), "~/src");
        assert_eq!(tilde_with("/home/a", "/home/a/"), "~");
        assert_eq!(tilde_with("/home/ab", "/home/a"), "/home/ab");
        assert_eq!(tilde_with(r"C:\Users\a\src", r"C:\Users\a"), r"~\src");
        assert_eq!(tilde_with("/x", ""), "/x");
    }

    #[test]
    fn adopt_pre_rename_state_dir_moves_the_old_directory() {
        let root = std::env::temp_dir().join(format!("copie-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let legacy = root.join("pi-gui");
        std::fs::create_dir_all(legacy.join("agent")).unwrap();
        std::fs::write(legacy.join("agent/session.jsonl"), "hi").unwrap();
        let dir = root.join("copie");

        adopt_pre_rename_state_dir(&dir);
        assert_eq!(std::fs::read_to_string(dir.join("agent/session.jsonl")).unwrap(), "hi");
        assert!(!legacy.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_home_resolves() {
        assert!(home_dir().is_some());
        assert!(state_dir().is_some());
    }
}
