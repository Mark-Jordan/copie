//! Reads the files and images a session already shows, and nothing else.
//!
//! A phone may open any path below the session's working directory, because
//! that is the scope the transcript itself describes: tool cards, edits and
//! attached files all live there. Everything above it, every drive root, and
//! every symlink that escapes it is refused. The daemon's own file API is
//! never forwarded: it is broader than what a phone needs, and it cannot serve
//! image bytes at all.

use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Longest single text preview. Long files are truncated, never summarised.
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
/// Screenshots and photos from a phone camera land well below this.
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Directory,
    Text,
    Image(&'static str),
    Binary,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => "dir",
            Self::Text => "text",
            Self::Image(_) => "image",
            Self::Binary => "binary",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxError {
    /// Outside the session root, or a path shape the gateway never accepts.
    Denied,
    NotFound,
    NotText,
    TooLarge,
}

impl SandboxError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Denied => "Path is outside this session's folder",
            Self::NotFound => "No such file",
            Self::NotText => "That file is not text",
            Self::TooLarge => "That file is too large to preview",
        }
    }

    pub fn status(self) -> u16 {
        match self {
            Self::Denied => 403,
            Self::NotFound => 404,
            Self::NotText => 415,
            Self::TooLarge => 413,
        }
    }
}

impl From<std::io::Error> for SandboxError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::Denied,
            _ => Self::NotFound,
        }
    }
}

/// One directory row. `path` is always relative to the session root and uses
/// `/` so the browser never has to know the host's separator.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub kind: &'static str,
}

/// Canonical root for a session working directory.
pub fn canonical_root(root: &str) -> Result<PathBuf, SandboxError> {
    let root = root.trim();
    if root.is_empty() {
        return Err(SandboxError::NotFound);
    }
    let canonical = fs::canonicalize(root)?;
    if !canonical.is_dir() {
        return Err(SandboxError::NotFound);
    }
    Ok(canonical)
}

/// Resolve a browser-supplied relative path inside `root`.
pub fn resolve(root: &Path, relative: &str) -> Result<PathBuf, SandboxError> {
    if relative.contains('\0') {
        return Err(SandboxError::Denied);
    }
    // Only relative paths are meaningful to the client, and accepting an
    // absolute one would make `starts_with` the only remaining check.
    let candidate = Path::new(relative);
    if candidate.is_absolute() {
        return Err(SandboxError::Denied);
    }
    for component in candidate.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SandboxError::Denied);
            }
        }
    }
    let joined = root.join(candidate);
    // Canonicalising both sides is what stops a symlink from widening the
    // sandbox after it was configured.
    let resolved = fs::canonicalize(&joined)?;
    if !resolved.starts_with(root) {
        return Err(SandboxError::Denied);
    }
    Ok(resolved)
}

/// Path of `target` relative to `root`, with `/` separators.
pub fn relative_path(root: &Path, target: &Path) -> String {
    target
        .strip_prefix(root)
        .unwrap_or(target)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn kind_of(path: &Path) -> Kind {
    if path.is_dir() {
        return Kind::Directory;
    }
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => Kind::Image("image/png"),
        "jpg" | "jpeg" => Kind::Image("image/jpeg"),
        "gif" => Kind::Image("image/gif"),
        "webp" => Kind::Image("image/webp"),
        "bmp" => Kind::Image("image/bmp"),
        "svg" => Kind::Image("image/svg+xml"),
        "ico" => Kind::Image("image/x-icon"),
        "avif" => Kind::Image("image/avif"),
        "zip" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "tar" | "pdf" | "exe"
        | "dll" | "so" | "dylib" | "o" | "a" | "lib" | "class" | "jar" | "wasm" | "bin"
        | "woff" | "woff2" | "ttf" | "otf" | "mp3" | "wav" | "flac" | "ogg" | "mp4"
        | "mov" | "mkv" | "webm" | "heic" | "db" | "sqlite" => Kind::Binary,
        // Extensionless project files are overwhelmingly text.
        _ => Kind::Text,
    }
}

pub fn list(root: &Path, relative: &str) -> Result<Vec<Entry>, SandboxError> {
    let directory = resolve(root, relative)?;
    if !directory.is_dir() {
        return Err(SandboxError::NotFound);
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        // `.git` is huge, never useful in a file browser, and slows a phone
        // list to a crawl.
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let kind = kind_of(&path);
        entries.push(Entry {
            name,
            path: relative_path(root, &path),
            dir: kind == Kind::Directory,
            size: metadata.len(),
            kind: kind.label(),
        });
        if entries.len() >= MAX_LIST_ENTRIES {
            break;
        }
    }
    entries.sort_by(|left, right| {
        right
            .dir
            .cmp(&left.dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(entries)
}

/// Read a UTF-8 preview, truncating at `max` bytes on a character boundary.
pub fn read_text(
    root: &Path,
    relative: &str,
    max: usize,
) -> Result<(String, bool), SandboxError> {
    let path = resolve(root, relative)?;
    let metadata = fs::metadata(&path)?;
    if !metadata.is_file() {
        return Err(SandboxError::NotFound);
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .map_err(SandboxError::from)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(SandboxError::from)?;
    let read_more = bytes.len() > max;
    if read_more {
        bytes.truncate(max);
    }
    let truncated = read_more || metadata.len() > max as u64;
    match std::str::from_utf8(&bytes) {
        Ok(text) => {
            if text.contains('\0') {
                return Err(SandboxError::NotText);
            }
            Ok((text.to_string(), truncated))
        }
        Err(error) if truncated => {
            let valid = error.valid_up_to();
            Ok((String::from_utf8_lossy(&bytes[..valid]).into_owned(), true))
        }
        Err(_) => Err(SandboxError::NotText),
    }
}

/// Read image bytes for an extension the phone can display.
pub fn read_image(
    root: &Path,
    relative: &str,
) -> Result<(Vec<u8>, &'static str), SandboxError> {
    let path = resolve(root, relative)?;
    let Kind::Image(mime) = kind_of(&path) else {
        return Err(SandboxError::NotText);
    };
    let metadata = fs::metadata(&path)?;
    if !metadata.is_file() {
        return Err(SandboxError::NotFound);
    }
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(SandboxError::TooLarge);
    }
    let bytes = fs::read(&path).map_err(SandboxError::from)?;
    Ok((bytes, mime))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory.path().join("src")).unwrap();
        fs::write(directory.path().join("README.md"), "# hello\n").unwrap();
        fs::write(directory.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(directory.path().join("pixel.png"), [0x89, b'P', b'N', b'G']).unwrap();
        fs::write(directory.path().join("blob.bin"), [0u8, 1, 2]).unwrap();
        fs::create_dir_all(directory.path().join(".git/objects")).unwrap();
        fs::write(directory.path().join(".git/objects/x"), "x").unwrap();
        directory
    }

    #[test]
    fn listing_is_rooted_and_hides_git() {
        let directory = workspace();
        let root = canonical_root(directory.path().to_str().unwrap()).unwrap();
        let entries = list(&root, "").unwrap();
        assert!(entries.iter().any(|entry| entry.name == "src" && entry.dir));
        assert!(entries.iter().any(|entry| entry.name == "pixel.png" && entry.kind == "image"));
        assert!(!entries.iter().any(|entry| entry.name == ".git"));
        let nested = list(&root, "src").unwrap();
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].path, "src/main.rs");
    }

    #[test]
    fn parent_traversal_and_absolute_paths_are_denied() {
        let directory = workspace();
        let root = canonical_root(directory.path().to_str().unwrap()).unwrap();
        for path in ["..", "../etc/passwd", "/etc/passwd", "src/../../outside"] {
            assert_eq!(resolve(&root, path).unwrap_err(), SandboxError::Denied, "{path}");
        }
        assert_eq!(resolve(&root, "missing.txt").unwrap_err(), SandboxError::NotFound);
    }

    #[test]
    fn a_symlink_cannot_leave_the_session_folder() {
        let directory = workspace();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "private").unwrap();
        let link = directory.path().join("escape");
        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(outside.path(), &link).is_ok();
        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_dir(outside.path(), &link).is_ok();
        if !created {
            return; // Windows without developer mode cannot create links.
        }
        let root = canonical_root(directory.path().to_str().unwrap()).unwrap();
        assert_eq!(
            resolve(&root, "escape/secret.txt").unwrap_err(),
            SandboxError::Denied
        );
    }

    #[test]
    fn text_previews_truncate_on_a_character_boundary() {
        let directory = workspace();
        let root = canonical_root(directory.path().to_str().unwrap()).unwrap();
        let (text, truncated) = read_text(&root, "README.md", 1024).unwrap();
        assert_eq!(text, "# hello\n");
        assert!(!truncated);

        let unicode = directory.path().join("unicode.txt");
        fs::write(&unicode, "中文字符").unwrap();
        let (text, truncated) = read_text(&root, "unicode.txt", 4).unwrap();
        assert_eq!(text, "中");
        assert!(truncated);
    }

    #[test]
    fn binary_files_are_refused_as_text_and_as_images() {
        let directory = workspace();
        let root = canonical_root(directory.path().to_str().unwrap()).unwrap();
        assert_eq!(read_text(&root, "blob.bin", 1024).unwrap_err(), SandboxError::NotText);
        assert_eq!(read_image(&root, "blob.bin").unwrap_err(), SandboxError::NotText);
        assert_eq!(read_image(&root, "README.md").unwrap_err(), SandboxError::NotText);
    }

    #[test]
    fn images_come_back_with_their_media_type() {
        let directory = workspace();
        let root = canonical_root(directory.path().to_str().unwrap()).unwrap();
        let (bytes, mime) = read_image(&root, "pixel.png").unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(bytes.len(), 4);
    }

    #[test]
    fn an_empty_or_missing_root_is_not_a_sandbox() {
        assert_eq!(canonical_root("  ").unwrap_err(), SandboxError::NotFound);
        assert_eq!(
            canonical_root("/definitely/not/here").unwrap_err(),
            SandboxError::NotFound
        );
    }
}
