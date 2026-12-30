//! Discovery and management of the skills Pi loads on disk.
//!
//! Discovery mirrors Pi's own rules for pi-gui's agent directory:
//! `<agent-dir>/skills`, `~/.agents/skills`, explicit local skill paths in
//! user settings, the current project's `.pi/skills`, ancestor
//! `.agents/skills` folders up to the repository root (when the project is
//! trusted, which the desktop cannot know here, so they are always listed),
//! and explicit paths in project settings.
//!
//! Enabling and disabling never touches a skill on disk: it writes Pi's exact
//! `+path` / `-path` override entries into the matching `settings.json`.
//! Deleting is a separate, guarded removal of the skill's directory or file.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use jcode_desktop_i18n::{tr, tr_fmt};
use serde_json::{Map, Value};

const SKILL_FILE: &str = "SKILL.md";
const MAX_SCAN_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillScope {
    Global,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillSource {
    AgentSkills,
    UserAgentsSkills,
    UserSettings,
    ProjectPiSkills,
    ProjectAgentsSkills,
    ProjectSettings,
}

impl SkillSource {
    /// Short label for the row so a reader knows where the skill came from.
    pub fn label(self) -> &'static str {
        match self {
            Self::AgentSkills => "Agent skills folder",
            Self::UserAgentsSkills => "User agents folder",
            Self::UserSettings => "User settings",
            Self::ProjectPiSkills => "Project skills folder",
            Self::ProjectAgentsSkills => "Project agents folder",
            Self::ProjectSettings => "Project settings",
        }
    }

    fn explicit(self) -> bool {
        matches!(self, Self::UserSettings | Self::ProjectSettings)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The `SKILL.md` for a folder skill, or the standalone `.md` file.
    pub file_path: PathBuf,
    /// What deleting removes: the skill folder, or the standalone file.
    pub target: PathBuf,
    pub scope: SkillScope,
    pub source: SkillSource,
    /// The discovered skill root that contains `target`; deletion never leaves it.
    pub root: PathBuf,
    /// Base directory Pi resolves this source's relative override patterns from.
    pub base_dir: PathBuf,
    pub enabled: bool,
}

impl Skill {
    pub fn key(&self) -> &Path {
        &self.file_path
    }

    pub fn is_folder_skill(&self) -> bool {
        self.file_path
            .file_name()
            .and_then(|name| name.to_str())
            == Some(SKILL_FILE)
    }
}

/// Locations discovery reads. Kept explicit so tests never touch the real home.
#[derive(Clone, Debug, Default)]
pub struct SkillRoots {
    pub agent_dir: PathBuf,
    pub home_dir: Option<PathBuf>,
    pub working_dir: Option<PathBuf>,
}

impl SkillRoots {
    pub fn current(working_dir: Option<PathBuf>) -> Self {
        Self {
            agent_dir: crate::providers::agent_dir(),
            home_dir: crate::platform_dirs::home_dir(),
            working_dir,
        }
    }

    pub fn user_settings_path(&self) -> PathBuf {
        self.agent_dir.join("settings.json")
    }

    pub fn project_settings_path(&self) -> Option<PathBuf> {
        self.working_dir
            .as_ref()
            .map(|dir| dir.join(".pi").join("settings.json"))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SkillCatalog {
    pub skills: Vec<Skill>,
    pub warnings: Vec<String>,
}

pub fn discover(roots: &SkillRoots) -> SkillCatalog {
    let mut warnings = Vec::new();
    let user_settings = read_settings_skills(&roots.user_settings_path(), &mut warnings);
    let project_settings = roots
        .working_dir
        .as_deref()
        .map(|dir| read_settings_skills(&dir.join(".pi").join("settings.json"), &mut warnings))
        .unwrap_or_default();
    let home = roots.home_dir.as_deref();
    let mut seen = HashSet::new();
    let mut skills = Vec::new();

    if let Some(cwd) = roots.working_dir.as_deref() {
        let project_base = cwd.join(".pi");
        collect_explicit(
            &project_settings,
            SkillSource::ProjectSettings,
            SkillScope::Project,
            &project_base,
            &project_settings,
            home,
            &mut seen,
            &mut skills,
        );
        collect_tree(
            &project_base.join("skills"),
            SkillSource::ProjectPiSkills,
            SkillScope::Project,
            &project_base,
            &project_settings,
            home,
            &mut seen,
            &mut skills,
        );
        let home_agents = roots
            .home_dir
            .as_ref()
            .map(|home| home.join(".agents").join("skills"));
        for agents in ancestor_agents_skill_dirs(cwd) {
            if home_agents
                .as_ref()
                .is_some_and(|home_dir| lexical_eq(home_dir, &agents))
            {
                continue;
            }
            let Some(base) = agents.parent() else {
                continue;
            };
            collect_tree(
                &agents,
                SkillSource::ProjectAgentsSkills,
                SkillScope::Project,
                base,
                &project_settings,
                home,
                &mut seen,
                &mut skills,
            );
        }
    }

    collect_explicit(
        &user_settings,
        SkillSource::UserSettings,
        SkillScope::Global,
        &roots.agent_dir,
        &user_settings,
        home,
        &mut seen,
        &mut skills,
    );
    collect_tree(
        &roots.agent_dir.join("skills"),
        SkillSource::AgentSkills,
        SkillScope::Global,
        &roots.agent_dir,
        &user_settings,
        home,
        &mut seen,
        &mut skills,
    );
    if let Some(home_dir) = roots.home_dir.as_ref() {
        let agents = home_dir.join(".agents").join("skills");
        let base = home_dir.join(".agents");
        collect_tree(
            &agents,
            SkillSource::UserAgentsSkills,
            SkillScope::Global,
            &base,
            &user_settings,
            home,
            &mut seen,
            &mut skills,
        );
    }

    SkillCatalog { skills, warnings }
}

/// Check whether the skill would be loaded with the current settings.
pub fn is_enabled(roots: &SkillRoots, skill: &Skill) -> bool {
    let settings = match skill.scope {
        SkillScope::Global => roots.user_settings_path(),
        SkillScope::Project => match roots.project_settings_path() {
            Some(path) => path,
            None => return skill.enabled,
        },
    };
    let patterns = read_settings_skills(&settings, &mut Vec::new());
    is_enabled_by_overrides(
        &skill.file_path,
        &patterns,
        &skill.base_dir,
        roots.home_dir.as_deref(),
    )
}

/// Enable or disable a skill for this desktop agent without touching its files.
///
/// Global skills write to `<agent-dir>/settings.json`; project skills write to
/// `<project>/.pi/settings.json`, which is where Pi reads project overrides.
pub fn set_enabled(roots: &SkillRoots, skill: &Skill, enabled: bool) -> Result<(), String> {
    let settings_path = match skill.scope {
        SkillScope::Global => roots.user_settings_path(),
        SkillScope::Project => roots.project_settings_path().ok_or_else(|| {
            tr("No project folder is open, so project skills cannot be changed.").to_owned()
        })?,
    };
    let home = roots.home_dir.as_deref();
    let mut object = read_settings_object(&settings_path)?;
    if matches!(object.get("skills"), None | Some(Value::Null)) {
        object.insert("skills".into(), Value::Array(Vec::new()));
    }
    if !matches!(object.get("skills"), Some(Value::Array(_))) {
        return Err(tr_fmt(
            "{} has a `skills` value that is not a list.",
            &[&settings_path.display().to_string()],
        ));
    }
    let mut changed = false;
    let mut patterns = Vec::new();
    let array = object
        .get_mut("skills")
        .and_then(Value::as_array_mut)
        .ok_or("could not create the skills list")?;
    if enabled {
        let before = array.len();
        array.retain(|value| {
            !value.as_str().is_some_and(|entry| {
                entry.starts_with('-') && exact_entry_matches(&entry[1..], skill, home)
            })
        });
        changed |= array.len() != before;
        patterns.clear();
        patterns.extend(
            array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned)),
        );
        if !is_enabled_by_overrides(&skill.file_path, &patterns, &skill.base_dir, home) {
            let already = array.iter().any(|value| {
                value.as_str().is_some_and(|entry| {
                    entry.starts_with('+') && exact_entry_matches(&entry[1..], skill, home)
                })
            });
            if !already {
                array.push(Value::String(format!("+{}", posix_path(&skill.target))));
                changed = true;
            }
        }
    } else {
        let before = array.len();
        array.retain(|value| {
            !value.as_str().is_some_and(|entry| {
                entry.starts_with('+') && exact_entry_matches(&entry[1..], skill, home)
            })
        });
        changed |= array.len() != before;
        patterns.clear();
        patterns.extend(
            array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned)),
        );
        if is_enabled_by_overrides(&skill.file_path, &patterns, &skill.base_dir, home) {
            array.push(Value::String(format!("-{}", posix_path(&skill.target))));
            changed = true;
        }
    }
    if changed {
        write_settings_object(&settings_path, &object)?;
    }
    Ok(())
}

/// Delete the skill from disk, then drop the settings entries that pointed at it.
///
/// Only paths inside the skill's discovered root can be removed, and the root
/// itself is protected unless it was an explicit settings entry that names the
/// skill directly.
pub fn delete_skill(roots: &SkillRoots, skill: &Skill) -> Result<(), String> {
    let metadata = fs::symlink_metadata(&skill.target).map_err(|error| {
        tr_fmt(
            "{} could not be read: {}",
            &[&skill.target.display().to_string(), &error.to_string()],
        )
    })?;
    // A skill folder that is itself a symlink is removed as a link, so its
    // lexical place inside the skill root is what matters. Everything else is
    // compared after canonicalization so a parent symlink can never lead a
    // delete outside the discovered root.
    let is_symlink = metadata.file_type().is_symlink();
    let lexical_target = clean_path(&skill.target);
    let lexical_root = clean_path(&skill.root);
    let lexical_within = relative_posix(&lexical_target, &lexical_root).is_some();
    let lexical_equal = paths_same(&lexical_target, &lexical_root);
    let root = fs::canonicalize(&skill.root).unwrap_or_else(|_| lexical_root.clone());
    let target = if is_symlink {
        lexical_target.clone()
    } else {
        fs::canonicalize(&skill.target).unwrap_or_else(|_| lexical_target.clone())
    };
    let within = if is_symlink {
        lexical_within
    } else {
        target.starts_with(&root)
    };
    let equal = if is_symlink {
        lexical_equal
    } else {
        target == root
    };
    if !within || (equal && !skill.source.explicit()) {
        return Err(tr_fmt(
            "Refusing to delete {}: it is outside {}.",
            &[
                &skill.target.display().to_string(),
                &skill.root.display().to_string(),
            ],
        ));
    }
    if target.parent().is_none() {
        return Err(tr_fmt(
            "Refusing to delete {}: it is a filesystem root.",
            &[&skill.target.display().to_string()],
        ));
    }
    let protected_target = fs::canonicalize(&skill.target)
        .unwrap_or_else(|_| lexical_target.clone());
    for protected in [
        Some(&roots.agent_dir),
        roots.home_dir.as_ref(),
        roots.working_dir.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let protected = fs::canonicalize(protected).unwrap_or_else(|_| clean_path(protected));
        if protected_target == protected || lexical_target == clean_path(&protected) {
            return Err(tr_fmt(
                "Refusing to delete {}: it is an application or home directory.",
                &[&skill.target.display().to_string()],
            ));
        }
    }

    remove_target(&skill.target, &metadata)?;
    let home = roots.home_dir.as_deref();
    cleanup_settings_references(
        &roots.user_settings_path(),
        &roots.agent_dir,
        skill,
        home,
    );
    if let Some(cwd) = roots.working_dir.as_deref() {
        let base = cwd.join(".pi");
        cleanup_settings_references(&base.join("settings.json"), &base, skill, home);
    }
    Ok(())
}

fn remove_target(target: &Path, metadata: &fs::Metadata) -> Result<(), String> {
    let result = if metadata.file_type().is_symlink() {
        if target.is_dir() {
            #[cfg(windows)]
            {
                fs::remove_dir(target)
            }
            #[cfg(not(windows))]
            {
                fs::remove_file(target)
            }
        } else {
            fs::remove_file(target)
        }
    } else if metadata.is_dir() {
        fs::remove_dir_all(target)
    } else {
        fs::remove_file(target)
    };
    result.map_err(|error| {
        tr_fmt(
            "Could not delete {}: {}",
            &[&target.display().to_string(), &error.to_string()],
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn collect_explicit(
    settings: &[String],
    source: SkillSource,
    scope: SkillScope,
    settings_base: &Path,
    overrides: &[String],
    home: Option<&Path>,
    seen: &mut HashSet<String>,
    out: &mut Vec<Skill>,
) {
    for entry in settings {
        if entry.is_empty() || entry.starts_with(['!', '+', '-']) {
            continue;
        }
        let resolved = resolve_setting_path(entry, settings_base, home);
        let Ok(metadata) = fs::metadata(&resolved) else {
            continue;
        };
        if metadata.is_dir() {
            collect_tree(
                &resolved,
                source,
                scope,
                settings_base,
                overrides,
                home,
                seen,
                out,
            );
        } else if metadata.is_file()
            && resolved
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            add_skill_file(
                &resolved,
                resolved.clone(),
                &resolved,
                source,
                scope,
                settings_base,
                overrides,
                home,
                seen,
                out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_tree(
    root: &Path,
    source: SkillSource,
    scope: SkillScope,
    base_dir: &Path,
    overrides: &[String],
    home: Option<&Path>,
    seen: &mut HashSet<String>,
    out: &mut Vec<Skill>,
) {
    if !root.is_dir() {
        return;
    }
    for file in scan_skill_root(root) {
        let target = if file.file_name().and_then(|name| name.to_str()) == Some(SKILL_FILE) {
            file.parent().map(Path::to_path_buf).unwrap_or_else(|| file.clone())
        } else {
            file.clone()
        };
        add_skill_file(
            &file,
            target,
            root,
            source,
            scope,
            base_dir,
            overrides,
            home,
            seen,
            out,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn add_skill_file(
    file: &Path,
    target: PathBuf,
    root: &Path,
    source: SkillSource,
    scope: SkillScope,
    base_dir: &Path,
    overrides: &[String],
    home: Option<&Path>,
    seen: &mut HashSet<String>,
    out: &mut Vec<Skill>,
) {
    let key = path_key(file);
    if !seen.insert(key) {
        return;
    }
    let Some(parsed) = parse_skill_file(file) else {
        return;
    };
    out.push(Skill {
        name: parsed.name,
        description: parsed.description,
        file_path: file.to_path_buf(),
        target,
        scope,
        source,
        root: root.to_path_buf(),
        base_dir: base_dir.to_path_buf(),
        enabled: is_enabled_by_overrides(file, overrides, base_dir, home),
    });
}

struct ParsedSkill {
    name: String,
    description: String,
}

fn parse_skill_file(path: &Path) -> Option<ParsedSkill> {
    let raw = fs::read_to_string(path).ok()?;
    let fields = parse_frontmatter(&raw);
    let description = fields
        .description
        .unwrap_or_default()
        .trim()
        .to_owned();
    if description.is_empty() {
        return None;
    }
    let fallback = path
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = fields
        .name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback);
    Some(ParsedSkill { name, description })
}

#[derive(Default)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
}

/// Extract `name` and `description` from a skill's YAML frontmatter.
///
/// Returns `None` when a declared `SKILL.md` has a frontmatter block that is
/// clearly malformed, so a broken file is skipped like Pi does. Handles quoted
/// scalars and `>` / `|` block scalars, which real skills use for long
/// descriptions.
fn parse_frontmatter(content: &str) -> Frontmatter {
    let normalized = content
        .strip_prefix('\u{feff}')
        .unwrap_or(content)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if !normalized.starts_with("---") || !normalized[3..].starts_with('\n') {
        return Frontmatter::default();
    }
    let Some(end) = normalized[3..].find("\n---").map(|index| index + 3) else {
        return Frontmatter::default();
    };
    let yaml = normalized.get(4..end).unwrap_or("");
    let lines: Vec<&str> = yaml.lines().collect();
    let mut fields = Frontmatter::default();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line.trim().is_empty() || line.starts_with(' ') || line.starts_with('\t') {
            index += 1;
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            index += 1;
            continue;
        };
        let key = key.trim();
        if key == "name" || key == "description" {
            let rest = rest.trim_start();
            let value = if rest.starts_with('>') || rest.starts_with('|') {
                let folded = rest.starts_with('>');
                index += 1;
                let mut block_lines = Vec::new();
                while index < lines.len() {
                    let next = lines[index];
                    if !next.trim().is_empty()
                        && !next.starts_with(' ')
                        && !next.starts_with('\t')
                    {
                        break;
                    }
                    block_lines.push(next);
                    index += 1;
                }
                block_scalar(&block_lines, folded)
            } else if let Some(quoted) = rest.strip_prefix('"') {
                let (value, consumed) = double_quoted(quoted, &lines[index + 1..]);
                index += consumed;
                value
            } else if let Some(quoted) = rest.strip_prefix('\'') {
                let (value, consumed) = single_quoted(quoted, &lines[index + 1..]);
                index += consumed;
                value
            } else {
                rest.trim().to_owned()
            };
            if key == "name" {
                fields.name = Some(value);
            } else {
                fields.description = Some(value);
            }
        }
        index += 1;
    }
    fields
}

fn block_scalar(lines: &[&str], folded: bool) -> String {
    let indent = lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .unwrap_or(0);
    let mut stripped: Vec<String> = lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else if line.len() >= indent {
                line[indent..].to_owned()
            } else {
                line.trim_start().to_owned()
            }
        })
        .collect();
    while stripped.last().is_some_and(|line| line.is_empty()) {
        stripped.pop();
    }
    if folded {
        let mut result = String::new();
        for line in stripped {
            if line.is_empty() {
                result.push('\n');
            } else {
                if !result.is_empty() && !result.ends_with('\n') {
                    result.push(' ');
                }
                result.push_str(&line);
            }
        }
        result.trim().to_owned()
    } else {
        stripped.join("\n")
    }
}

fn double_quoted(rest: &str, following: &[&str]) -> (String, usize) {
    let mut text = rest.to_owned();
    let mut consumed = 0;
    while !has_unescaped_quote(&text) {
        let Some(next) = following.get(consumed) else {
            break;
        };
        text.push(' ');
        text.push_str(next.trim());
        consumed += 1;
    }
    let body = match unescaped_quote_index(&text) {
        Some(index) => &text[..index],
        None => text.as_str(),
    };
    let mut value = String::new();
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('r') => value.push('\r'),
                Some(other) => value.push(other),
                None => break,
            }
        } else {
            value.push(ch);
        }
    }
    (value, consumed)
}

fn has_unescaped_quote(text: &str) -> bool {
    unescaped_quote_index(text).is_some()
}

fn unescaped_quote_index(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return Some(index);
        }
    }
    None
}

fn single_quoted(rest: &str, following: &[&str]) -> (String, usize) {
    let mut text = rest.to_owned();
    let mut consumed = 0;
    loop {
        if let Some(value) = parse_single_quoted(&text) {
            return (value, consumed);
        }
        let Some(next) = following.get(consumed) else {
            break;
        };
        text.push('\n');
        text.push_str(next.trim());
        consumed += 1;
    }
    let fallback = text.trim().trim_end_matches('\'').to_owned();
    (fallback, consumed)
}

fn parse_single_quoted(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
            } else {
                return Some(out);
            }
        } else {
            out.push(ch);
        }
    }
    None
}

fn scan_skill_root(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut visited = HashSet::new();
    scan_skill_dir(root, true, 0, &mut visited, &mut files);
    files.sort();
    files
}

fn scan_skill_dir(
    dir: &Path,
    include_root_markdown: bool,
    depth: usize,
    visited: &mut HashSet<String>,
    out: &mut Vec<PathBuf>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !visited.insert(path_key(&canonical)) {
        return;
    }
    let skill_file = dir.join(SKILL_FILE);
    if skill_file.is_file() {
        out.push(skill_file);
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            scan_skill_dir(&path, false, depth + 1, visited, out);
        } else if include_root_markdown
            && path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            out.push(path);
        }
    }
}

fn ancestor_agents_skill_dirs(start: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut current = Some(start);
    while let Some(dir) = current {
        dirs.push(dir.join(".agents").join("skills"));
        if dir.join(".git").exists() {
            break;
        }
        current = dir.parent();
    }
    dirs
}

fn is_enabled_by_overrides(
    file_path: &Path,
    patterns: &[String],
    base_dir: &Path,
    home: Option<&Path>,
) -> bool {
    let excludes: Vec<&str> = patterns
        .iter()
        .filter_map(|pattern| pattern.strip_prefix('!'))
        .collect();
    let force_includes: Vec<&str> = patterns
        .iter()
        .filter_map(|pattern| pattern.strip_prefix('+'))
        .collect();
    let force_excludes: Vec<&str> = patterns
        .iter()
        .filter_map(|pattern| pattern.strip_prefix('-'))
        .collect();
    let mut enabled = true;
    if !excludes.is_empty()
        && excludes
            .iter()
            .any(|pattern| matches_any_pattern(file_path, pattern, base_dir, home))
    {
        enabled = false;
    }
    if !force_includes.is_empty()
        && force_includes
            .iter()
            .any(|pattern| matches_any_exact(file_path, pattern, base_dir, home))
    {
        enabled = true;
    }
    if !force_excludes.is_empty()
        && force_excludes
            .iter()
            .any(|pattern| matches_any_exact(file_path, pattern, base_dir, home))
    {
        enabled = false;
    }
    enabled
}

fn exact_entry_matches(pattern: &str, skill: &Skill, home: Option<&Path>) -> bool {
    matches_any_exact(&skill.file_path, pattern, &skill.base_dir, home)
}

fn matches_any_exact(
    file_path: &Path,
    pattern: &str,
    base_dir: &Path,
    home: Option<&Path>,
) -> bool {
    let pattern = normalize_pattern(pattern, home);
    let file = posix_path(file_path);
    if pattern == file {
        return true;
    }
    if relative_posix(file_path, base_dir).is_some_and(|rel| rel == pattern) {
        return true;
    }
    if file_path.file_name().and_then(|name| name.to_str()) != Some(SKILL_FILE) {
        return false;
    }
    let Some(parent) = file_path.parent() else {
        return false;
    };
    let parent_posix = posix_path(parent);
    pattern == parent_posix
        || relative_posix(parent, base_dir).is_some_and(|rel| rel == pattern)
}

fn matches_any_pattern(
    file_path: &Path,
    pattern: &str,
    base_dir: &Path,
    home: Option<&Path>,
) -> bool {
    let pattern = normalize_pattern(pattern, home);
    let candidates = [
        Some(posix_path(file_path)),
        file_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        relative_posix(file_path, base_dir),
    ];
    if candidates
        .iter()
        .flatten()
        .any(|candidate| glob_match(&pattern, candidate))
    {
        return true;
    }
    if file_path.file_name().and_then(|name| name.to_str()) != Some(SKILL_FILE) {
        return false;
    }
    let Some(parent) = file_path.parent() else {
        return false;
    };
    let parent_candidates = [
        Some(posix_path(parent)),
        parent
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        relative_posix(parent, base_dir),
    ];
    parent_candidates
        .iter()
        .flatten()
        .any(|candidate| glob_match(&pattern, candidate))
}

fn normalize_pattern(pattern: &str, home: Option<&Path>) -> String {
    let mut pattern = pattern.trim().to_owned();
    if let Some(home) = home {
        if pattern == "~" {
            pattern = posix_path(home);
        } else if let Some(rest) = pattern
            .strip_prefix("~/")
            .or_else(|| pattern.strip_prefix("~\\"))
        {
            pattern = format!("{}/{}", posix_path(home).trim_end_matches('/'), rest);
        }
    }
    if let Some(rest) = pattern.strip_prefix("./").or_else(|| pattern.strip_prefix(".\\")) {
        pattern = rest.to_owned();
    }
    pattern.replace('\\', "/")
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern_segments: Vec<&str> = pattern.split('/').collect();
    let text_segments: Vec<&str> = text.split('/').collect();
    match_segments(&pattern_segments, &text_segments)
}

fn match_segments(pattern: &[&str], text: &[&str]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return text.is_empty();
    };
    if *first == "**" {
        if match_segments(rest, text) {
            return true;
        }
        return !text.is_empty() && match_segments(pattern, &text[1..]);
    }
    let Some((head, tail)) = text.split_first() else {
        return false;
    };
    wildcard_match(first, head) && match_segments(rest, tail)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let mut p = 0;
    let mut t = 0;
    let mut star = None;
    let mut star_text = 0;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            star_text = t;
            p += 1;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            star_text += 1;
            t = star_text;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

fn resolve_setting_path(entry: &str, base_dir: &Path, home: Option<&Path>) -> PathBuf {
    let normalized = normalize_pattern(entry, home);
    let path = Path::new(&normalized);
    if path.is_absolute() {
        clean_path(path)
    } else {
        clean_path(&base_dir.join(path))
    }
}

fn read_settings_object(path: &Path) -> Result<Map<String, Value>, String> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            if text.trim().is_empty() {
                return Ok(Map::new());
            }
            match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(map)) => Ok(map),
                Ok(_) => Err(tr_fmt(
                    "{} must contain a JSON object.",
                    &[&path.display().to_string()],
                )),
                Err(error) => Err(tr_fmt(
                    "{} could not be parsed: {}",
                    &[&path.display().to_string(), &error.to_string()],
                )),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(tr_fmt(
            "{} could not be read: {}",
            &[&path.display().to_string(), &error.to_string()],
        )),
    }
}

fn read_settings_skills(path: &Path, warnings: &mut Vec<String>) -> Vec<String> {
    match read_settings_object(path) {
        Ok(object) => object
            .get("skills")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        Err(error) => {
            warnings.push(error);
            Vec::new()
        }
    }
}

fn write_settings_object(path: &Path, object: &Map<String, Value>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            tr_fmt(
                "Could not create directory {}: {}",
                &[&parent.display().to_string(), &error.to_string()],
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(object.clone())).map_err(|error| {
        tr_fmt(
            "Could not encode {}: {}",
            &[&path.display().to_string(), &error.to_string()],
        )
    })?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, &bytes).map_err(|error| {
        tr_fmt(
            "Could not write {}: {}",
            &[&temporary.display().to_string(), &error.to_string()],
        )
    })?;
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        tr_fmt(
            "Could not save {}: {}",
            &[&path.display().to_string(), &error.to_string()],
        )
    })
}

fn cleanup_settings_references(
    settings_path: &Path,
    settings_base: &Path,
    skill: &Skill,
    home: Option<&Path>,
) {
    let Ok(text) = fs::read_to_string(settings_path) else {
        return;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Ok(Value::Object(mut object)) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let mut removed = false;
    if let Some(Value::Array(array)) = object.get_mut("skills") {
        let before = array.len();
        array.retain(|value| {
            let Some(entry) = value.as_str() else {
                return true;
            };
            if entry.starts_with('!') {
                return true;
            }
            if entry.starts_with('+') || entry.starts_with('-') {
                return !exact_entry_matches(&entry[1..], skill, home);
            }
            let resolved = resolve_setting_path(entry, settings_base, home);
            !paths_same(&resolved, &skill.target) && !paths_same(&resolved, &skill.file_path)
        });
        removed = array.len() != before;
    }
    if removed {
        let _ = write_settings_object(settings_path, &object);
    }
}

fn paths_same(left: &Path, right: &Path) -> bool {
    let left = clean_path(left);
    let right = clean_path(right);
    if cfg!(windows) {
        posix_path(&left).eq_ignore_ascii_case(&posix_path(&right))
    } else {
        left == right
    }
}

fn lexical_eq(left: &Path, right: &Path) -> bool {
    paths_same(left, right)
}

fn clean_path(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !result.pop() {
                    result.push(component.as_os_str());
                }
            }
            other => result.push(other.as_os_str()),
        }
    }
    if result.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        result
    }
}

fn posix_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn relative_posix(path: &Path, base: &Path) -> Option<String> {
    let path = clean_path(path);
    let base = clean_path(base);
    let path_components: Vec<_> = path.components().collect();
    let base_components: Vec<_> = base.components().collect();
    if path_components.len() < base_components.len() {
        return None;
    }
    for (left, right) in base_components.iter().zip(path_components.iter()) {
        let left = left.as_os_str().to_string_lossy();
        let right = right.as_os_str().to_string_lossy();
        let equal = if cfg!(windows) {
            left.eq_ignore_ascii_case(&right)
        } else {
            left == right
        };
        if !equal {
            return None;
        }
    }
    let tail = &path_components[base_components.len()..];
    let mut result = PathBuf::new();
    for component in tail {
        result.push(component.as_os_str());
    }
    Some(posix_path(&result))
}

fn path_key(path: &Path) -> String {
    let clean = clean_path(path);
    let text = posix_path(&clean);
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_skill(dir: &Path, folder: &str, body: &str) -> PathBuf {
        let skill_dir = dir.join(folder);
        fs::create_dir_all(&skill_dir).unwrap();
        let file = skill_dir.join(SKILL_FILE);
        fs::write(&file, body).unwrap();
        file
    }

    fn skill_markdown(name: &str, description: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n")
    }

    fn roots(temp: &Path) -> (SkillRoots, PathBuf, PathBuf) {
        let agent = temp.join("agent");
        let home = temp.join("home");
        let work = temp.join("work");
        fs::create_dir_all(agent.join("skills")).unwrap();
        fs::create_dir_all(home.join(".agents").join("skills")).unwrap();
        // A repository root stops the ancestor `.agents/skills` walk before
        // it could reach the real user home above the temp directory.
        fs::create_dir_all(work.join(".git")).unwrap();
        (
            SkillRoots {
                agent_dir: agent,
                home_dir: Some(home.clone()),
                working_dir: Some(work.clone()),
            },
            home,
            work,
        )
    }

    #[test]
    fn discovers_global_and_project_skills_from_each_folder() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, home, work) = roots(temp.path());

        let agent_skill = write_skill(
            &roots.agent_dir.join("skills"),
            "agent-helper",
            &skill_markdown("agent-helper", "Agent helper description"),
        );
        let agents_skill = write_skill(
            &home.join(".agents").join("skills"),
            "user-helper",
            &skill_markdown("user-helper", "User helper description"),
        );
        let nested = work.join("packages").join("app");
        fs::create_dir_all(&nested).unwrap();
        let project_skill = write_skill(
            &nested.join(".pi").join("skills"),
            "project-helper",
            &skill_markdown("project-helper", "Project helper description"),
        );
        // Standalone markdown in the root of the agent skills folder.
        let standalone = roots.agent_dir.join("skills").join("solo.md");
        fs::write(
            &standalone,
            "---\nname: solo\ndescription: Standalone skill\n---\n\nBody.\n",
        )
        .unwrap();
        // Ancestor .agents/skills up to the repository root.
        let ancestor_skill = write_skill(
            &work.join(".agents").join("skills"),
            "repo-helper",
            &skill_markdown("repo-helper", "Repository helper"),
        );
        // A hidden folder and a node_modules folder are ignored.
        fs::create_dir_all(nested.join(".pi").join("skills").join(".hidden")).unwrap();
        fs::create_dir_all(nested.join(".pi").join("skills").join("node_modules")).unwrap();

        let mut test_roots = roots;
        test_roots.working_dir = Some(nested);
        let catalog = discover(&test_roots);
        let names: Vec<&str> = catalog.skills.iter().map(|skill| skill.name.as_str()).collect();
        for expected in [
            "agent-helper",
            "user-helper",
            "project-helper",
            "solo",
            "repo-helper",
        ] {
            assert!(names.contains(&expected), "missing {expected}: {names:?}");
        }
        let agent = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "agent-helper")
            .unwrap();
        assert_eq!(agent.scope, SkillScope::Global);
        assert_eq!(agent.source, SkillSource::AgentSkills);
        assert_eq!(agent.target, agent_skill.parent().unwrap());
        assert!(agent.enabled);
        let users = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "user-helper")
            .unwrap();
        assert_eq!(users.source, SkillSource::UserAgentsSkills);
        assert_eq!(users.target, agents_skill.parent().unwrap());
        let project = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "project-helper")
            .unwrap();
        assert_eq!(project.scope, SkillScope::Project);
        assert_eq!(project.source, SkillSource::ProjectPiSkills);
        assert_eq!(project.target, project_skill.parent().unwrap());
        let repo = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "repo-helper")
            .unwrap();
        assert_eq!(repo.source, SkillSource::ProjectAgentsSkills);
        assert_eq!(repo.target, ancestor_skill.parent().unwrap());
        let solo = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "solo")
            .unwrap();
        assert_eq!(solo.target, standalone);
        assert!(!solo.is_folder_skill());
    }

    #[test]
    fn parses_quoted_folded_and_literal_frontmatter_and_skips_unusable_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("skills");
        write_skill(
            &dir,
            "folded",
            "---\nname: folded\ndescription: >\n  Folded description\n  on two lines.\n---\n",
        );
        write_skill(
            &dir,
            "quoted",
            "---\nname: \"quoted\"\ndescription: 'It''s quoted.'\n---\n",
        );
        write_skill(
            &dir,
            "no-description",
            "---\nname: no-description\n---\n",
        );
        fs::write(dir.join("plain.md"), "No frontmatter here.").unwrap();
        write_skill(
            &dir,
            "fallback-dir",
            "---\ndescription: Name comes from the folder.\n---\n",
        );
        let catalog = discover(&SkillRoots {
            agent_dir: temp.path().to_path_buf(),
            home_dir: None,
            working_dir: None,
        });
        let by_name: std::collections::HashMap<&str, &str> = catalog
            .skills
            .iter()
            .map(|skill| (skill.name.as_str(), skill.description.as_str()))
            .collect();
        assert_eq!(
            by_name.get("folded"),
            Some(&"Folded description on two lines.")
        );
        assert_eq!(by_name.get("quoted"), Some(&"It's quoted."));
        assert_eq!(
            by_name.get("fallback-dir"),
            Some(&"Name comes from the folder.")
        );
        assert!(!by_name.contains_key("no-description"));
        assert!(!by_name.contains_key("plain"));
    }

    #[test]
    fn override_patterns_disable_and_force_include_without_touching_files() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, home, _work) = roots(temp.path());
        let file = write_skill(
            &roots.agent_dir.join("skills"),
            "toggled",
            &skill_markdown("toggled", "Toggled"),
        );
        let target = file.parent().unwrap();

        let catalog = discover(&roots);
        let skill = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "toggled")
            .unwrap()
            .clone();
        assert!(skill.enabled);

        set_enabled(&roots, &skill, false).unwrap();
        assert!(target.exists(), "disabling must keep the files on disk");
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(
            settings["skills"],
            json!([format!("-{}", posix_path(target))])
        );
        assert!(!discover(&roots).skills[0].enabled);

        set_enabled(&roots, &skill, true).unwrap();
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(settings["skills"], json!([]));
        assert!(discover(&roots).skills[0].enabled);

        // A glob exclude is overridden by an exact force-include only.
        let settings = json!({
            "defaultModel": "keep-me",
            "skills": ["!toggled"]
        });
        fs::write(roots.user_settings_path(), settings.to_string()).unwrap();
        let disabled = discover(&roots).skills[0].clone();
        assert!(!disabled.enabled);
        set_enabled(&roots, &disabled, true).unwrap();
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(saved["defaultModel"], json!("keep-me"));
        assert_eq!(saved["skills"], json!(["!toggled", format!("+{}", posix_path(target))]));
        assert!(discover(&roots).skills[0].enabled);
        let _ = home;
    }

    #[test]
    fn explicit_folder_skills_can_be_toggled_without_removing_their_setting() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, _home, _work) = roots(temp.path());
        let external = temp.path().join("external-skills");
        write_skill(
            &external,
            "external-one",
            &skill_markdown("external-one", "External skill"),
        );
        fs::write(
            roots.user_settings_path(),
            json!({"skills": [external.to_string_lossy()]}).to_string(),
        )
        .unwrap();
        let skill = discover(&roots)
            .skills
            .into_iter()
            .find(|skill| skill.name == "external-one")
            .unwrap();
        assert_eq!(skill.source, SkillSource::UserSettings);
        assert!(skill.enabled);
        set_enabled(&roots, &skill, false).unwrap();
        assert!(skill.target.exists(), "disabling keeps explicit skill files");
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(
            saved["skills"],
            json!([
                external.to_string_lossy(),
                format!("-{}", posix_path(&skill.target))
            ])
        );
        assert!(!discover(&roots).skills[0].enabled);
        set_enabled(&roots, &skill, true).unwrap();
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(saved["skills"], json!([external.to_string_lossy()]));
        assert!(discover(&roots).skills[0].enabled);
    }

    #[test]
    fn project_skills_toggle_in_project_settings_only() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, _home, work) = roots(temp.path());
        write_skill(
            &work.join(".pi").join("skills"),
            "project-helper",
            &skill_markdown("project-helper", "Project skill"),
        );
        let catalog = discover(&roots);
        let skill = catalog
            .skills
            .iter()
            .find(|skill| skill.name == "project-helper")
            .unwrap()
            .clone();
        set_enabled(&roots, &skill, false).unwrap();
        let project_settings: Value = serde_json::from_str(
            &fs::read_to_string(work.join(".pi").join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            project_settings["skills"],
            json!([format!("-{}", posix_path(&skill.target))])
        );
        assert!(!roots.user_settings_path().exists());
        assert!(!discover(&roots).skills[0].enabled);
    }

    #[test]
    fn toggling_preserves_unrelated_settings_and_rejects_invalid_json() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, _home, _work) = roots(temp.path());
        write_skill(
            &roots.agent_dir.join("skills"),
            "toggled",
            &skill_markdown("toggled", "Toggled"),
        );
        fs::write(
            roots.user_settings_path(),
            r#"{"defaultModel":"model-x","skills":["!glob-*"]}"#,
        )
        .unwrap();
        let skill = discover(&roots).skills[0].clone();
        set_enabled(&roots, &skill, false).unwrap();
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(saved["defaultModel"], json!("model-x"));
        assert!(saved["skills"].as_array().unwrap().iter().any(|entry| entry == "!glob-*"));

        fs::write(roots.user_settings_path(), "{not json").unwrap();
        let error = set_enabled(&roots, &skill, true).unwrap_err();
        assert!(error.contains("could not be parsed"), "{error}");
        assert_eq!(fs::read_to_string(roots.user_settings_path()).unwrap(), "{not json");
    }

    #[test]
    fn deleting_a_folder_skill_removes_its_directory_and_settings_entries() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, _home, _work) = roots(temp.path());
        let file = write_skill(
            &roots.agent_dir.join("skills"),
            "to-delete",
            &skill_markdown("to-delete", "Delete me"),
        );
        let dir = file.parent().unwrap().to_path_buf();
        fs::write(dir.join("extra.txt"), "supporting file").unwrap();
        let skill = discover(&roots).skills[0].clone();
        set_enabled(&roots, &skill, false).unwrap();

        delete_skill(&roots, &skill).unwrap();
        assert!(!dir.exists());
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(settings["skills"], json!([]));
        assert!(discover(&roots).skills.is_empty());
    }

    #[test]
    fn deleting_a_standalone_skill_removes_only_that_file() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, _home, _work) = roots(temp.path());
        let file = roots.agent_dir.join("skills").join("standalone.md");
        fs::write(
            &file,
            "---\nname: standalone\ndescription: Standalone\n---\n",
        )
        .unwrap();
        let sibling = write_skill(
            &roots.agent_dir.join("skills"),
            "keep",
            &skill_markdown("keep", "Keep"),
        );
        let skill = discover(&roots)
            .skills
            .into_iter()
            .find(|skill| skill.name == "standalone")
            .unwrap();
        delete_skill(&roots, &skill).unwrap();
        assert!(!file.exists());
        assert!(sibling.exists());
    }

    #[test]
    fn deleting_explicit_skill_keeps_folder_entries_and_cleans_direct_skill_entries() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, _home, _work) = roots(temp.path());
        // A configured folder can hold several skills: removing one skill keeps
        // the folder setting itself.
        let external = temp.path().join("external-skills");
        let file = write_skill(
            &external,
            "external-one",
            &skill_markdown("external-one", "External skill"),
        );
        // A setting may also point straight at one skill folder: removing that
        // skill then also drops the stale setting entry.
        let direct = temp.path().join("direct-skill");
        write_skill(
            temp.path(),
            "direct-skill",
            &skill_markdown("direct-skill", "Direct skill"),
        );
        let settings = json!({"skills": [external.to_string_lossy(), direct.to_string_lossy()]});
        fs::write(roots.user_settings_path(), settings.to_string()).unwrap();
        let skills = discover(&roots).skills;
        let container_skill = skills
            .iter()
            .find(|skill| skill.name == "external-one")
            .unwrap()
            .clone();
        assert_eq!(container_skill.source, SkillSource::UserSettings);
        delete_skill(&roots, &container_skill).unwrap();
        assert!(!file.parent().unwrap().exists());
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(
            saved["skills"].as_array().unwrap(),
            &vec![Value::String(external.to_string_lossy().into_owned()), Value::String(direct.to_string_lossy().into_owned())]
        );

        let direct_skill = discover(&roots)
            .skills
            .into_iter()
            .find(|skill| skill.name == "direct-skill")
            .unwrap();
        delete_skill(&roots, &direct_skill).unwrap();
        assert!(!direct.exists());
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(roots.user_settings_path()).unwrap()).unwrap();
        assert_eq!(
            saved["skills"].as_array().unwrap(),
            &vec![Value::String(external.to_string_lossy().into_owned())]
        );
    }

    #[test]
    fn deletion_refuses_paths_outside_the_discovered_root_and_protected_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let (roots, home, work) = roots(temp.path());
        write_skill(
            &roots.agent_dir.join("skills"),
            "real",
            &skill_markdown("real", "Real skill"),
        );
        let mut skill = discover(&roots).skills[0].clone();
        let outside = temp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("SKILL.md");
        fs::write(&outside_file, "x").unwrap();
        let mut escaped = skill.clone();
        escaped.target = outside.clone();
        escaped.file_path = outside_file;
        // Keep the root pointing at the agent skills folder: outside is rejected.
        let error = delete_skill(&roots, &escaped).unwrap_err();
        assert!(error.contains("outside"), "{error}");
        assert!(outside.exists());

        // The auto root itself can never be deleted.
        skill.target = roots.agent_dir.join("skills");
        skill.file_path = skill.target.join(SKILL_FILE);
        let error = delete_skill(&roots, &skill).unwrap_err();
        assert!(error.contains("outside"), "{error}");
        assert!(roots.agent_dir.join("skills").exists());

        // An explicit skill folder that is the home directory is protected.
        let mut home_skill = skill.clone();
        home_skill.source = SkillSource::UserSettings;
        home_skill.root = home.clone();
        home_skill.target = home.clone();
        let error = delete_skill(&roots, &home_skill).unwrap_err();
        assert!(error.contains("application or home directory"), "{error}");
        assert!(home.exists());
        assert!(work.exists());
    }

    #[test]
    fn glob_matcher_handles_segments_and_wildcards() {
        assert!(glob_match("foo", "foo"));
        assert!(glob_match("foo/*", "foo/bar"));
        assert!(!glob_match("foo/*", "foo/bar/baz"));
        assert!(glob_match("foo/**", "foo/bar/baz"));
        assert!(glob_match("**/bar", "foo/bar"));
        assert!(glob_match("**/bar", "bar"));
        assert!(glob_match("sk?ll", "skill"));
        assert!(!glob_match("foo", "bar"));
    }
}
