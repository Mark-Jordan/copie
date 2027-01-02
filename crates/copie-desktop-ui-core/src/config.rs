//! Persisted user configuration for Jcode Desktop.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf, sync::OnceLock, time::Duration};

/// Default transcript body size in logical pixels. The transcript is separate
/// from the workspace UI scale so readers can enlarge chat text independently.
pub const TRANSCRIPT_FONT_SIZE_DEFAULT: f32 = 13.5;
pub const TRANSCRIPT_FONT_SIZE_MIN: f32 = 9.0;
pub const TRANSCRIPT_FONT_SIZE_MAX: f32 = 24.0;
pub const TRANSCRIPT_FONT_SIZE_STEP: f32 = 0.5;

/// Clamp and snap a transcript font size to the supported half-pixel steps.
pub fn normalize_transcript_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return TRANSCRIPT_FONT_SIZE_DEFAULT;
    }
    let clamped = size.clamp(TRANSCRIPT_FONT_SIZE_MIN, TRANSCRIPT_FONT_SIZE_MAX);
    ((clamped * 2.0).round() / 2.0).clamp(TRANSCRIPT_FONT_SIZE_MIN, TRANSCRIPT_FONT_SIZE_MAX)
}

/// Stable display form for the settings row and the Ctrl+wheel notice.
pub fn format_transcript_font_size(size: f32) -> String {
    format!("{:.1}", normalize_transcript_font_size(size))
}

/// Sidebar session name size in logical pixels. Project titles render two
/// points larger so the grouping stays distinct at every size.
pub const SIDEBAR_FONT_SIZE_DEFAULT: f32 = 12.0;
pub const SIDEBAR_FONT_SIZE_MIN: f32 = 8.0;
pub const SIDEBAR_FONT_SIZE_MAX: f32 = 20.0;
pub const SIDEBAR_FONT_SIZE_STEP: f32 = 0.5;

/// Clamp and snap a sidebar font size to the supported half-pixel steps.
pub fn normalize_sidebar_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return SIDEBAR_FONT_SIZE_DEFAULT;
    }
    let clamped = size.clamp(SIDEBAR_FONT_SIZE_MIN, SIDEBAR_FONT_SIZE_MAX);
    ((clamped * 2.0).round() / 2.0).clamp(SIDEBAR_FONT_SIZE_MIN, SIDEBAR_FONT_SIZE_MAX)
}

/// Stable display form for the sidebar font row.
pub fn format_sidebar_font_size(size: f32) -> String {
    format!("{:.1}", normalize_sidebar_font_size(size))
}

/// Whole-app background opacity. 1.0 keeps the palette opaque; lower values
/// let the desktop show through every window's theme surfaces.
pub const BACKGROUND_OPACITY_DEFAULT: f32 = 1.0;
pub const BACKGROUND_OPACITY_MIN: f32 = 0.2;
pub const BACKGROUND_OPACITY_MAX: f32 = 1.0;

/// Clamp and snap a background opacity to the supported five-percent steps.
pub fn normalize_background_opacity(opacity: f32) -> f32 {
    if !opacity.is_finite() {
        return BACKGROUND_OPACITY_DEFAULT;
    }
    let clamped = opacity.clamp(BACKGROUND_OPACITY_MIN, BACKGROUND_OPACITY_MAX);
    // Snap through whole percentages so the stored value, the label, and the
    // live palette agree without float noise like 0.65000004.
    let percent = (clamped * 20.0).round() * 5.0;
    (percent / 100.0).clamp(BACKGROUND_OPACITY_MIN, BACKGROUND_OPACITY_MAX)
}

/// Stable percentage shown beside the opacity slider.
pub fn format_background_opacity(opacity: f32) -> String {
    format!("{:.0}%", normalize_background_opacity(opacity) * 100.0)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct DesktopConfig {
    pub appearance: AppearanceConfig,
    pub workspace: WorkspaceConfig,
    pub terminal: TerminalConfig,
    pub sounds: SoundsConfig,
    pub voice: VoiceConfig,
    pub agents: AgentsConfig,
    pub display: DisplayConfig,
    pub lan: LanConfig,
}

/// Background microphone access and physical input devices require explicit opt-in.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct VoiceConfig {
    pub global_hold: bool,
    /// Explicit keyboard paths only. An empty list must never discover all devices.
    pub global_devices: Vec<PathBuf>,
    /// Working directory for the window Shift+Copilot opens. Unset inherits.
    pub spawn_working_dir: Option<PathBuf>,
    /// Local speech-to-text dictation. Off until the user enables it in
    /// Settings; the composer microphone stays hidden while it is off.
    pub enabled: bool,
    /// Selected local transcription model id from the copie voice catalog.
    pub model: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            global_hold: false,
            global_devices: Vec::new(),
            spawn_working_dir: None,
            enabled: false,
            model: String::new(),
        }
    }
}

/// Desktop feedback is opt-in and independent of the terminal client's bell.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SoundsConfig {
    pub enabled: bool,
}

/// LAN access is off until the user turns it on in Settings.
///
/// A paired phone is another attachment on the local runtime, so this stores
/// only the switch, the port, and hashed device tokens: never a password and
/// never a transcript.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct LanConfig {
    pub enabled: bool,
    pub port: u16,
    pub devices: Vec<copie_desktop_lan::Device>,
}

impl Default for LanConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: copie_desktop_lan::DEFAULT_PORT,
            devices: Vec::new(),
        }
    }
}

/// Built-in pi agents. `subagents` and `swarm` are off until the user enables
/// them in Settings. The Personal Agent is on by default: its switch, self-wake
/// and the assistant limits below are read by the Bridge from the same file.
pub const PROJECT_WORKERS_DEFAULT: u32 = 3;
pub const PROJECT_WORKERS_MIN: u32 = 1;
pub const PROJECT_WORKERS_MAX: u32 = 4;
/// Active Task Leads per Personal Assistant; 0 means no limit.
pub const TASK_LEADS_PER_PERSONAL_DEFAULT: u32 = 0;
pub const TASK_LEADS_PER_PERSONAL_CHOICES: [u32; 5] = [0, 4, 8, 16, 32];
/// Active direct workers a Personal Assistant may run (`task_dispatch`).
pub const DIRECT_WORKERS_PER_PERSONAL_DEFAULT: u32 = 4;
pub const DIRECT_WORKERS_PER_PERSONAL_MIN: u32 = 1;
pub const DIRECT_WORKERS_PER_PERSONAL_MAX: u32 = 4;
pub const COMPACT_PERCENT_DEFAULT: u32 = 70;
pub const CLARIFY_ROUNDS_DEFAULT: u32 = 3;
pub const CLARIFY_TIMEOUT_MIN_DEFAULT: u32 = 30;
/// Per-project daily token budget; 0 disables the budget guard.
pub const PROJECT_DAILY_BUDGET_DEFAULT: u64 = 0;
pub const PROJECT_DAILY_BUDGET_CHOICES: [u64; 5] = [0, 100_000, 250_000, 500_000, 1_000_000];
/// Per-task token budget; 0 disables the task guard.
pub const TASK_TOKEN_BUDGET_DEFAULT: u64 = 0;
pub const TASK_TOKEN_BUDGET_CHOICES: [u64; 5] = [0, 50_000, 100_000, 250_000, 500_000];
/// Compaction mode: `summary` (LLM summary, default) or `fresh` (zero-LLM
/// deterministic handoff into a fresh context window).
pub const COMPACT_STRATEGY_DEFAULT: &str = "summary";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct AgentsConfig {
    pub subagents: bool,
    pub swarm: bool,
    /// Personal Agent enabled and opened at startup.
    pub personal: bool,
    /// Self-wake an idle parent for terminal, question and blocked reports.
    pub background_wake: bool,
    /// Active workers a Task Lead may run (1..=4).
    pub project_workers: u32,
    /// Active Task Leads a Personal Assistant may run; 0 means no limit.
    pub task_leads_per_personal: u32,
    /// Active direct workers a Personal Assistant may run (1..=4).
    pub direct_workers_per_personal: u32,
    /// Context percentage at which the extension compacts a session.
    pub compact_percent: u32,
    /// Clarify rounds allowed per question (1..=3).
    pub clarify_rounds: u32,
    /// Minutes before a waiting question is treated as timed out.
    pub clarify_timeout_min: u32,
    /// Daily token budget for one project; 0 disables the budget guard.
    pub project_daily_budget: u64,
    /// Token budget for one dispatched task; 0 disables the task guard.
    pub task_token_budget: u64,
    /// Compaction strategy: `summary` or `fresh`.
    pub compact_strategy: String,
    /// Advisory file-touch notices across sessions sharing a project root.
    pub coordination: bool,
    /// Surface a few relevant saved memories for each prompt within a small
    /// token budget; off keeps only the stable core memory section.
    pub memory_auto_recall: bool,
    /// Shell used by agent commands: `auto`, `git_bash`, `powershell`, or a
    /// custom executable path. Independent of the terminal panel shell.
    pub shell: String,
    /// Optional model route (`provider/id`) bound to the Personal Assistant.
    /// Empty means inherit the single current model (the default).
    pub personal_model: String,
    /// Optional model route bound to Project Leads. Empty inherits the default.
    pub project_model: String,
    /// Optional model route bound to Workers. Empty inherits the default.
    pub worker_model: String,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            subagents: false,
            swarm: false,
            personal: true,
            background_wake: true,
            project_workers: PROJECT_WORKERS_DEFAULT,
            task_leads_per_personal: TASK_LEADS_PER_PERSONAL_DEFAULT,
            direct_workers_per_personal: DIRECT_WORKERS_PER_PERSONAL_DEFAULT,
            compact_percent: COMPACT_PERCENT_DEFAULT,
            clarify_rounds: CLARIFY_ROUNDS_DEFAULT,
            clarify_timeout_min: CLARIFY_TIMEOUT_MIN_DEFAULT,
            project_daily_budget: PROJECT_DAILY_BUDGET_DEFAULT,
            task_token_budget: TASK_TOKEN_BUDGET_DEFAULT,
            compact_strategy: COMPACT_STRATEGY_DEFAULT.into(),
            coordination: true,
            memory_auto_recall: true,
            shell: copie_desktop_model::terminal_shell::AUTO.into(),
            personal_model: String::new(),
            project_model: String::new(),
            worker_model: String::new(),
        }
    }
}

impl AgentsConfig {
    /// Clamp the numeric limits to the ranges the Bridge enforces.
    pub fn normalized(mut self) -> Self {
        self.project_workers = self
            .project_workers
            .clamp(PROJECT_WORKERS_MIN, PROJECT_WORKERS_MAX);
        self.task_leads_per_personal = self
            .task_leads_per_personal
            .min(*TASK_LEADS_PER_PERSONAL_CHOICES.last().unwrap_or(&32));
        self.direct_workers_per_personal = self
            .direct_workers_per_personal
            .clamp(DIRECT_WORKERS_PER_PERSONAL_MIN, DIRECT_WORKERS_PER_PERSONAL_MAX);
        self.compact_percent = self.compact_percent.clamp(50, 95);
        self.clarify_rounds = self.clarify_rounds.clamp(1, CLARIFY_ROUNDS_DEFAULT);
        self.clarify_timeout_min = self.clarify_timeout_min.clamp(5, 240);
        self.project_daily_budget = self.project_daily_budget.min(1_000_000_000);
        self.task_token_budget = self.task_token_budget.min(1_000_000_000);
        self.compact_strategy = match self.compact_strategy.trim().to_ascii_lowercase().as_str() {
            "fresh" | "fresh_window" | "fresh-window" => "fresh".to_string(),
            _ => COMPACT_STRATEGY_DEFAULT.to_string(),
        };
        self.shell = self.shell.trim().to_string();
        if self.shell.is_empty() {
            self.shell = copie_desktop_model::terminal_shell::AUTO.into();
        }
        self.personal_model = self.personal_model.trim().to_string();
        self.project_model = self.project_model.trim().to_string();
        self.worker_model = self.worker_model.trim().to_string();
        self
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Overall workspace presentation.
    pub layout_mode: LayoutMode,
    /// Built-in color theme. Missing or unknown names fall back to Pure Black.
    pub theme: String,
    /// UI font family. The platform-specific built-in remains the default.
    pub ui_font: Option<String>,
    /// Assistant prose font. Defaults to the UI font, never changes code or input.
    pub ai_font: Option<String>,
    /// Monospace font used by code and terminal panels.
    pub mono_font: Option<String>,
    /// Global text scale. Values outside 0.75..=2.0 fall back to 1.0.
    pub text_scale: f32,
    /// Interface language. English unless the user picks Chinese in Settings.
    #[serde(deserialize_with = "crate::i18n::deserialize_language")]
    pub language: crate::i18n::Language,
    /// Disable non-essential workspace motion.
    pub reduce_motion: bool,
    /// Whole-app background opacity, 0.2..=1.0 in five-percent steps.
    pub background_opacity: f32,
    /// Semantic color overrides. Keys are documented in README.md.
    pub colors: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    Normal,
    #[default]
    FolderTabs,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct WorkspaceConfig {
    /// The optional Jcode account welcome screen was completed or skipped.
    pub account_sign_in_handled: bool,
    /// Selected once from session history, then fixed for Super+Enter / Super+;.
    pub pinned_working_dir: Option<String>,
    /// Default SSH target. Missing or empty means local sessions.
    pub default_remote_host: Option<String>,
    /// Previously used SSH targets, in most-recent-first order.
    pub remote_hosts: Vec<String>,
    pub sidebar: bool,
    pub showcase_keys: bool,
    /// Show the minimap card in the workspace corner.
    pub minimap: bool,
    pub coaching_hints: bool,
    pub session_refresh_seconds: u64,
    /// Show the Jcode account email in the sidebar. Off so a shared or
    /// streamed screen never leaks it.
    pub show_account_email: bool,
    /// Settle horizontal strip scrolling onto the nearest panel edge.
    pub snap_scroll: bool,
    /// Sidebar rows the user removed from view. This is presentation state:
    /// transcripts and project folders stay on disk and can be re-added.
    pub hidden_sidebar: HiddenSidebarConfig,
    /// Per-session transcript font overrides, keyed by session id. Sessions
    /// without an entry follow the live `[display] transcript_font_size`.
    pub transcript_font_sizes: BTreeMap<String, f32>,
}

/// Sidebar-only removals. Empty by default so existing configs upgrade cleanly.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct HiddenSidebarConfig {
    pub sessions: Vec<String>,
    pub projects: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct TerminalConfig {
    pub scrollback_lines: usize,
    /// Which shell a terminal panel starts: `auto`, `powershell`, `git_bash`,
    /// `cmd`, or an absolute path. `auto` uses Git Bash when installed and
    /// PowerShell otherwise. Read by the terminal host for every new panel.
    pub shell: String,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            appearance: AppearanceConfig::default(),
            workspace: WorkspaceConfig::default(),
            terminal: TerminalConfig::default(),
            sounds: SoundsConfig::default(),
            voice: VoiceConfig::default(),
            agents: AgentsConfig::default(),
            display: DisplayConfig::default(),
            lan: LanConfig::default(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            layout_mode: LayoutMode::default(),
            theme: crate::theme::ThemePreset::default().id().into(),
            ui_font: None,
            ai_font: None,
            mono_font: None,
            text_scale: 1.0,
            language: crate::i18n::Language::default(),
            reduce_motion: false,
            background_opacity: BACKGROUND_OPACITY_DEFAULT,
            colors: BTreeMap::new(),
        }
    }
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            account_sign_in_handled: false,
            pinned_working_dir: None,
            default_remote_host: None,
            remote_hosts: Vec::new(),
            sidebar: false,
            showcase_keys: true,
            minimap: false,
            coaching_hints: true,
            // Listing sessions can touch a very large on-disk index. Live
            // events already update the current workspace immediately, so a
            // slower reconciliation cadence keeps external sessions fresh
            // without continuously competing with UI work.
            session_refresh_seconds: 60,
            show_account_email: false,
            snap_scroll: true,
            hidden_sidebar: HiddenSidebarConfig::default(),
            transcript_font_sizes: BTreeMap::new(),
        }
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            shell: copie_desktop_model::terminal_shell::AUTO.into(),
        }
    }
}

impl DesktopConfig {
    fn normalize(mut self) -> Self {
        if !self.appearance.text_scale.is_finite()
            || !(0.75..=2.0).contains(&self.appearance.text_scale)
        {
            self.appearance.text_scale = 1.0;
        }
        self.appearance.background_opacity =
            normalize_background_opacity(self.appearance.background_opacity);
        self.workspace.session_refresh_seconds =
            self.workspace.session_refresh_seconds.clamp(5, 300);
        self.workspace.default_remote_host = self
            .workspace
            .default_remote_host
            .as_deref()
            .and_then(|host| copie_desktop_harness::remote_targets::validate_host(host).ok());
        self.workspace.remote_hosts = normalized_remote_hosts(&self.workspace.remote_hosts);
        self.workspace
            .hidden_sidebar
            .sessions
            .retain(|id| !id.is_empty());
        self.workspace.hidden_sidebar.sessions.sort();
        self.workspace.hidden_sidebar.sessions.dedup();
        self.workspace
            .hidden_sidebar
            .projects
            .retain(|key| !key.is_empty());
        self.workspace.hidden_sidebar.projects.sort();
        self.workspace.hidden_sidebar.projects.dedup();
        self.workspace.transcript_font_sizes = self
            .workspace
            .transcript_font_sizes
            .into_iter()
            .filter(|(session_id, size)| !session_id.is_empty() && size.is_finite())
            .map(|(session_id, size)| (session_id, normalize_transcript_font_size(size)))
            .collect();
        self.display.transcript_font_size =
            normalize_transcript_font_size(self.display.transcript_font_size);
        self.display.sidebar_font_size =
            normalize_sidebar_font_size(self.display.sidebar_font_size);
        self.terminal.scrollback_lines = self.terminal.scrollback_lines.clamp(100, 1_000_000);
        self.terminal.shell = self.terminal.shell.trim().to_string();
        if self.terminal.shell.is_empty() {
            self.terminal.shell = copie_desktop_model::terminal_shell::AUTO.into();
        }
        self.agents = self.agents.normalized();
        self.lan.port = copie_desktop_lan::normalize_port(self.lan.port);
        self.lan
            .devices
            .retain(|device| !device.id.is_empty() && !device.token_hash.is_empty());
        let mut seen = std::collections::HashSet::new();
        self.lan.devices.retain(|device| seen.insert(device.id.clone()));
        self
    }

    pub fn session_refresh_interval(&self) -> Duration {
        Duration::from_secs(self.workspace.session_refresh_seconds)
    }
}

static CONFIG: OnceLock<DesktopConfig> = OnceLock::new();

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextAlignment {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingDisplay {
    Off,
    #[default]
    Full,
    Current,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffDisplay {
    Off,
    #[default]
    Inline,
    Full,
    Pinned,
    File,
}

/// Live native chat preferences. Unlike startup configuration, slash-command
/// changes are reflected in the next render without restarting Desktop.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct DisplayConfig {
    pub alignment: TextAlignment,
    pub compact_notifications: bool,
    pub show_agentgrep_output: bool,
    pub tool_call_details: bool,
    pub thinking_display: ThinkingDisplay,
    pub diff_display: DiffDisplay,
    pub debug_visual: bool,
    pub screenshot_mode: bool,
    /// Transcript body size in logical pixels. Per-session overrides live in
    /// `[workspace] transcript_font_sizes`; this value is the shared default.
    pub transcript_font_size: f32,
    /// Sidebar session name size in logical pixels.
    pub sidebar_font_size: f32,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            alignment: TextAlignment::Left,
            compact_notifications: true,
            show_agentgrep_output: false,
            tool_call_details: false,
            thinking_display: ThinkingDisplay::Full,
            diff_display: DiffDisplay::Inline,
            debug_visual: false,
            screenshot_mode: false,
            transcript_font_size: TRANSCRIPT_FONT_SIZE_DEFAULT,
            sidebar_font_size: SIDEBAR_FONT_SIZE_DEFAULT,
        }
    }
}

static DISPLAY: OnceLock<std::sync::RwLock<DisplayConfig>> = OnceLock::new();

static VOICE: OnceLock<std::sync::RwLock<VoiceConfig>> = OnceLock::new();

static LAN: OnceLock<std::sync::RwLock<LanConfig>> = OnceLock::new();

static AGENTS: OnceLock<std::sync::RwLock<AgentsConfig>> = OnceLock::new();

static TERMINAL_SHELL: OnceLock<std::sync::RwLock<String>> = OnceLock::new();

static SESSION_TRANSCRIPT_FONT_SIZES: OnceLock<
    std::sync::RwLock<BTreeMap<String, f32>>,
> = OnceLock::new();

/// Live voice preferences, so a Settings toggle takes effect without a restart.
pub fn voice() -> VoiceConfig {
    VOICE
        .get_or_init(|| std::sync::RwLock::new(get().voice.clone()))
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Persist the voice toggle and model choice, then publish them to the running UI.
pub fn set_voice(enabled: bool, model: &str) -> Result<VoiceConfig, String> {
    let state = VOICE.get_or_init(|| std::sync::RwLock::new(get().voice.clone()));
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = VoiceConfig {
        enabled,
        model: model.to_string(),
        ..state.clone()
    };
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let values = toml::Value::try_from(&next).map_err(|error| error.to_string())?;
        for key in ["enabled", "model"] {
            persist_value_at(&path(), true, "voice", key, &values[key].to_string())
                .map_err(|error| {
                    crate::i18n::tr_fmt(
                        "Could not save Desktop voice setting: {}",
                        &[&error.to_string()],
                    )
                })?;
        }
    }
    *state = next.clone();
    Ok(next)
}

/// Live LAN access settings, so a Settings toggle starts or stops the gateway
/// without restarting the app.
pub fn lan() -> LanConfig {
    LAN.get_or_init(|| std::sync::RwLock::new(get().lan.clone()))
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn lan_state() -> &'static std::sync::RwLock<LanConfig> {
    LAN.get_or_init(|| std::sync::RwLock::new(get().lan.clone()))
}

/// Persist the switch and port, then publish them to the running UI.
pub fn set_lan(enabled: bool, port: u16) -> Result<LanConfig, String> {
    let state = lan_state();
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = LanConfig {
        enabled,
        port: copie_desktop_lan::normalize_port(port),
        ..state.clone()
    };
    #[cfg(not(any(test, feature = "test-support")))]
    {
        for (key, value) in [
            ("enabled", enabled.to_string()),
            ("port", next.port.to_string()),
        ] {
            persist_value_at(&path(), true, "lan", key, &value).map_err(|error| {
                crate::i18n::tr_fmt("Could not save LAN access: {}", &[&error.to_string()])
            })?;
        }
    }
    *state = next.clone();
    Ok(next)
}

/// Persist the paired-device table. Tokens are already hashed by the gateway.
pub fn set_lan_devices(devices: &[copie_desktop_lan::Device]) -> Result<(), String> {
    let state = lan_state();
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut next = state.clone();
    next.devices = devices.to_vec();
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let value = toml::Value::try_from(devices).map_err(|error| error.to_string())?;
        persist_value_at(&path(), true, "lan", "devices", &value.to_string()).map_err(
            |error| {
                crate::i18n::tr_fmt(
                    "Could not save paired devices: {}",
                    &[&error.to_string()],
                )
            },
        )?;
    }
    *state = next;
    Ok(())
}

/// Live built-in agent preferences. The pi backend reads the same file for
/// each new turn, so toggles take effect without restarting the app.
pub fn agents() -> AgentsConfig {
    AGENTS
        .get_or_init(|| std::sync::RwLock::new(get().agents.clone()))
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Write every `[agents]` key so the file matches the returned config.
fn persist_agents_at(path: &std::path::Path, next: &AgentsConfig) -> Result<(), String> {
    let values = toml::Value::try_from(next).map_err(|error| error.to_string())?;
    for key in [
        "subagents",
        "swarm",
        "personal",
        "background_wake",
        "project_workers",
        "task_leads_per_personal",
        "direct_workers_per_personal",
        "compact_percent",
        "clarify_rounds",
        "clarify_timeout_min",
        "project_daily_budget",
        "task_token_budget",
        "compact_strategy",
        "coordination",
        "memory_auto_recall",
        "shell",
        "personal_model",
        "project_model",
        "worker_model",
    ] {
        persist_value_at(path, true, "agents", key, &values[key].to_string()).map_err(|error| {
            crate::i18n::tr_fmt(
                "Could not save Desktop agent setting: {}",
                &[&error.to_string()],
            )
        })?;
    }
    Ok(())
}

/// Persist the agent switches, then publish them to the running UI.
pub fn set_agents(next: AgentsConfig) -> Result<AgentsConfig, String> {
    let state = AGENTS.get_or_init(|| std::sync::RwLock::new(get().agents.clone()));
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = next.normalized();
    #[cfg(not(any(test, feature = "test-support")))]
    persist_agents_at(&path(), &next)?;
    *state = next.clone();
    Ok(next)
}

pub fn display() -> DisplayConfig {
    DISPLAY
        .get_or_init(|| std::sync::RwLock::new(get().display.clone()))
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

impl DisplayConfig {
    /// Validate first. Invalid input never changes runtime or persisted state.
    pub fn with_setting(&self, key: &str, value: &str) -> Result<Self, String> {
        let mut next = self.clone();
        let boolean = |current: bool| match value {
            "on" | "true" => Ok(true),
            "off" | "false" => Ok(false),
            "toggle" => Ok(!current),
            _ => Err(crate::i18n::tr("Expected on, off, or toggle.").to_string()),
        };
        match key {
            "alignment" => {
                next.alignment = match value {
                    "left" => TextAlignment::Left,
                    "center" => TextAlignment::Center,
                    "right" => TextAlignment::Right,
                    _ => {
                        return Err(crate::i18n::tr("Expected left, center, or right.").into());
                    }
                }
            }
            "thinking_display" => {
                next.thinking_display = match value {
                    "off" => ThinkingDisplay::Off,
                    "full" => ThinkingDisplay::Full,
                    "current" => ThinkingDisplay::Current,
                    _ => {
                        return Err(crate::i18n::tr("Expected off, full, or current.").into());
                    }
                }
            }
            "diff_display" => {
                next.diff_display = match value {
                    "cycle" => match self.diff_display {
                        DiffDisplay::Off => DiffDisplay::Inline,
                        DiffDisplay::Inline => DiffDisplay::Full,
                        DiffDisplay::Full => DiffDisplay::Pinned,
                        DiffDisplay::Pinned => DiffDisplay::File,
                        DiffDisplay::File => DiffDisplay::Off,
                    },
                    "off" => DiffDisplay::Off,
                    "inline" => DiffDisplay::Inline,
                    "full" => DiffDisplay::Full,
                    "pinned" => DiffDisplay::Pinned,
                    "file" => DiffDisplay::File,
                    _ => {
                        return Err(
                            crate::i18n::tr("Expected off, inline, full, pinned, or file.")
                                .into(),
                        );
                    }
                }
            }
            "compact_notifications" => {
                next.compact_notifications = boolean(self.compact_notifications)?
            }
            "show_agentgrep_output" => {
                next.show_agentgrep_output = boolean(self.show_agentgrep_output)?
            }
            "tool_call_details" => next.tool_call_details = boolean(self.tool_call_details)?,
            "debug_visual" => next.debug_visual = boolean(self.debug_visual)?,
            "screenshot_mode" => next.screenshot_mode = boolean(self.screenshot_mode)?,
            "transcript_font_size" => {
                let parsed = value.trim().parse::<f32>().map_err(|_| {
                    crate::i18n::tr("Expected a font size between 9 and 24.").to_string()
                })?;
                if !parsed.is_finite() {
                    return Err(crate::i18n::tr("Expected a font size between 9 and 24.").into());
                }
                next.transcript_font_size = normalize_transcript_font_size(parsed);
            }
            "sidebar_font_size" => {
                let parsed = value.trim().parse::<f32>().map_err(|_| {
                    crate::i18n::tr("Expected a font size between 8 and 20.").to_string()
                })?;
                if !parsed.is_finite() {
                    return Err(crate::i18n::tr("Expected a font size between 8 and 20.").into());
                }
                next.sidebar_font_size = normalize_sidebar_font_size(parsed);
            }
            _ => {
                return Err(crate::i18n::tr("Unknown Desktop display setting.").into());
            }
        }
        Ok(next)
    }

    pub fn value(&self, key: &str) -> Option<String> {
        let values = toml::Value::try_from(self).ok()?;
        let value = values.get(key)?;
        Some(
            value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string()),
        )
    }
}

/// Preserve unrelated settings and comments using the same writer as the
/// appearance preferences. Runtime state changes only after persistence succeeds.
pub fn set_display(key: &str, value: &str) -> Result<DisplayConfig, String> {
    let state = DISPLAY.get_or_init(|| std::sync::RwLock::new(get().display.clone()));
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = state.with_setting(key, value)?;
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let values = toml::Value::try_from(&next).map_err(|error| error.to_string())?;
        persist_value_at(
            &path(),
            true,
            "display",
            key,
            &values[key].to_string(),
        )
        .map_err(|error| {
            crate::i18n::tr_fmt(
                "Could not save Desktop display setting: {}",
                &[&error.to_string()],
            )
        })?;
    }
    *state = next.clone();
    Ok(next)
}

/// Persist the terminal shell choice and publish it to the running UI.
pub fn set_terminal_shell(shell: &str) -> Result<String, String> {
    let shell = shell.trim().to_string();
    let shell = if shell.is_empty() {
        copie_desktop_model::terminal_shell::AUTO.to_string()
    } else {
        shell
    };
    let state = TERMINAL_SHELL.get_or_init(|| {
        std::sync::RwLock::new(get().terminal.shell.clone())
    });
    #[cfg(not(any(test, feature = "test-support")))]
    persist_terminal_shell_at(&path(), true, &shell).map_err(|error| {
        crate::i18n::tr_fmt(
            "Could not save the terminal shell: {}",
            &[&error.to_string()],
        )
    })?;
    *state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = shell.clone();
    Ok(shell)
}

/// Live terminal shell choice, including changes made by another window.
pub fn terminal_shell() -> String {
    TERMINAL_SHELL
        .get_or_init(|| std::sync::RwLock::new(get().terminal.shell.clone()))
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Live agent shell choice, shared with the pi extension.
pub fn agent_shell() -> String {
    agents().shell
}

/// Persist the agent shell choice and publish it to the running UI and any
/// already-open agent sessions before their next turn.
pub fn set_agent_shell(shell: &str) -> Result<String, String> {
    let shell = shell.trim().to_string();
    let shell = if shell.is_empty() {
        copie_desktop_model::terminal_shell::AUTO.to_string()
    } else {
        shell
    };
    let mut next = agents();
    next.shell = shell;
    let next = set_agents(next)?;
    #[cfg(not(any(test, feature = "test-support")))]
    {
        copie_desktop_model::terminal_shell::write_agent_shell_state_for_spec(&next.shell)
            .map_err(|error| {
                crate::i18n::tr_fmt(
                    "Could not save the agent shell: {}",
                    &[&error.to_string()],
                )
            })?;
    }
    Ok(next.shell)
}

/// Live shared transcript font size. Sessions without an override follow this.
pub fn transcript_font_size() -> f32 {
    normalize_transcript_font_size(display().transcript_font_size)
}

/// Persist the shared transcript font size and publish it immediately.
pub fn set_transcript_font_size(size: f32) -> Result<f32, String> {
    let size = normalize_transcript_font_size(size);
    set_display("transcript_font_size", &format_transcript_font_size(size))?;
    Ok(size)
}

/// Live sidebar font size.
pub fn sidebar_font_size() -> f32 {
    normalize_sidebar_font_size(display().sidebar_font_size)
}

/// Project titles read two points above the session names so the grouping
/// stays distinct at every sidebar size.
pub const SIDEBAR_PROJECT_TITLE_OFFSET: f32 = 2.0;

/// Project title size for the current sidebar font size.
pub fn sidebar_project_title_font_size() -> f32 {
    sidebar_font_size() + SIDEBAR_PROJECT_TITLE_OFFSET
}

/// Persist the sidebar font size and publish it immediately.
pub fn set_sidebar_font_size(size: f32) -> Result<f32, String> {
    let size = normalize_sidebar_font_size(size);
    set_display("sidebar_font_size", &format_sidebar_font_size(size))?;
    Ok(size)
}

/// Live whole-app background opacity, including changes made by other windows.
pub fn background_opacity() -> f32 {
    crate::theme::Theme::background_opacity()
}

/// Persist the whole-app background opacity and apply it to every window.
pub fn set_background_opacity(opacity: f32) -> Result<f32, String> {
    let opacity = normalize_background_opacity(opacity);
    persist_background_opacity(opacity).map_err(|error| {
        crate::i18n::tr_fmt(
            "Could not save background opacity: {}",
            &[&error.to_string()],
        )
    })?;
    crate::theme::Theme::set_background_opacity(opacity);
    Ok(opacity)
}

fn session_transcript_font_sizes() -> &'static std::sync::RwLock<BTreeMap<String, f32>> {
    SESSION_TRANSCRIPT_FONT_SIZES
        .get_or_init(|| std::sync::RwLock::new(get().workspace.transcript_font_sizes.clone()))
}

/// Per-session override, or `None` when the session follows the shared size.
pub fn session_transcript_font_size(session_id: &str) -> Option<f32> {
    session_transcript_font_sizes()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .copied()
        .map(normalize_transcript_font_size)
}

/// Persist a session override and publish it to the running UI.
pub fn set_session_transcript_font_size(
    session_id: &str,
    size: f32,
) -> Result<f32, String> {
    if session_id.is_empty() {
        return Err("session id is empty".to_string());
    }
    let size = normalize_transcript_font_size(size);
    let state = session_transcript_font_sizes();
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut next = state.clone();
    next.insert(session_id.to_string(), size);
    persist_transcript_font_sizes(&next)?;
    *state = next;
    Ok(size)
}

/// Remove a session override so it follows the shared font size again.
pub fn clear_session_transcript_font_size(session_id: &str) -> Result<(), String> {
    let state = session_transcript_font_sizes();
    let mut state = state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.contains_key(session_id) {
        return Ok(());
    }
    let mut next = state.clone();
    next.remove(session_id);
    persist_transcript_font_sizes(&next)?;
    *state = next;
    Ok(())
}

pub fn get() -> &'static DesktopConfig {
    let config = CONFIG.get_or_init(load);
    // Publish the persisted preference as the fallback for every translation,
    // including the runtime crates that cannot read the config themselves.
    crate::i18n::set_default_language(config.appearance.language);
    config
}

/// Read the latest choice, including changes made by another window.
pub fn account_sign_in_handled() -> bool {
    load().workspace.account_sign_in_handled
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_account_sign_in_handled() -> std::io::Result<()> {
    persist_value_at(
        &path(),
        true,
        "workspace",
        "account_sign_in_handled",
        "true",
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_account_sign_in_handled() -> std::io::Result<()> {
    Ok(())
}

pub fn path() -> PathBuf {
    if let Some(path) = std::env::var_os("COPIE_CONFIG")
        .or_else(|| std::env::var_os("JCODE_DESKTOP_CONFIG"))
    {
        return PathBuf::from(path);
    }
    copie_desktop_model::platform_dirs::state_dir()
        .unwrap_or_else(|| PathBuf::from(".copie"))
        .join("config.toml")
}

/// Persist one appearance value without reserializing the rest of the shared
/// Jcode config (and thereby losing its comments or settings unknown to us).
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_theme(theme: &str) -> std::io::Result<()> {
    let path = path();
    let standalone = true;
    persist_theme_at(&path, standalone, theme)
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_theme(_theme: &str) -> std::io::Result<()> {
    // UI tests exercise the production selection path without ever touching
    // the developer's real ~/.jcode/config.toml. Disk behavior is covered by
    // persist_theme_at against an isolated temporary directory below.
    Ok(())
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_layout_mode(layout_mode: LayoutMode) -> std::io::Result<()> {
    let path = path();
    let standalone = true;
    persist_layout_mode_at(&path, standalone, layout_mode)
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_layout_mode(_layout_mode: LayoutMode) -> std::io::Result<()> {
    Ok(())
}

fn persist_theme_at(path: &std::path::Path, standalone: bool, theme: &str) -> std::io::Result<()> {
    persist_appearance_value_at(path, standalone, "theme", &format!("{theme:?}"))
}

fn persist_layout_mode_at(
    path: &std::path::Path,
    standalone: bool,
    layout_mode: LayoutMode,
) -> std::io::Result<()> {
    let value = toml::Value::try_from(layout_mode)
        .expect("layout mode serializes")
        .to_string();
    persist_appearance_value_at(path, standalone, "layout_mode", &value)
}

/// Persist the whole-app background opacity without touching other settings.
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_background_opacity(opacity: f32) -> std::io::Result<()> {
    persist_background_opacity_at(&path(), true, opacity)
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_background_opacity(_opacity: f32) -> std::io::Result<()> {
    Ok(())
}

fn persist_background_opacity_at(
    path: &std::path::Path,
    standalone: bool,
    opacity: f32,
) -> std::io::Result<()> {
    let value = format!("{:.2}", normalize_background_opacity(opacity));
    persist_appearance_value_at(path, standalone, "background_opacity", &value)
}

fn persist_appearance_value_at(
    path: &std::path::Path,
    standalone: bool,
    key: &str,
    value: &str,
) -> std::io::Result<()> {
    persist_value_at(path, standalone, "appearance", key, value)
}

/// Save the interface language without rewriting the rest of the shared config.
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_language(language: crate::i18n::Language) -> std::io::Result<()> {
    // copie's config.toml is standalone: `[appearance]`, not `[desktop.appearance]`.
    persist_language_at(&path(), true, language)
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_language(_language: crate::i18n::Language) -> std::io::Result<()> {
    Ok(())
}

fn persist_language_at(
    path: &std::path::Path,
    standalone: bool,
    language: crate::i18n::Language,
) -> std::io::Result<()> {
    let value = toml::Value::try_from(language)
        .expect("language serializes")
        .to_string();
    persist_appearance_value_at(path, standalone, "language", &value)
}

/// Whether the workspace corner shows the minimap card.
pub fn minimap() -> bool {
    if cfg!(any(test, feature = "test-support"))
        && std::env::var_os("JCODE_DESKTOP_CONFIG").is_none()
    {
        return false;
    }
    load().workspace.minimap
}

/// Save the minimap switch without touching other workspace settings.
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_minimap(enabled: bool) -> std::io::Result<()> {
    persist_value_at(
        &path(),
        true,
        "workspace",
        "minimap",
        if enabled { "true" } else { "false" },
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_minimap(_enabled: bool) -> std::io::Result<()> {
    Ok(())
}

/// Save the "show pressed shortcuts" switch.
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_showcase_keys(enabled: bool) -> std::io::Result<()> {
    persist_value_at(
        &path(),
        true,
        "workspace",
        "showcase_keys",
        if enabled { "true" } else { "false" },
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_showcase_keys(_enabled: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_pinned_working_dir(directory: &str) -> std::io::Result<()> {
    persist_pinned_working_dir_at(
        &path(),
        true,
        directory,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_pinned_working_dir(_directory: &str) -> std::io::Result<()> {
    Ok(())
}

fn persist_pinned_working_dir_at(
    path: &std::path::Path,
    standalone: bool,
    directory: &str,
) -> std::io::Result<()> {
    persist_value_at(
        path,
        standalone,
        "workspace",
        "pinned_working_dir",
        &toml::Value::String(directory.into()).to_string(),
    )
}

/// Save the default SSH target, or an empty string to explicitly select local.
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_default_remote_host(host: Option<&str>) -> std::io::Result<()> {
    persist_default_remote_host_at(
        &path(),
        true,
        host,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_default_remote_host(host: Option<&str>) -> std::io::Result<()> {
    // Selection tests must never write the user's real config.
    remote_host_value(host).map(|_| ())
}

/// Save normalized, deduplicated recent targets without rewriting shared settings.
#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_remote_hosts(hosts: &[String]) -> std::io::Result<()> {
    persist_remote_hosts_at(
        &path(),
        true,
        hosts,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_remote_hosts(_hosts: &[String]) -> std::io::Result<()> {
    Ok(())
}

fn remote_host_value(host: Option<&str>) -> std::io::Result<String> {
    match host.filter(|host| !host.trim().is_empty()) {
        Some(host) => copie_desktop_harness::remote_targets::validate_host(host)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error)),
        None => Ok(String::new()),
    }
}

fn normalized_remote_hosts(hosts: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for host in hosts {
        if let Ok(host) = copie_desktop_harness::remote_targets::validate_host(host) {
            if !result.contains(&host) {
                result.push(host);
            }
        }
    }
    result
}

fn persist_default_remote_host_at(
    path: &std::path::Path,
    standalone: bool,
    host: Option<&str>,
) -> std::io::Result<()> {
    persist_value_at(
        path,
        standalone,
        "workspace",
        "default_remote_host",
        &toml::Value::String(remote_host_value(host)?).to_string(),
    )
}

fn persist_remote_hosts_at(
    path: &std::path::Path,
    standalone: bool,
    hosts: &[String],
) -> std::io::Result<()> {
    let value = toml::Value::Array(
        normalized_remote_hosts(hosts)
            .into_iter()
            .map(toml::Value::String)
            .collect(),
    );
    persist_value_at(
        path,
        standalone,
        "workspace",
        "remote_hosts",
        &value.to_string(),
    )
}

/// Sidebar rows removed by the user. This is intentionally read on its own
/// instead of through `get()` so a malformed unrelated section cannot make a
/// previously hidden row reappear.
pub fn sidebar_hidden() -> HiddenSidebarConfig {
    if cfg!(any(test, feature = "test-support"))
        && std::env::var_os("JCODE_DESKTOP_CONFIG").is_none()
    {
        return HiddenSidebarConfig::default();
    }
    sidebar_hidden_at(&path())
}

fn sidebar_hidden_at(path: &std::path::Path) -> HiddenSidebarConfig {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text, true)
            .map(|config| config.normalize().workspace.hidden_sidebar)
            .unwrap_or_default(),
        Err(_) => HiddenSidebarConfig::default(),
    }
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_sidebar_hidden(hidden: &HiddenSidebarConfig) -> std::io::Result<()> {
    persist_sidebar_hidden_at(&path(), true, hidden)
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_sidebar_hidden(_hidden: &HiddenSidebarConfig) -> std::io::Result<()> {
    // UI tests must not write the developer's real config; disk behavior is
    // covered by persist_sidebar_hidden_at against a temporary directory.
    Ok(())
}

fn persist_sidebar_hidden_at(
    path: &std::path::Path,
    standalone: bool,
    hidden: &HiddenSidebarConfig,
) -> std::io::Result<()> {
    let value = toml::Value::try_from(hidden)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    persist_value_at(
        path,
        standalone,
        "workspace",
        "hidden_sidebar",
        &value.to_string(),
    )
}

#[cfg(not(any(test, feature = "test-support")))]
fn persist_transcript_font_sizes(sizes: &BTreeMap<String, f32>) -> Result<(), String> {
    persist_transcript_font_sizes_at(&path(), true, sizes).map_err(|error| {
        crate::i18n::tr_fmt(
            "Could not save Desktop display setting: {}",
            &[&error.to_string()],
        )
    })
}

#[cfg(any(test, feature = "test-support"))]
fn persist_transcript_font_sizes(_sizes: &BTreeMap<String, f32>) -> Result<(), String> {
    Ok(())
}

fn persist_transcript_font_sizes_at(
    path: &std::path::Path,
    standalone: bool,
    sizes: &BTreeMap<String, f32>,
) -> std::io::Result<()> {
    let value = toml::Value::Table(
        sizes
            .iter()
            .map(|(session_id, size)| {
                (
                    session_id.clone(),
                    toml::Value::Float(f64::from(*size)),
                )
            })
            .collect(),
    );
    persist_value_at(
        path,
        standalone,
        "workspace",
        "transcript_font_sizes",
        &value.to_string(),
    )
}

fn persist_value_at(
    path: &std::path::Path,
    standalone: bool,
    section_name: &str,
    key: &str,
    value: &str,
) -> std::io::Result<()> {
    let section = if standalone {
        format!("[{section_name}]")
    } else {
        format!("[desktop.{section_name}]")
    };
    let mut text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    // The shared jcode config can already hold a duplicated table outside
    // Desktop's sections (for example a second pasted `[display.colors]`).
    // The file is still line-structured, so this edit cannot make it worse and
    // must not be refused. Any other parse failure means the structure itself
    // is unknown, so the file is left untouched.
    let tolerated_duplicate = match parse(&text, standalone) {
        Ok(_) => false,
        Err(error) if is_duplicate_table(&error) => true,
        Err(error) => {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error));
        }
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let section_index = lines.iter().position(|line| {
        line.split('#')
            .next()
            .is_some_and(|value| value.trim() == section)
    });
    if let Some(start) = section_index {
        let end = lines[start + 1..]
            .iter()
            .position(|line| line.trim_start().starts_with('['))
            .map_or(lines.len(), |offset| start + 1 + offset);
        if let Some(index) = (start + 1..end).find(|&index| {
            lines[index]
                .split_once('=')
                .is_some_and(|(candidate, _)| candidate.trim() == key)
        }) {
            // Replace only the parsed value span. This also handles hand-edited
            // multiline arrays without losing the key's trailing comment or
            // rewriting neighboring settings.
            let mut tail = lines[index..end].join("\n");
            let values: BTreeMap<String, toml::Spanned<toml::Value>> = toml::from_str(&tail)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            let span = values[key].span();
            tail.replace_range(span, value);
            // `split`, not `lines`: a trailing blank line before the next
            // table must survive the round trip.
            lines.splice(index..end, tail.split('\n').map(str::to_owned));
        } else {
            lines.insert(start + 1, format!("{key} = {value}"));
        }
    } else {
        if !text.is_empty() && !text.ends_with('\n') {
            lines.push(String::new());
        }
        lines.push(section.into());
        lines.push(format!("{key} = {value}"));
    }
    text = lines.join("\n");
    text.push('\n');
    match parse(&text, standalone) {
        Ok(_) => {}
        // Still the pre-existing duplicate, and Desktop's own tables parse.
        Err(error)
            if tolerated_duplicate
                && is_duplicate_table(&error)
                && parse(&desktop_sections(&text, standalone), standalone).is_ok() => {}
        Err(error) => {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error));
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("toml.tmp");
    fs::write(&temporary, text)?;
    fs::rename(temporary, path)
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_sounds_enabled(enabled: bool) -> std::io::Result<()> {
    persist_sounds_enabled_at(
        &path(),
        true,
        enabled,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_sounds_enabled(_enabled: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn persist_show_account_email(show: bool) -> std::io::Result<()> {
    persist_value_at(
        &path(),
        true,
        "workspace",
        "show_account_email",
        if show { "true" } else { "false" },
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn persist_show_account_email(_show: bool) -> std::io::Result<()> {
    Ok(())
}

fn persist_terminal_shell_at(
    path: &std::path::Path,
    standalone: bool,
    shell: &str,
) -> std::io::Result<()> {
    persist_value_at(
        path,
        standalone,
        "terminal",
        "shell",
        &toml::Value::String(shell.to_string()).to_string(),
    )
}

fn persist_sounds_enabled_at(
    path: &std::path::Path,
    standalone: bool,
    enabled: bool,
) -> std::io::Result<()> {
    persist_value_at(
        path,
        standalone,
        "sounds",
        "enabled",
        if enabled { "true" } else { "false" },
    )
}

fn load() -> DesktopConfig {
    // Unit tests must not depend on whoever runs them. Reading the developer's
    // ~/.jcode/config.toml made theme-colour assertions pass or fail with
    // their chosen theme. Tests that need a file set JCODE_DESKTOP_CONFIG.
    if cfg!(any(test, feature = "test-support"))
        && std::env::var_os("JCODE_DESKTOP_CONFIG").is_none()
    {
        return DesktopConfig::default();
    }
    load_from(&path())
}

fn load_from(path: &std::path::Path) -> DesktopConfig {
    match fs::read_to_string(path) {
        Ok(text) => match parse(&text, true) {
            Ok(config) => config.normalize(),
            Err(error) => {
                eprintln!(
                    "ignoring invalid desktop config {}: {error}",
                    path.display()
                );
                DesktopConfig::default()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DesktopConfig::default(),
        Err(error) => {
            eprintln!("failed to read desktop config {}: {error}", path.display());
            DesktopConfig::default()
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct JcodeConfig {
    desktop: DesktopConfig,
}

fn parse(text: &str, standalone: bool) -> Result<DesktopConfig, toml::de::Error> {
    if standalone {
        toml::from_str(text)
    } else {
        toml::from_str::<JcodeConfig>(text).map(|config| config.desktop)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn background_opacity_defaults_opaque_and_snaps_to_five_percent_steps() {
        assert_eq!(
            super::DesktopConfig::default().appearance.background_opacity,
            super::BACKGROUND_OPACITY_DEFAULT
        );
        assert_eq!(super::normalize_background_opacity(f32::NAN), 1.0);
        assert_eq!(
            super::normalize_background_opacity(0.0),
            super::BACKGROUND_OPACITY_MIN
        );
        assert_eq!(super::normalize_background_opacity(2.0), 1.0);
        assert_eq!(super::normalize_background_opacity(0.62), 0.6);
        assert_eq!(super::normalize_background_opacity(0.63), 0.65);
        assert_eq!(super::format_background_opacity(0.6), "60%");
        for (standalone, section) in [(true, "appearance"), (false, "desktop.appearance")] {
            let parse = |value: &str| {
                super::parse(&format!("[{section}]\nbackground_opacity = {value}\n"), standalone)
                    .unwrap()
                    .normalize()
                    .appearance
                    .background_opacity
            };
            assert!((parse("0.65") - 0.65).abs() < 0.001);
            assert_eq!(parse("9.0"), 1.0);
            assert_eq!(parse("-1.0"), super::BACKGROUND_OPACITY_MIN);
        }
    }

    #[test]
    fn background_opacity_persists_in_appearance_without_touching_neighbors() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "# keep me\n[appearance]\ntheme = \"pure_black\"\n",
        )
        .unwrap();
        super::persist_background_opacity_at(&path, true, 0.6).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("theme = \"pure_black\""));
        assert_eq!(text.matches("background_opacity").count(), 1);
        assert!(
            (super::parse(&text, true)
                .unwrap()
                .normalize()
                .appearance
                .background_opacity
                - 0.6)
                .abs()
                < 0.001
        );
        super::persist_background_opacity_at(&path, true, 0.75).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("background_opacity").count(), 1);
        assert!(
            (super::parse(&text, true)
                .unwrap()
                .normalize()
                .appearance
                .background_opacity
                - 0.75)
                .abs()
                < 0.001
        );
    }

    #[test]
    fn agents_default_off_and_persist_as_standalone_section() {
        let defaults = super::DesktopConfig::default();
        assert!(!defaults.agents.subagents);
        assert!(!defaults.agents.swarm);
        assert!(defaults.agents.personal);
        assert!(defaults.agents.background_wake);
        assert_eq!(defaults.agents.project_workers, 3);
        assert_eq!(defaults.agents.task_leads_per_personal, 0);
        assert_eq!(defaults.agents.direct_workers_per_personal, 4);
        assert_eq!(defaults.agents.compact_percent, 70);
        assert_eq!(defaults.agents.clarify_rounds, 3);
        assert_eq!(defaults.agents.clarify_timeout_min, 30);
        assert_eq!(defaults.agents.project_daily_budget, 0);
        assert_eq!(defaults.agents.task_token_budget, 0);
        assert_eq!(defaults.agents.compact_strategy, "summary");
        assert!(defaults.agents.coordination);
        assert!(defaults.agents.memory_auto_recall);
        assert_eq!(defaults.agents.shell, "auto");
        assert!(defaults.agents.personal_model.is_empty());
        assert!(defaults.agents.project_model.is_empty());
        assert!(defaults.agents.worker_model.is_empty());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, "[appearance]\ntheme = \"pure_black\"\n").unwrap();
        super::persist_value_at(&path, true, "agents", "subagents", "true").unwrap();
        super::persist_value_at(&path, true, "agents", "swarm", "false").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("theme = \"pure_black\""));
        let config = super::parse(&text, true).unwrap();
        assert!(config.agents.subagents);
        assert!(!config.agents.swarm);
    }

    #[test]
    fn agent_settings_round_trip_through_the_config_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, "[appearance]\ntheme = \"pure_black\"\n").unwrap();
        let next = super::AgentsConfig {
            subagents: true,
            swarm: true,
            personal: false,
            background_wake: false,
            project_workers: 4,
            task_leads_per_personal: 8,
            direct_workers_per_personal: 2,
            compact_percent: 75,
            clarify_rounds: 2,
            clarify_timeout_min: 45,
            project_daily_budget: 250_000,
            task_token_budget: 100_000,
            compact_strategy: "fresh".into(),
            coordination: false,
            memory_auto_recall: false,
            shell: "git_bash".into(),
            personal_model: "openai/gpt-5".into(),
            project_model: "anthropic/claude-sonnet".into(),
            worker_model: "deepseek/deepseek-chat".into(),
        };
        super::persist_agents_at(&path, &next).unwrap();
        // A second save must replace the same keys instead of duplicating them.
        super::persist_agents_at(&path, &next).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("project_workers =").count(), 1);
        assert_eq!(text.matches("task_leads_per_personal =").count(), 1);
        assert_eq!(text.matches("direct_workers_per_personal =").count(), 1);
        assert_eq!(text.matches("\npersonal =").count(), 1);
        assert_eq!(text.matches("shell =").count(), 1);
        assert_eq!(text.matches("personal_model =").count(), 1);
        assert_eq!(text.matches("project_model =").count(), 1);
        assert_eq!(text.matches("worker_model =").count(), 1);
        assert_eq!(text.matches("project_daily_budget =").count(), 1);
        assert_eq!(text.matches("task_token_budget =").count(), 1);
        assert_eq!(text.matches("compact_strategy =").count(), 1);
        assert_eq!(text.matches("coordination =").count(), 1);
        assert_eq!(text.matches("memory_auto_recall =").count(), 1);
        let parsed = super::parse(&text, true).unwrap();
        assert_eq!(parsed.agents, next);
        assert_eq!(parsed.appearance.theme, "pure_black");
        // Reopening the app reads the same values back from disk.
        let reopened = super::load_from(&path);
        assert_eq!(reopened.agents, next);
    }

    #[test]
    fn agent_limits_clamp_when_loaded_or_saved() {
        let clamped = super::AgentsConfig {
            project_workers: 9,
            task_leads_per_personal: 99,
            direct_workers_per_personal: 9,
            compact_percent: 10,
            clarify_rounds: 0,
            clarify_timeout_min: 1,
            project_daily_budget: u64::MAX,
            task_token_budget: u64::MAX,
            compact_strategy: "weird".into(),
            ..super::AgentsConfig::default()
        }
        .normalized();
        assert_eq!(clamped.project_workers, super::PROJECT_WORKERS_MAX);
        assert_eq!(clamped.task_leads_per_personal, 32);
        assert_eq!(clamped.direct_workers_per_personal, super::DIRECT_WORKERS_PER_PERSONAL_MAX);
        assert_eq!(clamped.compact_percent, 50);
        assert_eq!(clamped.clarify_rounds, 1);
        assert_eq!(clamped.clarify_timeout_min, 5);
        assert_eq!(clamped.project_daily_budget, 1_000_000_000);
        assert_eq!(clamped.task_token_budget, 1_000_000_000);
        assert_eq!(clamped.compact_strategy, "summary");
        let zero = super::AgentsConfig {
            project_workers: 0,
            direct_workers_per_personal: 0,
            clarify_rounds: 9,
            clarify_timeout_min: 999,
            ..super::AgentsConfig::default()
        }
        .normalized();
        assert_eq!(zero.project_workers, super::PROJECT_WORKERS_MIN);
        assert_eq!(zero.direct_workers_per_personal, super::DIRECT_WORKERS_PER_PERSONAL_MIN);
        assert_eq!(zero.clarify_rounds, super::CLARIFY_ROUNDS_DEFAULT);
        assert_eq!(zero.clarify_timeout_min, 240);
    }

    #[test]
    fn display_settings_validate_every_supported_mode() {
        let defaults = super::DisplayConfig::default();
        for mode in ["off", "inline", "full", "pinned", "file"] {
            assert_eq!(
                defaults
                    .with_setting("diff_display", mode)
                    .unwrap()
                    .value("diff_display")
                    .as_deref(),
                Some(mode)
            );
        }
        let mut cycling = defaults.clone();
        for _ in 0..5 {
            cycling = cycling.with_setting("diff_display", "cycle").unwrap();
        }
        assert_eq!(cycling.diff_display, defaults.diff_display);
        for mode in ["off", "full", "current"] {
            assert_eq!(
                defaults
                    .with_setting("thinking_display", mode)
                    .unwrap()
                    .value("thinking_display")
                    .as_deref(),
                Some(mode)
            );
        }
        for mode in ["left", "center", "right"] {
            assert_eq!(
                defaults
                    .with_setting("alignment", mode)
                    .unwrap()
                    .value("alignment")
                    .as_deref(),
                Some(mode)
            );
        }
        for key in [
            "compact_notifications",
            "show_agentgrep_output",
            "tool_call_details",
            "debug_visual",
            "screenshot_mode",
        ] {
            assert_eq!(
                defaults
                    .with_setting(key, "on")
                    .unwrap()
                    .value(key)
                    .as_deref(),
                Some("true")
            );
            assert_eq!(
                defaults
                    .with_setting(key, "off")
                    .unwrap()
                    .value(key)
                    .as_deref(),
                Some("false")
            );
            assert_ne!(
                defaults.with_setting(key, "toggle").unwrap().value(key),
                defaults.value(key)
            );
            assert!(defaults.with_setting(key, "maybe").is_err());
        }
        assert!(defaults.with_setting("alignment", "up").is_err());
        assert!(defaults.with_setting("thinking_display", "hidden").is_err());
        assert!(defaults.with_setting("unknown", "on").is_err());
        assert_eq!(defaults, super::DisplayConfig::default());
    }

    #[test]
    fn transcript_font_size_defaults_clamps_and_validates() {
        let defaults = super::DisplayConfig::default();
        assert_eq!(
            defaults.transcript_font_size,
            super::TRANSCRIPT_FONT_SIZE_DEFAULT
        );
        assert_eq!(
            defaults
                .value("transcript_font_size")
                .as_deref(),
            Some("13.5")
        );
        assert_eq!(super::normalize_transcript_font_size(8.0), 9.0);
        assert_eq!(super::normalize_transcript_font_size(30.0), 24.0);
        assert_eq!(super::normalize_transcript_font_size(13.26), 13.5);
        assert_eq!(super::normalize_transcript_font_size(13.24), 13.0);
        assert_eq!(
            super::normalize_transcript_font_size(f32::NAN),
            super::TRANSCRIPT_FONT_SIZE_DEFAULT
        );
        assert_eq!(
            defaults
                .with_setting("transcript_font_size", "13.5")
                .unwrap()
                .transcript_font_size,
            13.5
        );
        assert_eq!(
            defaults
                .with_setting("transcript_font_size", "100")
                .unwrap()
                .transcript_font_size,
            super::TRANSCRIPT_FONT_SIZE_MAX
        );
        assert!(defaults.with_setting("transcript_font_size", "wide").is_err());
    }

    #[test]
    fn sidebar_font_size_defaults_clamps_and_validates() {
        let defaults = super::DisplayConfig::default();
        assert_eq!(
            defaults.sidebar_font_size,
            super::SIDEBAR_FONT_SIZE_DEFAULT
        );
        assert_eq!(defaults.value("sidebar_font_size").as_deref(), Some("12.0"));
        assert_eq!(super::normalize_sidebar_font_size(1.0), 8.0);
        assert_eq!(super::normalize_sidebar_font_size(99.0), 20.0);
        assert_eq!(super::normalize_sidebar_font_size(12.26), 12.5);
        assert_eq!(
            super::normalize_sidebar_font_size(f32::NAN),
            super::SIDEBAR_FONT_SIZE_DEFAULT
        );
        assert_eq!(
            defaults
                .with_setting("sidebar_font_size", "14.5")
                .unwrap()
                .sidebar_font_size,
            14.5
        );
        assert!(defaults.with_setting("sidebar_font_size", "big").is_err());
    }

    #[test]
    fn transcript_font_size_persists_display_and_session_overrides() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "# keep me\n[display]\nalignment = \"left\"\ntranscript_font_size = 12.5\n",
        )
        .unwrap();
        super::persist_value_at(&path, true, "display", "transcript_font_size", "13.5")
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("alignment = \"left\""));
        assert_eq!(text.matches("transcript_font_size =").count(), 1);
        assert_eq!(
            super::parse(&text, true)
                .unwrap()
                .normalize()
                .display
                .transcript_font_size,
            13.5
        );

        let mut sizes = BTreeMap::new();
        sizes.insert("session-a".to_string(), 14.0);
        sizes.insert("session-b".to_string(), 9.0);
        super::persist_transcript_font_sizes_at(&path, true, &sizes).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("transcript_font_sizes =").count(), 1);
        let config = super::parse(&text, true).unwrap().normalize();
        assert_eq!(config.workspace.transcript_font_sizes, sizes);
        assert_eq!(config.display.transcript_font_size, 13.5);

        sizes.remove("session-b");
        super::persist_transcript_font_sizes_at(&path, true, &sizes).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("transcript_font_sizes =").count(), 1);
        assert_eq!(
            super::parse(&text, true)
                .unwrap()
                .normalize()
                .workspace
                .transcript_font_sizes,
            sizes
        );

        let mut config = super::DesktopConfig::default();
        config
            .workspace
            .transcript_font_sizes
            .insert(String::new(), 14.0);
        config
            .workspace
            .transcript_font_sizes
            .insert("session-a".to_string(), 30.0);
        config.display.transcript_font_size = 1.0;
        let normalized = config.normalize();
        assert_eq!(normalized.workspace.transcript_font_sizes.len(), 1);
        assert_eq!(
            normalized.workspace.transcript_font_sizes["session-a"],
            super::TRANSCRIPT_FONT_SIZE_MAX
        );
        assert_eq!(
            normalized.display.transcript_font_size,
            super::TRANSCRIPT_FONT_SIZE_MIN
        );
    }

    #[test]
    fn transcript_font_size_runtime_overrides_are_per_session() {
        let first = format!("font-size-runtime-first-{}", std::process::id());
        let second = format!("font-size-runtime-second-{}", std::process::id());
        let _ = super::clear_session_transcript_font_size(&first);
        let _ = super::clear_session_transcript_font_size(&second);
        assert_eq!(super::session_transcript_font_size(&first), None);
        assert_eq!(super::session_transcript_font_size(&second), None);
        assert!(super::set_session_transcript_font_size("", 14.0).is_err());

        assert_eq!(
            super::set_session_transcript_font_size(&first, 30.0).unwrap(),
            super::TRANSCRIPT_FONT_SIZE_MAX
        );
        assert_eq!(
            super::session_transcript_font_size(&first),
            Some(super::TRANSCRIPT_FONT_SIZE_MAX)
        );
        assert_eq!(super::session_transcript_font_size(&second), None);

        super::clear_session_transcript_font_size(&first).unwrap();
        assert_eq!(super::session_transcript_font_size(&first), None);
        super::clear_session_transcript_font_size(&second).unwrap();
    }

    #[test]
    fn display_preferences_roundtrip_without_overwriting_neighbors() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, "# user comment\n[desktop.appearance]\ntheme = \"pure_black\"\n[desktop.display]\nthinking_display = \"full\" # retained\n").unwrap();
        super::persist_value_at(&path, false, "display", "thinking_display", "\"current\"")
            .unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("# user comment"));
        assert!(text.contains("# retained"));
        assert!(text.contains("theme = \"pure_black\""));
        let config = super::parse(&text, false).unwrap();
        assert_eq!(
            config.display.thinking_display,
            super::ThinkingDisplay::Current
        );
    }
    use super::*;

    #[test]
    fn global_voice_defaults_off_without_implicit_devices() {
        let defaults = DesktopConfig::default();
        assert!(!defaults.voice.global_hold);
        assert!(defaults.voice.global_devices.is_empty());
        for standalone in [false, true] {
            let prefix = if standalone { "voice" } else { "desktop.voice" };
            for text in [String::new(), format!("[{prefix}]\n")] {
                let voice = parse(&text, standalone).unwrap().voice;
                assert!(!voice.global_hold);
                assert!(voice.global_devices.is_empty());
            }
        }
    }

    #[test]
    fn global_voice_parses_explicit_opt_in_and_device_paths() {
        let device = "/dev/input/by-path/platform-i8042-serio-0-event-kbd";
        for standalone in [false, true] {
            let prefix = if standalone { "voice" } else { "desktop.voice" };
            let text = format!("[{prefix}]\nglobal_hold = true\nglobal_devices = ['{device}']\n");
            let voice = parse(&text, standalone).unwrap().voice;
            assert!(voice.global_hold);
            assert_eq!(voice.global_devices, vec![PathBuf::from(device)]);
            assert_eq!(voice.spawn_working_dir, None);
            let voice = parse(
                &format!("[{prefix}]\nspawn_working_dir = '/repo'\n"),
                standalone,
            )
            .unwrap()
            .voice;
            assert_eq!(voice.spawn_working_dir, Some(PathBuf::from("/repo")));
            let voice = parse(&format!("[{prefix}]\nglobal_hold = true\n"), standalone)
                .unwrap()
                .voice;
            assert!(voice.global_hold);
            assert!(voice.global_devices.is_empty());
            let voice = parse(
                &format!("[{prefix}]\nglobal_devices = ['{device}']\n"),
                standalone,
            )
            .unwrap()
            .voice;
            assert!(!voice.global_hold);
            assert_eq!(voice.global_devices, vec![PathBuf::from(device)]);
            for invalid in [
                "global_hold = 'true'",
                "global_devices = 'all'",
                "global_devices = [42]",
            ] {
                assert!(parse(&format!("[{prefix}]\n{invalid}\n"), standalone).is_err());
            }
        }
    }

    #[test]
    fn account_sign_in_choice_survives_restart_without_changing_other_settings() {
        assert!(!DesktopConfig::default().workspace.account_sign_in_handled);
        for standalone in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let original = "# keep shared configuration\nmodel = 'keep-me'\n";
            fs::write(&path, original).unwrap();
            for _ in 0..2 {
                persist_value_at(
                    &path,
                    standalone,
                    "workspace",
                    "account_sign_in_handled",
                    "true",
                )
                .unwrap();
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.starts_with(original));
                assert!(
                    parse(&text, standalone)
                        .unwrap()
                        .workspace
                        .account_sign_in_handled
                );
                assert_eq!(text.matches("account_sign_in_handled =").count(), 1);
            }
        }
    }

    #[test]
    fn sounds_default_off_and_persist_without_rewriting_other_preferences() {
        assert!(!DesktopConfig::default().sounds.enabled);
        for standalone in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let original = "# keep shared configuration\nmodel = 'keep-me'\n";
            fs::write(&path, original).unwrap();
            assert!(!parse(original, standalone).unwrap().sounds.enabled);
            for enabled in [true, false, true] {
                persist_sounds_enabled_at(&path, standalone, enabled).unwrap();
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.starts_with(original));
                assert_eq!(parse(&text, standalone).unwrap().sounds.enabled, enabled);
                assert_eq!(text.matches("enabled =").count(), 1);
            }
        }
    }

    #[test]
    fn remote_preferences_default_local_and_normalize_safe_unique_targets() {
        let defaults = DesktopConfig::default();
        assert!(defaults.workspace.default_remote_host.is_none());
        assert!(defaults.workspace.remote_hosts.is_empty());
        let config = parse(
            "[workspace]\ndefault_remote_host = '  user@desktop  '\nremote_hosts = [' desktop ', 'desktop', '', '-Fbad', 'user@[::1]', 'other']\n",
            true,
        ).unwrap().normalize();
        assert_eq!(
            config.workspace.default_remote_host.as_deref(),
            Some("user@desktop")
        );
        assert_eq!(
            config.workspace.remote_hosts,
            ["desktop", "user@[::1]", "other"]
        );
        for host in ["", "   ", "-oProxyCommand=bad", "a b"] {
            let text = format!("[workspace]\ndefault_remote_host = {host:?}\n");
            assert!(
                parse(&text, true)
                    .unwrap()
                    .normalize()
                    .workspace
                    .default_remote_host
                    .is_none()
            );
        }
    }

    #[test]
    fn remote_preferences_persist_shared_and_standalone_and_switch_back_local() {
        for standalone in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let section = if standalone {
                "workspace"
            } else {
                "desktop.workspace"
            };
            fs::write(&path, format!("# preserve this\nmodel = 'shared-model'\n[{section}] # workspace preferences\nsidebar = false\n# host preference\n")).unwrap();
            persist_default_remote_host_at(&path, standalone, Some(" user@desktop ")).unwrap();
            persist_remote_hosts_at(
                &path,
                standalone,
                &[
                    " desktop ".into(),
                    "desktop".into(),
                    "user@[::1]".into(),
                    "-bad".into(),
                ],
            )
            .unwrap();
            let text = fs::read_to_string(&path).unwrap();
            for preserved in [
                "# preserve this",
                "model = 'shared-model'",
                "# workspace preferences",
                "sidebar = false",
                "# host preference",
            ] {
                assert!(text.contains(preserved));
            }
            let config = parse(&text, standalone).unwrap().normalize();
            assert_eq!(
                config.workspace.default_remote_host.as_deref(),
                Some("user@desktop")
            );
            assert_eq!(config.workspace.remote_hosts, ["desktop", "user@[::1]"]);
            for local in [None, Some(""), Some("   ")] {
                persist_default_remote_host_at(&path, standalone, local).unwrap();
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.contains("default_remote_host = \"\""));
                assert_eq!(text.matches("default_remote_host =").count(), 1);
                let config = parse(&text, standalone).unwrap().normalize();
                assert!(config.workspace.default_remote_host.is_none());
                assert_eq!(config.workspace.remote_hosts, ["desktop", "user@[::1]"]);
            }
            persist_remote_hosts_at(&path, standalone, &[]).unwrap();
            assert!(
                parse(&fs::read_to_string(path).unwrap(), standalone)
                    .unwrap()
                    .workspace
                    .remote_hosts
                    .is_empty()
            );
        }
    }

    #[test]
    fn invalid_remote_preferences_do_not_overwrite_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "# original\nmodel = 'keep'\n";
        fs::write(&path, original).unwrap();
        for host in ["-Fbad", "user@-host", "host\n"] {
            assert_eq!(
                persist_default_remote_host_at(&path, false, Some(host))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        fs::write(&path, "[invalid").unwrap();
        assert!(persist_default_remote_host_at(&path, false, Some("desktop")).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "[invalid");
    }

    #[test]
    fn remote_preferences_preserve_inline_comments_and_replace_multiline_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[desktop.workspace]\ndefault_remote_host = 'old' # chosen host\nremote_hosts = [\n  'old',\n  'other',\n] # saved targets\nsidebar = false # untouched\n").unwrap();
        persist_default_remote_host_at(&path, false, None).unwrap();
        persist_remote_hosts_at(&path, false, &["new".into()]).unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("default_remote_host = \"\" # chosen host"));
        assert!(text.contains("# saved targets"));
        assert!(text.contains("sidebar = false # untouched"));
        let config = parse(&text, false).unwrap().normalize();
        assert!(config.workspace.default_remote_host.is_none());
        assert_eq!(config.workspace.remote_hosts, ["new"]);
    }

    #[test]
    fn pinned_directory_round_trips_in_shared_and_standalone_config() {
        for standalone in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, "# keep this comment\n").unwrap();
            let directory = "/home/person/project with 'quotes' and \"double quotes\"";
            persist_pinned_working_dir_at(&path, standalone, directory).unwrap();
            persist_theme_at(&path, standalone, "neutral-light").unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("# keep this comment"));
            let config = parse(&text, standalone).unwrap();
            assert_eq!(
                config.workspace.pinned_working_dir.as_deref(),
                Some(directory)
            );
            assert_eq!(config.appearance.theme, "neutral-light");
        }
    }

    #[test]
    fn language_defaults_to_english_and_round_trips_in_both_config_layouts() {
        use crate::i18n::Language;
        assert_eq!(
            DesktopConfig::default().appearance.language,
            Language::En,
            "English must stay the default"
        );
        for standalone in [false, true] {
            let section = if standalone {
                "appearance"
            } else {
                "desktop.appearance"
            };
            // Missing and unknown values fall back to English.
            for text in [
                String::new(),
                format!("[{section}]\nlanguage = \"klingon\"\n"),
            ] {
                assert_eq!(
                    parse(&text, standalone).unwrap().appearance.language,
                    Language::En
                );
            }
            for (value, expected) in [
                ("en", Language::En),
                ("zh_hans", Language::ZhHans),
                ("zh", Language::ZhHans),
                ("zh-CN", Language::ZhHans),
            ] {
                let text = format!("[{section}]\nlanguage = \"{value}\"\n");
                assert_eq!(
                    parse(&text, standalone).unwrap().appearance.language,
                    expected,
                    "{value} in {section}"
                );
            }
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, "# keep this comment\n").unwrap();
            persist_language_at(&path, standalone, Language::ZhHans).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("# keep this comment"));
            assert_eq!(
                parse(&text, standalone).unwrap().appearance.language,
                Language::ZhHans
            );
            persist_language_at(&path, standalone, Language::En).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert_eq!(
                parse(&text, standalone).unwrap().appearance.language,
                Language::En
            );
        }
    }

    #[test]
    fn ai_font_parses_in_shared_and_standalone_config_without_ui_override() {
        for (text, standalone) in [
            ("[desktop.appearance]\nai_font = \"Urbanist\"", false),
            ("[appearance]\nai_font = \"Urbanist\"", true),
        ] {
            let config = parse(text, standalone).unwrap();
            assert_eq!(config.appearance.ai_font.as_deref(), Some("Urbanist"));
            assert!(config.appearance.ui_font.is_none());
            assert!(config.appearance.mono_font.is_none());
        }
        assert!(DesktopConfig::default().appearance.ai_font.is_none());
    }

    #[test]
    fn theme_defaults_to_neutral_dark_and_preserves_explicit_preferences() {
        assert_eq!(DesktopConfig::default().appearance.theme, "neutral-dark");
        for standalone in [false, true] {
            let section = if standalone {
                "appearance"
            } else {
                "desktop.appearance"
            };
            for text in [String::new(), format!("[{section}]\ntext_scale = 1.25\n")] {
                assert_eq!(
                    parse(&text, standalone).unwrap().appearance.theme,
                    "neutral-dark"
                );
            }
            for preset in crate::theme::ThemePreset::ALL {
                let text = format!("[{section}]\ntheme = {:?}\n", preset.id());
                assert_eq!(
                    parse(&text, standalone).unwrap().appearance.theme,
                    preset.id()
                );
            }
        }
    }

    #[test]
    fn partial_config_keeps_safe_defaults_and_normalizes_ranges() {
        let config: DesktopConfig = toml::from_str(
            r##"
            [appearance]
            theme = "neutral-dark"
            text_scale = 9.0
            [appearance.colors]
            accent = "#ff00aa"
            [workspace]
            sidebar = false
            session_refresh_seconds = 0
            [terminal]
            scrollback_lines = 12
        "##,
        )
        .unwrap();
        let config = config.normalize();
        assert_eq!(config.appearance.text_scale, 1.0);
        assert_eq!(config.appearance.layout_mode, LayoutMode::FolderTabs);
        assert_eq!(config.appearance.theme, "neutral-dark");
        assert_eq!(config.appearance.colors["accent"], "#ff00aa");
        assert!(!config.workspace.sidebar);
        assert_eq!(config.workspace.session_refresh_seconds, 5);
        assert_eq!(config.terminal.scrollback_lines, 100);
    }

    #[test]
    fn desktop_section_coexists_with_shared_jcode_settings() {
        let config = parse(
            r#"
                model = "openai:gpt-5"
                [desktop.workspace]
                sidebar = false
            "#,
            false,
        )
        .unwrap();
        assert!(!config.workspace.sidebar);
        assert_eq!(config.appearance.text_scale, 1.0);
    }

    #[test]
    fn persisting_theme_preserves_shared_settings_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "# keep me\nmodel = \"openai:gpt-5\"\n[desktop.appearance] # ui\ntext_scale = 1.25\n",
        )
        .unwrap();
        persist_theme_at(&path, false, "neutral-light").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("model = \"openai:gpt-5\""));
        assert!(text.contains("text_scale = 1.25"));
        assert_eq!(
            parse(&text, false).unwrap().appearance.theme,
            "neutral-light"
        );
        persist_theme_at(&path, false, "warm-studio").unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(text.matches("theme =").count(), 1);
        assert_eq!(parse(&text, false).unwrap().appearance.theme, "warm-studio");
    }

    #[test]
    fn layout_mode_defaults_to_folder_tabs_and_persists_without_losing_config() {
        assert_eq!(
            DesktopConfig::default().appearance.layout_mode,
            LayoutMode::FolderTabs
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "# keep me\nmodel = \"openai:gpt-5\"\n").unwrap();

        persist_layout_mode_at(&path, false, LayoutMode::Normal).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("model = \"openai:gpt-5\""));
        assert_eq!(
            parse(&text, false).unwrap().appearance.layout_mode,
            LayoutMode::Normal
        );

        persist_layout_mode_at(&path, false, LayoutMode::FolderTabs).unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(text.matches("layout_mode =").count(), 1);
        assert_eq!(
            parse(&text, false).unwrap().appearance.layout_mode,
            LayoutMode::FolderTabs
        );
    }

    #[test]
    fn hidden_sidebar_round_trips_and_keeps_other_workspace_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "pinned_working_dir = \"/tmp/project\"\n").unwrap();
        let hidden = HiddenSidebarConfig {
            sessions: vec!["session-a".into(), "session-b".into()],
            projects: vec!["/tmp/project".into(), r"C:\Users\example\project".into()],
        };

        persist_sidebar_hidden_at(&path, true, &hidden).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("pinned_working_dir = \"/tmp/project\""));
        assert_eq!(text.matches("hidden_sidebar =").count(), 1);
        assert_eq!(parse(&text, true).unwrap().workspace.hidden_sidebar, hidden);
        assert_eq!(sidebar_hidden_at(&path), hidden);

        let cleared = HiddenSidebarConfig::default();
        persist_sidebar_hidden_at(&path, true, &cleared).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("hidden_sidebar =").count(), 1);
        assert_eq!(parse(&text, true).unwrap().workspace.hidden_sidebar, cleared);
    }

    #[test]
    fn hidden_sidebar_defaults_for_legacy_configs_and_normalizes_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "pinned_working_dir = \"/tmp/project\"\n").unwrap();
        assert_eq!(sidebar_hidden_at(&path), HiddenSidebarConfig::default());
        fs::write(
            &path,
            "[workspace]\nhidden_sidebar = { sessions = [\"\"], projects = [\"\", \"/a\"] }\n",
        )
        .unwrap();
        assert_eq!(
            sidebar_hidden_at(&path),
            HiddenSidebarConfig {
                sessions: Vec::new(),
                projects: vec!["/a".into()],
            }
        );

        let mut config = DesktopConfig::default();
        config.workspace.hidden_sidebar = HiddenSidebarConfig {
            sessions: vec!["b".into(), "".into(), "a".into(), "b".into()],
            projects: vec!["/z".into(), "/a".into(), "/z".into()],
        };
        let normalized = config.normalize();
        assert_eq!(normalized.workspace.hidden_sidebar.sessions, vec!["a", "b"]);
        assert_eq!(
            normalized.workspace.hidden_sidebar.projects,
            vec!["/a", "/z"]
        );
    }
}

/// toml reports a repeated header as "invalid table header\nduplicate key ...".
fn is_duplicate_table(error: &toml::de::Error) -> bool {
    error.message().contains("duplicate key")
}

/// Only the tables Desktop owns, so they can be validated on their own when
/// an unrelated part of the shared file does not parse.
fn desktop_sections(text: &str, standalone: bool) -> String {
    if standalone {
        return text.to_owned();
    }
    let mut owned = false;
    let mut out = String::new();
    for line in text.lines() {
        let header = line.split('#').next().unwrap_or_default().trim();
        if header.starts_with('[') {
            let name = header.trim_matches(|c| c == '[' || c == ']').trim();
            owned = name == "desktop" || name.starts_with("desktop.");
        }
        if owned {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod persist_tolerance_tests {
    #[test]
    fn duplicate_inside_desktop_sections_is_still_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "[desktop.workspace]\nsidebar = true\n\n[desktop.workspace]\n";
        std::fs::write(&path, original).unwrap();
        assert!(super::persist_pinned_working_dir_at(&path, false, "/tmp/project").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn pinned_dir_updates_in_place_beside_a_duplicate_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[display.colors]\n\n[desktop.workspace]\npinned_working_dir = \"/old\"\n\n[display.colors]\nai = \"#ffaa00\"\n",
        )
        .unwrap();
        super::persist_pinned_working_dir_at(&path, false, "/tmp/project").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[display.colors]\n\n[desktop.workspace]\npinned_working_dir = \"/tmp/project\"\n\n[display.colors]\nai = \"#ffaa00\"\n"
        );
    }

    #[test]
    fn pinned_dir_saves_despite_unrelated_duplicate_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "[display.colors]\n\n[display.colors]\n";
        std::fs::write(&path, original).unwrap();
        super::persist_pinned_working_dir_at(&path, false, "/tmp/project").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(original));
        assert!(text.contains("[desktop.workspace]\npinned_working_dir = \"/tmp/project\""));
    }

    #[test]
    fn terminal_shell_defaults_to_auto_and_persists_in_the_terminal_table() {
        assert_eq!(super::DesktopConfig::default().terminal.shell, "auto");
        // Missing or blank values fall back to auto instead of breaking the config.
        assert_eq!(
            super::parse("[terminal]\nshell = '  '\n", true)
                .unwrap()
                .normalize()
                .terminal
                .shell,
            "auto"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "# keep me\n[terminal]\nscrollback_lines = 5000\nshell = \"git_bash\"\n",
        )
        .unwrap();
        super::persist_terminal_shell_at(&path, true, "cmd").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"));
        assert!(text.contains("scrollback_lines = 5000"));
        let parsed = super::parse(&text, true).unwrap();
        assert_eq!(parsed.terminal.shell, "cmd");
        assert_eq!(parsed.terminal.scrollback_lines, 5000);

        // A custom executable path survives the round trip verbatim.
        super::persist_terminal_shell_at(&path, true, r"C:\Program Files\Git\bin\bash.exe").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed = super::parse(&text, true).unwrap();
        assert_eq!(parsed.terminal.shell, r"C:\Program Files\Git\bin\bash.exe");
        assert_eq!(text.matches("shell =").count(), 1);
    }
}
