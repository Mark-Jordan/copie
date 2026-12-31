//! Local command and path completion for the embedded terminal.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Candidate {
    pub(super) label: String,
    pub(super) insert: String,
    pub(super) is_directory: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Suggestions {
    pub(super) prefix: String,
    pub(super) token: String,
    pub(super) candidates: Vec<Candidate>,
}

/// Suggestions for the token at the end of `line`. Returns `None` when the
/// cursor is not inside a completable token.
pub(super) fn suggest(line: &str, cwd: Option<&Path>) -> Option<Suggestions> {
    if line.is_empty() || line.ends_with(char::is_whitespace) {
        return None;
    }
    let token_start = line
        .char_indices()
        .rev()
        .take_while(|(_, ch)| !ch.is_whitespace())
        .last()
        .map(|(index, _)| index)?;
    let prefix = &line[..token_start];
    let raw_token = &line[token_start..];
    if raw_token.starts_with('-') {
        return None;
    }
    let quote = raw_token.chars().next().filter(|ch| matches!(ch, '"' | '\''));
    let mut token = if let Some(quote) = quote {
        &raw_token[quote.len_utf8()..]
    } else {
        raw_token
    };
    if let Some(stripped) = token.strip_suffix(quote.unwrap_or('\0')) {
        token = stripped;
    }
    if token.is_empty() {
        return None;
    }

    let before = prefix.trim_end();
    let command_position = before.is_empty()
        || before.ends_with('|')
        || before.ends_with("&&")
        || before.ends_with("||")
        || before.ends_with(';')
        || before.ends_with('&')
        || before.ends_with('(');
    let candidates = if command_position {
        command_candidates(token)?
    } else {
        let command = before.split_whitespace().last().unwrap_or_default();
        let only_directories = matches!(
            command.to_ascii_lowercase().as_str(),
            "cd" | "pushd" | "chdir" | "set-location" | "sl"
        );
        path_candidates(token, quote, cwd, only_directories)?
    };
    if candidates.is_empty() {
        return None;
    }
    Some(Suggestions {
        prefix: prefix.to_owned(),
        token: raw_token.to_owned(),
        candidates,
    })
}

fn matches_prefix(candidate: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        let mut candidate = candidate.chars();
        prefix.chars().all(|expected| {
            candidate
                .next()
                .is_some_and(|actual| actual.eq_ignore_ascii_case(&expected))
        })
    } else {
        candidate.starts_with(prefix)
    }
}

fn command_candidates(token: &str) -> Option<Vec<Candidate>> {
    let mut matches: Vec<&String> = command_names()
        .iter()
        .filter(|name| matches_prefix(name, token))
        .collect();
    matches.sort_by_key(|name| name.to_lowercase());
    matches.truncate(32);
    let candidates: Vec<Candidate> = matches
        .into_iter()
        .map(|name| Candidate {
            label: name.clone(),
            insert: format!("{name} "),
            is_directory: false,
        })
        .collect();
    (!candidates.is_empty()).then_some(candidates)
}

fn command_names() -> &'static [String] {
    static COMMANDS: OnceLock<Vec<String>> = OnceLock::new();
    COMMANDS.get_or_init(collect_command_names)
}

fn collect_command_names() -> Vec<String> {
    const BUILTINS: &[&str] = &[
        "cd", "chdir", "clear", "cls", "copy", "cp", "curl", "del", "dir", "docker", "dotnet",
        "echo", "env", "export", "find", "git", "go", "grep", "head", "java", "kubectl", "less",
        "ls", "mkdir", "more", "mv", "node", "npm", "npx", "pip", "pnpm", "powershell", "pwsh",
        "python", "python3", "pwd", "rg", "rm", "rmdir", "set", "set-location", "sh", "sl", "ssh",
        "start", "tail", "tar", "taskkill", "tasklist", "touch", "tree", "type", "where", "winget",
        "yarn",
    ];
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for builtin in BUILTINS {
        if seen.insert((*builtin).to_owned()) {
            names.push((*builtin).to_owned());
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = executable_name(&path) else {
                    continue;
                };
                if seen.insert(name.clone()) {
                    names.push(name);
                    if names.len() >= 12_000 {
                        return names;
                    }
                }
            }
        }
    }
    names
}

fn executable_name(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(windows)]
    {
        let extension = path
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())?;
        if !matches!(
            extension.as_str(),
            "exe" | "cmd" | "bat" | "com" | "ps1"
        ) {
            return None;
        }
        return Some(
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())?,
        );
    }
    #[cfg(unix)]
    {
        let file_name = path.file_name()?.to_string_lossy();
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
        Some(file_name.into_owned())
    }
    #[cfg(not(any(windows, unix)))]
    {
        let file_name = path.file_name()?.to_string_lossy();
        Some(file_name.into_owned())
    }
}

fn path_candidates(
    token: &str,
    quote: Option<char>,
    cwd: Option<&Path>,
    only_directories: bool,
) -> Option<Vec<Candidate>> {
    let (dir_display, base, filesystem_dir) = split_token(token, cwd)?;
    let entries = std::fs::read_dir(&filesystem_dir).ok()?;
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !base.starts_with('.') {
            continue;
        }
        let is_directory = if file_type.is_dir() {
            true
        } else {
            std::fs::metadata(entry.path())
                .map(|metadata| metadata.is_dir())
                .unwrap_or(false)
        };
        if only_directories && !is_directory {
            continue;
        }
        if !matches_prefix(&name, &base) {
            continue;
        }
        candidates.push((name, is_directory));
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|(a_name, a_dir), (b_name, b_dir)| {
        b_dir
            .cmp(a_dir)
            .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
    });
    let separator = if dir_display.contains('/') && !dir_display.contains('\\') {
        '/'
    } else {
        std::path::MAIN_SEPARATOR
    };
    let candidates = candidates
        .into_iter()
        .take(32)
        .map(|(name, is_directory)| {
            let mut inner = dir_display.clone();
            inner.push_str(&name);
            if is_directory {
                inner.push(separator);
            }
            let needs_quote =
                quote.is_some() || inner.contains(char::is_whitespace) || inner.contains('(');
            let insert = if needs_quote {
                let quote = quote.unwrap_or('"');
                if is_directory {
                    if quote == '"' {
                        format!("\"{inner}")
                    } else {
                        format!("{quote}{inner}")
                    }
                } else if quote == '"' {
                    format!("\"{inner}\" ")
                } else {
                    format!("{quote}{inner}{quote} ")
                }
            } else if is_directory {
                inner
            } else {
                format!("{inner} ")
            };
            Candidate {
                label: if is_directory {
                    format!("{name}/")
                } else {
                    name
                },
                insert,
                is_directory,
            }
        })
        .collect();
    Some(candidates)
}

fn split_token<'a>(
    token: &'a str,
    cwd: Option<&Path>,
) -> Option<(String, &'a str, PathBuf)> {
    let mut separators = vec!['/'];
    #[cfg(windows)]
    separators.push('\\');
    let last_separator = token.rfind(|ch| separators.contains(&ch));
    let (dir_display, base) = match last_separator {
        Some(index) => (&token[..=index], &token[index + 1..]),
        None => ("", token),
    };
    let filesystem_dir = if dir_display.starts_with('~') {
        let home = crate::platform_dirs::home_dir()?;
        let rest = dir_display
            .trim_start_matches('~')
            .trim_start_matches(separators.as_slice());
        if rest.is_empty() { home } else { home.join(rest) }
    } else if dir_display.is_empty() {
        cwd?.to_path_buf()
    } else if Path::new(dir_display).is_absolute() {
        PathBuf::from(dir_display)
    } else {
        cwd?.join(dir_display)
    };
    Some((dir_display.to_owned(), base, filesystem_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_commands_and_directories_from_cwd() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("crates")).unwrap();
        std::fs::write(temp.path().join("Cargo.toml"), "").unwrap();
        let candidates = suggest("cd cr", Some(temp.path())).unwrap().candidates;
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].label, "crates/");
        assert!(candidates[0].insert.ends_with(std::path::MAIN_SEPARATOR));
        let candidates = suggest("ls Car", Some(temp.path())).unwrap().candidates;
        assert_eq!(candidates[0].label, "Cargo.toml");
        assert!(candidates[0].insert.ends_with(' '));
        // Commands are suggested at the start of a line.
        assert!(suggest("ec", Some(temp.path())).is_some());
        assert!(suggest("cd ", Some(temp.path())).is_none());
    }

    #[test]
    fn quotes_paths_with_spaces_and_tracks_prefix() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("My Folder")).unwrap();
        let suggestions = suggest("cd My", Some(temp.path())).unwrap();
        assert_eq!(suggestions.prefix, "cd ");
        assert_eq!(
            suggestions.candidates[0].insert,
            format!("\"My Folder{}", std::path::MAIN_SEPARATOR)
        );
    }
}
