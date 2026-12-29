//! Terminal chrome helpers: path/git detection, OSC 7 parsing and glass tones.

use crate::theme::Theme;
use gpui::Rgba;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GitInfo {
    pub(super) branch: String,
}

/// Read the branch checked out in the nearest enclosing repository without
/// spawning Git. Follows linked worktree gitdir files.
pub(super) fn probe_git(directory: &Path) -> Option<GitInfo> {
    for ancestor in directory.ancestors() {
        let marker = ancestor.join(".git");
        let gitdir = if marker.is_dir() {
            marker
        } else if marker.is_file() {
            let Ok(contents) = std::fs::read_to_string(&marker) else {
                continue;
            };
            let Some(relative) = contents.trim().strip_prefix("gitdir:").map(str::trim) else {
                continue;
            };
            ancestor.join(relative)
        } else {
            continue;
        };
        let Ok(head) = std::fs::read_to_string(gitdir.join("HEAD")) else {
            continue;
        };
        let head = head.trim();
        let branch = match head.strip_prefix("ref:") {
            Some(reference) => {
                let reference = reference.trim();
                reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(reference)
                    .to_owned()
            }
            None => crate::i18n::tr_fmt(
                "detached {}",
                &[&head.chars().take(8).collect::<String>()],
            ),
        };
        return Some(GitInfo { branch });
    }
    None
}

/// Parse an OSC 7 payload (without the `7;` command prefix) into a local path.
/// Handles standard `file://host/path` URLs and our host's encoded raw path.
pub(super) fn parse_osc7(raw: &[u8]) -> Option<PathBuf> {
    let payload = raw.strip_prefix(b"7;")?;
    let text = std::str::from_utf8(payload).ok()?;
    let text = if let Some(url) = text.strip_prefix("file://") {
        let path = url.find('/').map(|index| &url[index..]).unwrap_or(url);
        let bytes = percent_decode(path.as_bytes());
        String::from_utf8(bytes).ok()?
    } else {
        let bytes = percent_decode(text.as_bytes());
        String::from_utf8(bytes).ok()?
    };
    let mut path = text.as_str();
    #[cfg(windows)]
    {
        // file:///C:/Users -> /C:/Users
        if let Some(stripped) = path.strip_prefix('/')
            && stripped.as_bytes().get(1) == Some(&b':')
        {
            path = stripped;
        }
        let normalized = path.replace('/', "\\");
        if normalized.is_empty() {
            return None;
        }
        return Some(PathBuf::from(normalized));
    }
    #[cfg(not(windows))]
    {
        if !path.starts_with('/') {
            return None;
        }
        Some(PathBuf::from(path))
    }
}

fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            decoded.push(high << 4 | low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    decoded
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn display_path(directory: &Path) -> String {
    let path = directory.to_string_lossy();
    let compact = crate::platform_dirs::tilde(&path);
    if compact == "~" {
        crate::i18n::tr("~ (home)").to_string()
    } else {
        compact
    }
}

/// Translucent glass surface layers derived from the active theme so every
/// palette (including light and translucent Glass) stays legible.
pub(super) struct GlassColors {
    pub(super) top: Rgba,
    pub(super) bottom: Rgba,
    pub(super) border: Rgba,
    pub(super) sheen: Rgba,
    pub(super) base: Rgba,
}

pub(super) fn glass_colors(theme: &Theme, focused: bool) -> GlassColors {
    let base = theme.panel_background(focused);
    let top = base
        .blend(theme.TEXT.opacity(if focused { 0.075 } else { 0.045 }))
        .blend(theme.ACCENT.opacity(if focused { 0.055 } else { 0.025 }));
    let bottom = base
        .blend(theme.BG.opacity(if focused { 0.30 } else { 0.20 }))
        .blend(theme.ACCENT.opacity(0.02));
    GlassColors {
        top,
        bottom,
        border: theme.TEXT.opacity(if focused { 0.18 } else { 0.10 }),
        sheen: theme.TEXT.opacity(if focused { 0.07 } else { 0.035 }),
        base: bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_parses_host_and_file_url_payloads() {
        let path = if cfg!(windows) {
            "C:\\Users\\example\\My Project"
        } else {
            "/home/example/My Project"
        };
        let encoded = path.replace(' ', "%20");
        let custom = format!("7;{encoded}").into_bytes();
        assert_eq!(parse_osc7(&custom), Some(PathBuf::from(path)));
        let url = if cfg!(windows) {
            format!("7;file:///C:/Users/example/My%20Project")
        } else {
            format!("7;file://host{}", encoded)
        };
        assert_eq!(parse_osc7(url.as_bytes()), Some(PathBuf::from(path)));
        assert!(parse_osc7(b"2;title").is_none());
    }

    #[test]
    fn git_probe_finds_branch_and_detached_head() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature/completion\n").unwrap();
        let nested = repo.join("src");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(
            probe_git(&nested).unwrap().branch,
            "feature/completion"
        );
        std::fs::write(repo.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(probe_git(&repo).unwrap().branch, "detached 01234567");
        assert!(probe_git(temp.path()).is_none());
    }
}
