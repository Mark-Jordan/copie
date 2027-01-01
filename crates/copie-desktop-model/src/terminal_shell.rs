//! Which shell the embedded terminal starts.
//!
//! The setting is `[terminal] shell` in `config.toml`: one of `auto`,
//! `powershell`, `git_bash`, `cmd`, or an absolute path. `auto` prefers Git
//! Bash when it is installed, because its POSIX tools are what most agent
//! projects assume, and falls back to PowerShell on Windows.

use std::path::{Path, PathBuf};

pub const AUTO: &str = "auto";
pub const POWERSHELL: &str = "powershell";
pub const GIT_BASH: &str = "git_bash";
pub const CMD: &str = "cmd";

/// Every selectable value, in settings order. A value outside this list is a
/// custom executable path.
pub const CHOICES: [&str; 4] = [AUTO, POWERSHELL, GIT_BASH, CMD];

/// Shell choices for agent commands. pi only runs POSIX shells and
/// PowerShell, so Command Prompt is intentionally not offered here.
pub const AGENT_CHOICES: [&str; 3] = [AUTO, GIT_BASH, POWERSHELL];

/// How a resolved shell is started: which arguments it needs and how the rest
/// of the app should describe it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    PowerShell,
    GitBash,
    Cmd,
    /// A POSIX shell (fish, bash, sh) on a Unix host.
    Unix,
    /// A user-supplied executable that is none of the known shells.
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedShell {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub kind: ShellKind,
}

impl ResolvedShell {
    /// Display name for the settings row and the terminal status line.
    pub fn label(&self) -> String {
        match self.kind {
            ShellKind::PowerShell if self.is_pwsh() => "PowerShell 7".into(),
            ShellKind::PowerShell => "Windows PowerShell".into(),
            ShellKind::GitBash => "Git Bash".into(),
            ShellKind::Cmd => "Command Prompt".into(),
            ShellKind::Unix => self
                .program
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "sh".into()),
            ShellKind::Custom => self
                .program
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.program.to_string_lossy().into_owned()),
        }
    }

    fn is_pwsh(&self) -> bool {
        self.program
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("pwsh"))
    }

    /// Stable identifier passed to the pi extension in
    /// `COPIE_AGENT_SHELL_KIND`.
    pub fn kind_id(&self) -> &'static str {
        match self.kind {
            ShellKind::PowerShell => "powershell",
            ShellKind::GitBash => "git_bash",
            ShellKind::Cmd => "cmd",
            ShellKind::Unix => "unix",
            ShellKind::Custom => "custom",
        }
    }
}

/// Shells found on this machine. Detection touches the filesystem; resolution
/// below is pure so it can be tested without one.
#[derive(Clone, Debug, Default)]
pub struct Detected {
    pub powershell: Option<PathBuf>,
    pub git_bash: Option<PathBuf>,
    pub cmd: Option<PathBuf>,
    pub unix: Option<PathBuf>,
}

/// The places detection looks, captured once so tests can inject them.
#[derive(Clone, Debug, Default)]
pub struct ShellEnvironment {
    pub path_dirs: Vec<PathBuf>,
    /// Install roots such as `%ProgramFiles%` and `%LOCALAPPDATA%\Programs`.
    pub roots: Vec<PathBuf>,
    pub comspec: Option<PathBuf>,
    pub system_root: Option<PathBuf>,
}

impl ShellEnvironment {
    pub fn current() -> Self {
        let path_dirs = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        let roots = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .chain(std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Programs")))
            .filter(|root| !root.as_os_str().is_empty())
            .collect();
        let comspec = std::env::var_os("COMSPEC")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let system_root = std::env::var_os("SystemRoot")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self {
            path_dirs,
            roots,
            comspec,
            system_root,
        }
    }
}

fn executable(directory: &Path, name: &str) -> Option<PathBuf> {
    let candidate = directory.join(name);
    candidate.is_file().then_some(candidate)
}

fn first_in_path(environment: &ShellEnvironment, names: &[&str]) -> Option<PathBuf> {
    names
        .iter()
        .find_map(|name| environment.path_dirs.iter().find_map(|dir| executable(dir, name)))
}

/// `…\Git\cmd\git.exe`, `…\Git\bin\git.exe` and `…\Git\mingw64\bin\git.exe`
/// all belong to a Git install whose shell is `…\Git\bin\bash.exe`.
fn git_bash_beside(git: &Path) -> Option<PathBuf> {
    git.ancestors().skip(1).take(3).find_map(|root| {
        executable(&root.join("bin"), "bash.exe")
            .or_else(|| executable(&root.join("usr/bin"), "bash.exe"))
    })
}

/// Windows ships `System32\bash.exe` and a WindowsApps `bash.exe` (WSL
/// launchers); only a bash under a Git install is Git Bash.
fn is_git_bash(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("git")
    })
}

pub fn detect(environment: &ShellEnvironment) -> Detected {
    let powershell = first_in_path(environment, &["pwsh.exe", "powershell.exe"]).or_else(|| {
        environment
            .roots
            .iter()
            .find_map(|root| executable(&root.join("PowerShell/7"), "pwsh.exe"))
    });
    let git_bash = first_in_path(environment, &["git.exe"])
        .and_then(|git| git_bash_beside(&git))
        .or_else(|| {
            environment
                .roots
                .iter()
                .find_map(|root| executable(&root.join("Git/bin"), "bash.exe"))
        })
        .or_else(|| {
            environment.path_dirs.iter().find_map(|dir| {
                let candidate = executable(dir, "bash.exe")?;
                is_git_bash(&candidate).then_some(candidate)
            })
        });
    let cmd = environment
        .comspec
        .clone()
        .filter(|path| path.is_file())
        .or_else(|| {
            environment
                .system_root
                .as_ref()
                .and_then(|root| executable(&root.join("System32"), "cmd.exe"))
        });
    let unix = first_in_path(environment, &["fish", "bash", "sh"]);
    Detected {
        powershell,
        git_bash,
        cmd,
        unix,
    }
}

fn git_bash_shell(program: PathBuf) -> ResolvedShell {
    ResolvedShell {
        program,
        // A login shell picks up Git's own PATH so its POSIX tools work.
        args: vec!["--login".into(), "-i".into()],
        kind: ShellKind::GitBash,
    }
}

fn auto_shell(detected: &Detected) -> Option<ResolvedShell> {
    if let Some(program) = detected.git_bash.clone() {
        return Some(git_bash_shell(program));
    }
    if let Some(program) = detected.powershell.clone() {
        return Some(powershell_shell(program));
    }
    if let Some(program) = detected.cmd.clone() {
        return Some(ResolvedShell {
            program,
            args: Vec::new(),
            kind: ShellKind::Cmd,
        });
    }
    detected.unix.clone().map(unix_shell)
}

fn powershell_shell(program: PathBuf) -> ResolvedShell {
    ResolvedShell {
        program,
        args: vec!["-NoLogo".into()],
        kind: ShellKind::PowerShell,
    }
}

fn unix_shell(program: PathBuf) -> ResolvedShell {
    let args = if program
        .file_name()
        .is_some_and(|name| name == "fish")
    {
        vec!["--interactive".into()]
    } else {
        Vec::new()
    };
    ResolvedShell {
        program,
        args,
        kind: ShellKind::Unix,
    }
}

/// Classify an explicit path by its file name, so a custom path still gets the
/// arguments its shell needs.
pub fn resolve_custom(path: &Path) -> Option<ResolvedShell> {
    // CreateProcess hands a forward-slash program path to cmd.exe broken, so
    // normalize the separator a user may have typed in config.toml.
    #[cfg(windows)]
    let path = {
        let normalized = PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        if normalized.is_file() { normalized } else { path.to_path_buf() }
    };
    #[cfg(windows)]
    let path = path.as_path();
    if !path.is_file() {
        return None;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    // Only Windows' bash is Git Bash; a POSIX `bash` is an ordinary shell.
    if cfg!(windows) && name.starts_with("bash") {
        return Some(git_bash_shell(path.to_path_buf()));
    }
    if name.starts_with("pwsh") || name.starts_with("powershell") {
        return Some(powershell_shell(path.to_path_buf()));
    }
    if name == "fish" {
        return Some(unix_shell(path.to_path_buf()));
    }
    Some(ResolvedShell {
        program: path.to_path_buf(),
        args: Vec::new(),
        kind: if name.starts_with("cmd") {
            ShellKind::Cmd
        } else {
            ShellKind::Custom
        },
    })
}

/// Auto for agent commands: pi has a bash tool and a PowerShell tool but no
/// cmd tool, so never select Command Prompt here.
fn auto_agent_shell(detected: &Detected) -> Option<ResolvedShell> {
    if let Some(program) = detected.git_bash.clone() {
        return Some(git_bash_shell(program));
    }
    if let Some(program) = detected.powershell.clone() {
        return Some(powershell_shell(program));
    }
    detected.unix.clone().map(unix_shell)
}

/// Resolve the agent shell setting. `cmd` and other unusable choices fall back
/// to Auto so the agent always gets a tool pi can actually run.
pub fn resolve_agent_spec(spec: &str, detected: &Detected) -> Option<ResolvedShell> {
    let spec = spec.trim();
    if spec.is_empty() || spec.eq_ignore_ascii_case(AUTO) {
        return auto_agent_shell(detected);
    }
    match resolve_spec(spec, detected) {
        Some(shell) if shell.kind == ShellKind::Cmd => auto_agent_shell(detected),
        other => other,
    }
}

/// Resolve a settings value. An unavailable choice falls back to `auto`, so a
/// machine without Git Bash never leaves the terminal unusable.
pub fn resolve_spec(spec: &str, detected: &Detected) -> Option<ResolvedShell> {
    let spec = spec.trim();
    let resolved = if spec.is_empty() || spec.eq_ignore_ascii_case(AUTO) {
        auto_shell(detected)
    } else if spec.eq_ignore_ascii_case(POWERSHELL) {
        detected.powershell.clone().map(powershell_shell)
    } else if spec.eq_ignore_ascii_case(GIT_BASH) {
        detected.git_bash.clone().map(git_bash_shell)
    } else if spec.eq_ignore_ascii_case(CMD) {
        detected.cmd.clone().map(|program| ResolvedShell {
            program,
            args: Vec::new(),
            kind: ShellKind::Cmd,
        })
    } else {
        resolve_custom(Path::new(spec))
    };
    resolved.or_else(|| auto_shell(detected))
}

/// The stable settings identifier for a value: a known choice id, else `custom`.
pub fn spec_id(spec: &str) -> &'static str {
    let spec = spec.trim();
    if spec.is_empty() {
        return AUTO;
    }
    CHOICES
        .into_iter()
        .find(|choice| spec.eq_ignore_ascii_case(choice))
        .unwrap_or("custom")
}

/// `config.toml` location, shared by the UI and the terminal host.
pub fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("COPIE_CONFIG")
        .or_else(|| std::env::var_os("JCODE_DESKTOP_CONFIG"))
    {
        return Some(PathBuf::from(path));
    }
    crate::platform_dirs::state_dir().map(|dir| dir.join("config.toml"))
}

/// Read the `shell` value from the `[agents]` table of a config file.
pub fn agent_shell_spec_from_toml(text: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Partial {
        agents: Option<Agents>,
        desktop: Option<Desktop>,
    }
    #[derive(serde::Deserialize)]
    struct Desktop {
        agents: Option<Agents>,
    }
    #[derive(serde::Deserialize)]
    struct Agents {
        shell: Option<String>,
    }
    let config: Partial = toml::from_str(text).ok()?;
    config
        .agents
        .and_then(|agents| agents.shell)
        .or_else(|| {
            config
                .desktop
                .and_then(|desktop| desktop.agents)
                .and_then(|agents| agents.shell)
        })
        .filter(|shell| !shell.trim().is_empty())
}

/// Read the `shell` value from the terminal table of a config file.
pub fn shell_spec_from_toml(text: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Partial {
        terminal: Option<Terminal>,
    }
    #[derive(serde::Deserialize)]
    struct Terminal {
        shell: Option<String>,
    }
    let config: Partial = toml::from_str(text).ok()?;
    config
        .terminal
        .and_then(|terminal| terminal.shell)
        .filter(|shell| !shell.trim().is_empty())
}

/// Environment variables that force a shell ahead of the saved setting.
fn override_path() -> Option<String> {
    std::env::var_os("JCODE_DESKTOP_SHELL")
        .or_else(|| std::env::var_os("COPIE_SHELL"))
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
}

/// The saved `[terminal] shell` value, or `auto`.
pub fn configured_spec() -> String {
    config_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| shell_spec_from_toml(&text))
        .unwrap_or_else(|| AUTO.to_string())
}

/// The saved `[agents] shell` value, or `auto`.
pub fn configured_agent_spec() -> String {
    config_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| agent_shell_spec_from_toml(&text))
        .unwrap_or_else(|| AUTO.to_string())
}

fn fallback_resolved() -> ResolvedShell {
    ResolvedShell {
        program: PathBuf::from(if cfg!(windows) { "cmd.exe" } else { "sh" }),
        args: Vec::new(),
        kind: if cfg!(windows) {
            ShellKind::Cmd
        } else {
            ShellKind::Unix
        },
    }
}

/// The shell a new agent session uses: the saved `[agents] shell`, resolved
/// against this machine's shells. Never fails while a fallback exists.
pub fn resolve_agent_configured() -> ResolvedShell {
    let environment = ShellEnvironment::current();
    let detected = detect(&environment);
    resolve_agent_spec(&configured_agent_spec(), &detected).unwrap_or_else(fallback_resolved)
}

/// Resolve an explicit agent setting for the settings row without reading the
/// config file back, so UI tests and live config state agree.
pub fn resolve_agent(spec: &str) -> ResolvedShell {
    let environment = ShellEnvironment::current();
    let detected = detect(&environment);
    resolve_agent_spec(spec, &detected).unwrap_or_else(fallback_resolved)
}

/// Location of the small state file the pi extension reads to apply agent
/// shell changes to an already-running session before its next turn.
pub fn agent_shell_state_path() -> PathBuf {
    crate::providers::agent_dir().join("agent-shell.json")
}

/// Publish the resolved agent shell for the pi extension.
pub fn write_agent_shell_state(spec: &str, resolved: &ResolvedShell) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = agent_shell_state_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::json!({
        "spec": spec,
        "kind": resolved.kind_id(),
        "program": resolved.program.to_string_lossy(),
    });
    let sequence = SEQ.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_file_name(format!(
        "agent-shell.{}.{}.tmp",
        std::process::id(),
        sequence
    ));
    std::fs::write(&temporary, json.to_string())?;
    match std::fs::rename(&temporary, &path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// Resolve the saved `[agents] shell` and publish it for running sessions.
pub fn write_agent_shell_state_for_spec(spec: &str) -> std::io::Result<()> {
    let environment = ShellEnvironment::current();
    let detected = detect(&environment);
    let resolved = resolve_agent_spec(spec, &detected).unwrap_or_else(fallback_resolved);
    write_agent_shell_state(spec, &resolved)
}

/// The shell a new terminal panel starts: the environment override, else the
/// saved setting, else the platform default. Never fails while `sh` exists.
pub fn resolve_configured() -> ResolvedShell {
    let environment = ShellEnvironment::current();
    let detected = detect(&environment);
    if let Some(path) = override_path() {
        if let Some(shell) = resolve_custom(Path::new(&path)) {
            return shell;
        }
    }
    resolve_spec(&configured_spec(), &detected).unwrap_or_else(fallback_resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn touch(path: &Path) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
        path.to_path_buf()
    }

    fn roots(temp: &Path) -> ShellEnvironment {
        ShellEnvironment {
            path_dirs: vec![temp.join("path")],
            roots: vec![temp.join("program_files")],
            comspec: None,
            system_root: None,
        }
    }

    #[test]
    fn auto_prefers_git_bash_then_powershell_then_cmd() {
        let detected = Detected {
            powershell: Some(PathBuf::from(r"C:\Windows\powershell.exe")),
            git_bash: Some(PathBuf::from(r"C:\Git\bin\bash.exe")),
            cmd: Some(PathBuf::from(r"C:\Windows\System32\cmd.exe")),
            unix: None,
        };
        let shell = resolve_spec("auto", &detected).unwrap();
        assert_eq!(shell.kind, ShellKind::GitBash);
        assert_eq!(shell.args, vec!["--login".to_string(), "-i".to_string()]);

        let without_bash = Detected {
            git_bash: None,
            ..detected.clone()
        };
        let shell = resolve_spec("", &without_bash).unwrap();
        assert_eq!(shell.kind, ShellKind::PowerShell);
        assert_eq!(shell.args, vec!["-NoLogo".to_string()]);
        assert_eq!(shell.label(), "Windows PowerShell");

        let powershell_7 = Detected {
            powershell: Some(PathBuf::from(r"C:\PowerShell\7\pwsh.exe")),
            ..without_bash
        };
        assert_eq!(resolve_spec("auto", &powershell_7).unwrap().label(), "PowerShell 7");

        let minimal = Detected {
            powershell: None,
            ..powershell_7
        };
        assert_eq!(resolve_spec("auto", &minimal).unwrap().kind, ShellKind::Cmd);
    }

    #[test]
    fn an_unavailable_choice_falls_back_to_auto() {
        let detected = Detected {
            powershell: Some(PathBuf::from(r"C:\pwsh\pwsh.exe")),
            ..Detected::default()
        };
        // Git Bash is requested but absent: the terminal still starts.
        let shell = resolve_spec(GIT_BASH, &detected).unwrap();
        assert_eq!(shell.kind, ShellKind::PowerShell);
        assert_eq!(resolve_spec("Auto", &detected).unwrap().kind, ShellKind::PowerShell);
        assert_eq!(spec_id("  GIT_BASH "), GIT_BASH);
        assert_eq!(spec_id(r"C:\bin\myshell.exe"), "custom");
    }

    #[test]
    fn detection_finds_git_bash_from_the_git_install_root() {
        let temp = tempfile::tempdir().unwrap();
        let environment = roots(temp.path());
        touch(&environment.roots[0].join("Git/bin/bash.exe"));
        touch(&environment.roots[0].join("Git/cmd/git.exe"));
        let detected = detect(&environment);
        assert_eq!(
            detected.git_bash,
            Some(environment.roots[0].join("Git").join("bin/bash.exe"))
        );
        assert_eq!(resolve_spec(AUTO, &detected).unwrap().kind, ShellKind::GitBash);
    }

    #[test]
    fn detection_follows_a_git_on_path_to_its_bash() {
        let temp = tempfile::tempdir().unwrap();
        let environment = roots(temp.path());
        let install = temp.path().join("installed/Git");
        touch(&install.join("bin/bash.exe"));
        touch(&environment.path_dirs[0].join("git.exe"));
        // A `<install>/cmd/git.exe` shim resolves to the same install.
        touch(&install.join("cmd/git.exe"));
        let detected = detect(&ShellEnvironment {
            path_dirs: vec![install.join("cmd")],
            roots: vec![install.clone()],
            comspec: None,
            system_root: None,
        });
        assert_eq!(detected.git_bash, Some(install.join("bin/bash.exe")));
        assert!(resolve_spec(GIT_BASH, &detected).is_some());
        // The mingw64 copy of git.exe resolves to the same install too.
        touch(&install.join("mingw64/bin/git.exe"));
        let detected = detect(&ShellEnvironment {
            path_dirs: vec![install.join("mingw64/bin")],
            roots: Vec::new(),
            comspec: None,
            system_root: None,
        });
        assert_eq!(detected.git_bash, Some(install.join("bin/bash.exe")));
    }

    #[test]
    fn detection_ignores_wsl_bash_stubs_ahead_of_git_bash() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("Windows/System32");
        let apps = temp.path().join("Microsoft/WindowsApps");
        let git = temp.path().join("Git/usr/bin");
        touch(&system.join("bash.exe"));
        touch(&apps.join("bash.exe"));
        touch(&git.join("bash.exe"));
        let detected = detect(&ShellEnvironment {
            path_dirs: vec![system, apps, git.clone()],
            roots: Vec::new(),
            comspec: None,
            system_root: None,
        });
        assert_eq!(detected.git_bash, Some(git.join("bash.exe")));
    }

    #[test]
    fn a_machine_without_any_shell_resolves_to_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let detected = detect(&roots(temp.path()));
        assert_eq!(detected.git_bash, None);
        assert!(resolve_spec(AUTO, &detected).is_none());
        assert!(resolve_spec(GIT_BASH, &detected).is_none());
    }

    #[test]
    fn shell_setting_is_read_from_the_terminal_table_only() {
        let text = r#"
            [appearance]
            theme = "Pure Black"
            shell = "cmd"

            [terminal]
            scrollback_lines = 5000
            shell = "git_bash" # prefer bash

            [display]
            shell = "nope"
        "#;
        assert_eq!(shell_spec_from_toml(text).as_deref(), Some("git_bash"));
        assert_eq!(
            shell_spec_from_toml("[terminal]\nshell = 'C:\\Git\\bin\\bash.exe'\n").as_deref(),
            Some(r"C:\Git\bin\bash.exe")
        );
        assert_eq!(shell_spec_from_toml("[terminal]\nscrollback_lines = 100\n"), None);
        assert_eq!(shell_spec_from_toml("not = [toml"), None);
        assert_eq!(shell_spec_from_toml("[terminal]\nshell = \"\"\n"), None);
    }

    #[test]
    fn a_custom_path_gets_the_arguments_its_shell_needs() {
        let temp = tempfile::tempdir().unwrap();
        let bash = touch(&temp.path().join("bash.exe"));
        let shell = resolve_custom(&bash).unwrap();
        assert_eq!(shell.kind, ShellKind::GitBash);
        assert_eq!(shell.args, vec!["--login".to_string(), "-i".to_string()]);

        let other = touch(&temp.path().join("nu.exe"));
        let shell = resolve_custom(&other).unwrap();
        assert_eq!(shell.kind, ShellKind::Custom);
        assert!(shell.args.is_empty());
        assert!(resolve_custom(&temp.path().join("missing.exe")).is_none());
    }

    #[test]
    fn agent_shell_setting_is_read_from_the_agents_table() {
        let text = r#"
            [terminal]
            shell = "cmd"

            [agents]
            shell = "git_bash" # prefer bash for agent commands

            [desktop.agents]
            shell = "powershell"
        "#;
        assert_eq!(agent_shell_spec_from_toml(text).as_deref(), Some("git_bash"));
        assert_eq!(
            agent_shell_spec_from_toml("[desktop.agents]\nshell = 'powershell'\n").as_deref(),
            Some("powershell")
        );
        assert_eq!(
            agent_shell_spec_from_toml("[terminal]\nshell = 'cmd'\n"),
            None
        );
        assert_eq!(agent_shell_spec_from_toml("[agents]\nshell = \"\"\n"), None);
    }

    #[test]
    fn agent_resolution_prefers_git_bash_and_never_selects_cmd() {
        let detected = Detected {
            powershell: Some(PathBuf::from(r"C:\Windows\powershell.exe")),
            git_bash: Some(PathBuf::from(r"C:\Git\bin\bash.exe")),
            cmd: Some(PathBuf::from(r"C:\Windows\System32\cmd.exe")),
            unix: None,
        };
        let shell = resolve_agent_spec(AUTO, &detected).unwrap();
        assert_eq!(shell.kind, ShellKind::GitBash);
        assert_eq!(shell.kind_id(), "git_bash");

        let without_bash = Detected {
            git_bash: None,
            ..detected.clone()
        };
        let shell = resolve_agent_spec(AUTO, &without_bash).unwrap();
        assert_eq!(shell.kind, ShellKind::PowerShell);
        assert_eq!(shell.kind_id(), "powershell");

        // Explicit cmd is not a pi agent tool; fall back to Auto.
        let shell = resolve_agent_spec(CMD, &detected).unwrap();
        assert_eq!(shell.kind, ShellKind::GitBash);

        let only_cmd = Detected {
            powershell: None,
            git_bash: None,
            cmd: detected.cmd.clone(),
            unix: None,
        };
        assert!(resolve_agent_spec(AUTO, &only_cmd).is_none());
    }

    #[test]
    fn detection_only_reports_shells_that_exist() {
        let temp = tempfile::tempdir().unwrap();
        let environment = roots(temp.path());
        touch(&environment.roots[0].join("Git/bin/bash.exe"));
        let detected = detect(&environment);
        assert!(detected.git_bash.is_some());
        assert!(resolve_spec(GIT_BASH, &detected).is_some());
        // PowerShell is not installed here, so asking for it falls back to auto.
        assert_eq!(resolve_spec(POWERSHELL, &detected).unwrap().kind, ShellKind::GitBash);
    }
}
