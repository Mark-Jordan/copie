//! Role-based prompt assets: assembly, task templates, budgets and versioning.
//!
//! Design 6.11: every agent's system prompt is `common (L0) + role (L1)`
//! (`worker` also gets its `worker_function` segment). The static prefix is
//! stable across tasks and turns so it stays cache friendly. Task segments
//! (L2) are rendered from structured fields by `render_task` and injected as
//! the first task message; runtime context (L3) is injected by the extension
//! through `before_agent_start` and budgeted separately.
//!
//! Assets live under `assets/prompts/` and are embedded at build time, so the
//! loader never depends on files next to the binary.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MANIFEST_SOURCE: &str = include_str!("../../assets/prompts/manifest.json");
const COMMON_SOURCE: &str = include_str!("../../assets/prompts/common/base.md");
const PERSONAL_SOURCE: &str = include_str!("../../assets/prompts/roles/personal.md");
const PROJECT_LEAD_SOURCE: &str = include_str!("../../assets/prompts/roles/project_lead.md");
const WORKER_BASE_SOURCE: &str = include_str!("../../assets/prompts/roles/worker_base.md");
const WORKER_FUNCTION_SOURCES: [(&str, &str); 6] = [
    (
        "dev",
        include_str!("../../assets/prompts/roles/worker_functions/dev.md"),
    ),
    (
        "verify",
        include_str!("../../assets/prompts/roles/worker_functions/verify.md"),
    ),
    (
        "review",
        include_str!("../../assets/prompts/roles/worker_functions/review.md"),
    ),
    (
        "research",
        include_str!("../../assets/prompts/roles/worker_functions/research.md"),
    ),
    (
        "docs",
        include_str!("../../assets/prompts/roles/worker_functions/docs.md"),
    ),
    (
        "general",
        include_str!("../../assets/prompts/roles/worker_functions/general.md"),
    ),
];
const TASK_SOURCES: [(&str, &str); 3] = [
    (
        "project_dispatch",
        include_str!("../../assets/prompts/tasks/project_dispatch.md"),
    ),
    (
        "worker_brief",
        include_str!("../../assets/prompts/tasks/worker_brief.md"),
    ),
    (
        "reviewer_brief",
        include_str!("../../assets/prompts/tasks/reviewer_brief.md"),
    ),
];

/// Field caps for task segments (design 6.11.5). Excess is truncated and
/// recorded in `RenderedTask::truncated_fields`.
const FIELD_CHAR_CAPS: [(&str, usize); 2] = [("goal", 120), ("user_quote", 300)];
/// Short enumerations rendered inline (`read, write`) instead of as bullets.
const INLINE_LIST_FIELDS: [&str; 3] = ["involved_projects", "allowed_roots", "ops"];
const FIELD_LIST_CAPS: [(&str, usize); 12] = [
    ("scope_in", 5),
    ("scope_out", 5),
    ("assumptions", 3),
    ("acceptance_criteria", 6),
    ("risks", 3),
    ("refs", 8),
    ("constraints", 5),
    ("involved_projects", 5),
    ("allowed_roots", 5),
    ("ops", 5),
    ("diff_refs", 8),
    ("test_commands", 5),
];

/// Truncation priority when a rendered task exceeds its token budget, lowest
/// priority first (design 6.11.5). Protected fields (scope_out,
/// acceptance_criteria, dod, constraints, allowed_roots, ops, refs) are never
/// dropped; if they alone exceed the budget the renderer refuses instead.
const TRUNCATION_ORDER: [&str; 8] = [
    "background",
    "examples",
    "history_refs",
    "risks",
    "assumptions",
    "user_quote",
    "user_scenario",
    "expected_outcome",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Personal,
    Project,
    Worker,
}

impl AgentRole {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentRole::Personal => "personal",
            AgentRole::Project => "project",
            AgentRole::Worker => "worker",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "personal" => Some(AgentRole::Personal),
            "project" | "project_lead" => Some(AgentRole::Project),
            "worker" => Some(AgentRole::Worker),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerFunction {
    Dev,
    Verify,
    Review,
    Research,
    Docs,
    General,
}

impl WorkerFunction {
    pub const ALL: [WorkerFunction; 6] = [
        WorkerFunction::Dev,
        WorkerFunction::Verify,
        WorkerFunction::Review,
        WorkerFunction::Research,
        WorkerFunction::Docs,
        WorkerFunction::General,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkerFunction::Dev => "dev",
            WorkerFunction::Verify => "verify",
            WorkerFunction::Review => "review",
            WorkerFunction::Research => "research",
            WorkerFunction::Docs => "docs",
            WorkerFunction::General => "general",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "dev" => Some(WorkerFunction::Dev),
            "verify" => Some(WorkerFunction::Verify),
            "review" => Some(WorkerFunction::Review),
            "research" => Some(WorkerFunction::Research),
            "docs" => Some(WorkerFunction::Docs),
            "general" => Some(WorkerFunction::General),
            _ => None,
        }
    }
}

/// Contract-frozen prompt profile (`docs/personal-agent-contract.md` §7):
/// `personal`, `project_lead`, or `worker` with its `worker_function`
/// (defaults to `"general"` for old/unknown records).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PromptProfile {
    Personal,
    ProjectLead,
    Worker(String),
}

impl PromptProfile {
    pub fn personal() -> Self {
        PromptProfile::Personal
    }

    pub fn project_lead() -> Self {
        PromptProfile::ProjectLead
    }

    pub fn worker(function: WorkerFunction) -> Self {
        PromptProfile::Worker(function.as_str().to_string())
    }

    /// Parse the `(role, worker_function)` pair from session metadata or
    /// environment. A worker without a function defaults to `general`.
    pub fn parse(role: &str, worker_function: Option<&str>) -> Result<Self, PromptError> {
        let parsed =
            AgentRole::parse(role).ok_or_else(|| PromptError::UnknownRole(role.to_string()))?;
        let function = worker_function.map(str::trim).filter(|value| !value.is_empty());
        match parsed {
            AgentRole::Personal => {
                if let Some(value) = function {
                    let function = WorkerFunction::parse(value).ok_or_else(|| {
                        PromptError::UnknownWorkerFunction(value.to_string())
                    })?;
                    return Err(PromptError::UnexpectedWorkerFunction(
                        function.as_str().to_string(),
                    ));
                }
                Ok(PromptProfile::Personal)
            }
            AgentRole::Project => {
                if let Some(value) = function {
                    let function = WorkerFunction::parse(value).ok_or_else(|| {
                        PromptError::UnknownWorkerFunction(value.to_string())
                    })?;
                    return Err(PromptError::UnexpectedWorkerFunction(
                        function.as_str().to_string(),
                    ));
                }
                Ok(PromptProfile::ProjectLead)
            }
            AgentRole::Worker => {
                let value = function.unwrap_or("general");
                let function = WorkerFunction::parse(value)
                    .ok_or_else(|| PromptError::UnknownWorkerFunction(value.to_string()))?;
                Ok(PromptProfile::Worker(function.as_str().to_string()))
            }
        }
    }

    pub fn role(&self) -> AgentRole {
        match self {
            PromptProfile::Personal => AgentRole::Personal,
            PromptProfile::ProjectLead => AgentRole::Project,
            PromptProfile::Worker(_) => AgentRole::Worker,
        }
    }

    /// Worker function for `Worker` profiles; `None` for other roles.
    pub fn function(&self) -> Result<Option<WorkerFunction>, PromptError> {
        match self {
            PromptProfile::Personal | PromptProfile::ProjectLead => Ok(None),
            PromptProfile::Worker(value) => {
                let value = value.trim();
                let value = if value.is_empty() { "general" } else { value };
                WorkerFunction::parse(value)
                    .map(Some)
                    .ok_or_else(|| PromptError::UnknownWorkerFunction(value.to_string()))
            }
        }
    }

    pub fn key(&self) -> String {
        match self {
            PromptProfile::Personal => "personal".to_string(),
            PromptProfile::ProjectLead => "project_lead".to_string(),
            PromptProfile::Worker(value) => {
                let value = value.trim();
                let name = if value.is_empty() { "general" } else { value };
                format!("worker.{name}")
            }
        }
    }

    /// User-facing name for the role, following the interface language.
    pub fn role_display(&self) -> &'static str {
        role_display_for(self.role(), copie_desktop_i18n::language())
    }
}

fn role_display_for(role: AgentRole, language: copie_desktop_i18n::Language) -> &'static str {
    use copie_desktop_i18n::Language;
    match (role, language) {
        (AgentRole::Personal, Language::ZhHans) => "个人助理",
        (AgentRole::Personal, Language::En) => "Personal Assistant",
        (AgentRole::Project, Language::ZhHans) => "任务负责人",
        (AgentRole::Project, Language::En) => "Task Lead",
        (AgentRole::Worker, _) => "Worker",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskTemplate {
    ProjectDispatch,
    WorkerBrief,
    ReviewerBrief,
}

impl TaskTemplate {
    pub fn key(self) -> &'static str {
        match self {
            TaskTemplate::ProjectDispatch => "project_dispatch",
            TaskTemplate::WorkerBrief => "worker_brief",
            TaskTemplate::ReviewerBrief => "reviewer_brief",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptError {
    UnknownRole(String),
    UnknownWorkerFunction(String),
    UnexpectedWorkerFunction(String),
    MissingFields(Vec<String>),
    UnknownPlaceholder(String),
    BudgetExceeded {
        template: &'static str,
        budget_tokens: usize,
        tokens: usize,
    },
    InvalidTemplate(String),
}

impl fmt::Display for PromptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PromptError::UnknownRole(value) => write!(f, "unknown agent role: {value}"),
            PromptError::UnknownWorkerFunction(value) => {
                write!(f, "unknown worker_function: {value}")
            }
            PromptError::UnexpectedWorkerFunction(value) => {
                write!(f, "worker_function {value} is only valid for role=worker")
            }
            PromptError::MissingFields(fields) => {
                write!(f, "task brief is missing required fields: {}", fields.join(", "))
            }
            PromptError::UnknownPlaceholder(name) => {
                write!(f, "unknown task template placeholder: {{{name}}}")
            }
            PromptError::BudgetExceeded {
                template,
                budget_tokens,
                tokens,
            } => write!(
                f,
                "task segment {template} exceeds budget: {tokens} > {budget_tokens} tokens"
            ),
            PromptError::InvalidTemplate(message) => write!(f, "invalid task template: {message}"),
        }
    }
}

impl std::error::Error for PromptError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedTask {
    pub text: String,
    pub tokens: usize,
    pub truncated: bool,
    pub truncated_fields: Vec<String>,
    pub template_version: &'static str,
    pub prompt_hash: String,
}

#[derive(Clone, Debug, Deserialize)]
struct AssetSpec {
    #[allow(dead_code)]
    file: String,
    version: String,
    #[allow(dead_code)]
    budget_tokens: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct TaskSpec {
    #[allow(dead_code)]
    file: String,
    version: String,
    budget_tokens: usize,
    #[allow(dead_code)]
    target_tokens: usize,
    required: Vec<String>,
    vars: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Manifest {
    #[allow(dead_code)]
    version: u32,
    common: AssetSpec,
    roles: BTreeMap<String, AssetSpec>,
    worker_functions: BTreeMap<String, AssetSpec>,
    tasks: BTreeMap<String, TaskSpec>,
    budgets: BTreeMap<String, usize>,
}

fn manifest() -> &'static Manifest {
    static MANIFEST: OnceLock<Manifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str(MANIFEST_SOURCE).expect("prompts manifest must be valid JSON")
    })
}

fn trim_asset(source: &str) -> &str {
    source.trim_end()
}

fn worker_function_source(function: WorkerFunction) -> &'static str {
    WORKER_FUNCTION_SOURCES
        .iter()
        .find(|(name, _)| *name == function.as_str())
        .map(|(_, source)| trim_asset(source))
        .expect("every worker function has an embedded asset")
}

fn task_source(template: TaskTemplate) -> &'static str {
    TASK_SOURCES
        .iter()
        .find(|(name, _)| *name == template.key())
        .map(|(_, source)| *source)
        .expect("every task template has an embedded asset")
}

/// Conservative token estimate used for prompt budgets: ASCII text costs one
/// token per four characters; non-ASCII (CJK) characters cost one token each.
/// Real tokenizers do slightly better on Chinese, so budgets are safe upper
/// bounds.
pub fn estimate_tokens(text: &str) -> usize {
    let mut word = 0usize;
    let mut symbol = 0usize;
    let mut wide = 0usize;
    for ch in text.chars() {
        if !ch.is_ascii() {
            wide += 1;
        } else if ch.is_ascii_alphanumeric() || ch == ' ' {
            word += 1;
        } else {
            symbol += 1;
        }
    }
    // Words average about four characters per token; punctuation, braces and
    // quotes break into their own tokens more often, so they count at three
    // characters per token. Non-ASCII (CJK) stays one token per character.
    word.div_ceil(4) + symbol.div_ceil(3) + wide
}

/// Stable 64-bit FNV-1a hash rendered as 16 lowercase hex digits.
pub fn hash_text(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// L0 common base + L1 role base (+ worker function segment). Deterministic
/// for a profile, so the static prefix is cache friendly.
pub fn static_system_text(profile: &PromptProfile) -> Result<String, PromptError> {
    let common = trim_asset(COMMON_SOURCE);
    match profile {
        PromptProfile::Personal => Ok(format!("{common}\n\n{}", trim_asset(PERSONAL_SOURCE))),
        PromptProfile::ProjectLead => Ok(format!("{common}\n\n{}", trim_asset(PROJECT_LEAD_SOURCE))),
        PromptProfile::Worker(_) => {
            let function = profile.function()?.unwrap_or(WorkerFunction::General);
            Ok(format!(
                "{common}\n\n{}\n\n{}",
                trim_asset(WORKER_BASE_SOURCE),
                worker_function_source(function)
            ))
        }
    }
}

/// Budget for a dispatcher-authored task role overlay. The overlay sharpens
/// the fixed role/function prompt for one dispatched task (identity, required
/// capabilities, task-specific rules) without duplicating the shared base.
pub const TASK_ROLE_MAX_TOKENS: usize = 520;

fn task_role_list(
    object: &serde_json::Map<String, Value>,
    field: &str,
    max_items: usize,
    max_chars: usize,
) -> Result<Vec<String>, String> {
    let Some(value) = object.get(field) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .ok_or_else(|| format!("E_INVALID: task_prompt.{field} must be an array of strings"))?;
    if items.len() > max_items {
        return Err(format!(
            "E_INVALID: task_prompt.{field} allows at most {max_items} entries"
        ));
    }
    let mut out = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(format!(
                "E_INVALID: task_prompt.{field} entries must be strings"
            ));
        };
        let clean = text.replace(['\n', '\r'], " ");
        let clean = clean.trim();
        if clean.is_empty() {
            continue;
        }
        if clean.chars().count() > max_chars {
            return Err(format!(
                "E_INVALID: task_prompt.{field} entry is longer than {max_chars} characters"
            ));
        }
        out.push(clean.to_string());
    }
    Ok(out)
}

/// Render the per-task role overlay written by the dispatching agent for one
/// worker: a short identity, required capabilities and task-specific rules.
/// Deterministic, bounded and additive to (never replacing) the static role
/// prompt, so the prefix stays cacheable and two dispatches can be compared.
pub fn render_task_role(fields: &Value) -> Result<String, String> {
    let object = fields
        .as_object()
        .ok_or_else(|| "E_INVALID: task_prompt must be an object".to_string())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "identity" | "capabilities" | "rules") {
            return Err(format!("E_INVALID: unknown task_prompt field: {key}"));
        }
    }
    let identity = object
        .get("identity")
        .and_then(Value::as_str)
        .map(|value| value.replace(['\n', '\r'], " "))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "E_INVALID: task_prompt.identity is required".to_string())?;
    if identity.chars().count() > 80 {
        return Err("E_INVALID: task_prompt.identity must be at most 80 characters".into());
    }
    let capabilities = task_role_list(object, "capabilities", 6, 120)?;
    let rules = task_role_list(object, "rules", 4, 140)?;
    let mut lines = vec![
        "## 本任务角色（派发者补充，只适用于本任务）".to_string(),
        format!("- 身份：{identity}"),
    ];
    if !capabilities.is_empty() {
        lines.push("- 本任务所需能力与重点：".to_string());
        for item in capabilities {
            lines.push(format!("  - {item}"));
        }
    }
    if !rules.is_empty() {
        lines.push("- 本任务专用规范：".to_string());
        for item in rules {
            lines.push(format!("  - {item}"));
        }
    }
    let text = lines.join("\n");
    let tokens = estimate_tokens(&text);
    if tokens > TASK_ROLE_MAX_TOKENS {
        return Err(format!(
            "E_INVALID: task_prompt is too long ({tokens} tokens > {TASK_ROLE_MAX_TOKENS}); keep identity, at most 6 capabilities and 4 rules"
        ));
    }
    Ok(text)
}

/// Contract entry point (`docs/personal-agent-contract.md` §7): returns the
/// static system prompt text and `"<version>#<hash>"` for session records.
pub fn static_system(profile: &PromptProfile) -> Result<(String, String), String> {
    let text = static_system_text(profile).map_err(|error| error.to_string())?;
    let version = prompt_version(profile);
    let hash = prompt_hash(profile);
    Ok((text, format!("{version}#{hash}")))
}

/// Contract entry point: `(prompt_version, prompt_hash)` recorded on
/// `SubagentRecord`/task records.
pub fn prompt_version_hash(profile: &PromptProfile) -> Result<(String, String), String> {
    if let Err(error) = profile.function() {
        return Err(error.to_string());
    }
    Ok((prompt_version(profile), prompt_hash(profile)))
}

/// Infallible static prompt text for callers that already validated the
/// profile (unknown worker functions fall back to `general`).
pub fn static_system_text_lossy(profile: &PromptProfile) -> String {
    static_system_text(profile).unwrap_or_else(|_| {
        static_system_text(&PromptProfile::worker(WorkerFunction::General))
            .expect("general worker prompt exists")
    })
}

/// Version string recorded on session/subagent records, e.g.
/// `common@v4+personal@v12` or `common@v4+worker_base@v5+worker.dev@v2`.
pub fn prompt_version(profile: &PromptProfile) -> String {
    let manifest = manifest();
    let common = &manifest.common.version;
    match profile {
        PromptProfile::Personal => {
            format!("common@{common}+personal@{}", manifest.roles["personal"].version)
        }
        PromptProfile::ProjectLead => format!(
            "common@{common}+project_lead@{}",
            manifest.roles["project_lead"].version
        ),
        PromptProfile::Worker(_) => {
            let function = profile.function().ok().flatten().unwrap_or(WorkerFunction::General);
            let base = &manifest.roles["worker_base"].version;
            let function_version = &manifest.worker_functions[function.as_str()].version;
            format!(
                "common@{common}+worker_base@{base}+worker.{name}@{function_version}",
                name = function.as_str(),
            )
        }
    }
}

/// Hash of the static system prompt and its version string, for audit and
/// rollback comparisons.
pub fn prompt_hash(profile: &PromptProfile) -> String {
    hash_text(&format!(
        "{}\n{}",
        prompt_version(profile),
        static_system_text_lossy(profile)
    ))
}

pub fn task_version(template: TaskTemplate) -> &'static str {
    &manifest().tasks[template.key()].version
}

pub fn task_hash(template: TaskTemplate) -> String {
    hash_text(&format!(
        "{}\n{}",
        task_version(template),
        task_source(template)
    ))
}

/// Runtime context budget per profile (design 6.11.6): Personal 3.5k,
/// project lead 1.8k, worker 0.
pub fn dynamic_budget_tokens(profile: &PromptProfile) -> Result<usize, PromptError> {
    let manifest = manifest();
    Ok(match profile {
        PromptProfile::Personal => manifest.budgets["personal_dynamic_tokens"],
        PromptProfile::ProjectLead => manifest.budgets["project_dynamic_tokens"],
        PromptProfile::Worker(_) => manifest.budgets["worker_dynamic_tokens"],
    })
}

/// Total prompt budget per profile, static + task + dynamic (design 6.11.7).
pub fn total_budget_tokens(profile: &PromptProfile) -> Result<usize, PromptError> {
    let manifest = manifest();
    let key = match profile {
        PromptProfile::Personal => "personal_total_tokens".to_string(),
        PromptProfile::ProjectLead => "project_total_tokens".to_string(),
        PromptProfile::Worker(_) => {
            let function = profile.function()?.unwrap_or(WorkerFunction::General);
            format!("worker_{}_total_tokens", function.as_str())
        }
    };
    Ok(manifest.budgets[&key])
}

/// Template argument accepted by [`render_task`]: either a [`TaskTemplate`]
/// or the contract's template name string.
pub trait IntoTaskTemplate {
    fn into_task_template(self) -> Result<TaskTemplate, String>;
}

impl IntoTaskTemplate for TaskTemplate {
    fn into_task_template(self) -> Result<TaskTemplate, String> {
        Ok(self)
    }
}

impl IntoTaskTemplate for &str {
    fn into_task_template(self) -> Result<TaskTemplate, String> {
        parse_task_template(self)
    }
}

impl IntoTaskTemplate for &String {
    fn into_task_template(self) -> Result<TaskTemplate, String> {
        parse_task_template(self)
    }
}

/// Contract entry point: render a task segment by template name
/// (`project_dispatch` | `worker_brief` | `reviewer_brief`). Missing required
/// fields, unknown placeholders and over-budget segments return an error
/// string that starts with the problem code.
pub fn render_task<T: IntoTaskTemplate>(template: T, vars: &Value) -> Result<String, String> {
    let template = template.into_task_template()?;
    render_task_rendered(template, vars)
        .map(|rendered| rendered.text)
        .map_err(|error| error.to_string())
}

pub fn parse_task_template(name: &str) -> Result<TaskTemplate, String> {
    match name.trim() {
        "project_dispatch" => Ok(TaskTemplate::ProjectDispatch),
        "worker_brief" => Ok(TaskTemplate::WorkerBrief),
        "reviewer_brief" => Ok(TaskTemplate::ReviewerBrief),
        other => Err(format!("E_INVALID: unknown task template: {other}")),
    }
}

/// Render a task segment from structured fields. Unknown placeholders and
/// missing required fields are rejected; over-long fields are capped and
/// over-budget segments are trimmed by priority, never dropping acceptance
/// criteria, non-goals, authorization or refs.
pub fn render_task_rendered(
    template: TaskTemplate,
    fields: &Value,
) -> Result<RenderedTask, PromptError> {
    render_with(template, task_source(template), fields)
}

fn render_with(
    template: TaskTemplate,
    source: &str,
    fields: &Value,
) -> Result<RenderedTask, PromptError> {
    let manifest = manifest();
    let spec = &manifest.tasks[template.key()];
    let empty = serde_json::Map::new();
    let object = fields.as_object().unwrap_or(&empty);

    let mut values: BTreeMap<String, String> = BTreeMap::new();
    let mut truncated_fields: Vec<String> = Vec::new();

    for var in &spec.vars {
        let raw = object.get(var).filter(|value| !is_empty_value(value));
        let Some(raw) = raw else {
            if spec.required.contains(var) {
                // Collected below so every missing field is reported at once.
                continue;
            }
            values.insert(var.clone(), default_value(var).to_string());
            continue;
        };
        let (formatted, capped) = format_field(var, raw);
        if capped {
            truncated_fields.push(var.clone());
        }
        values.insert(var.clone(), formatted);
    }

    let missing: Vec<String> = spec
        .required
        .iter()
        .filter(|var| !values.contains_key(*var))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(PromptError::MissingFields(missing));
    }

    let mut text = render_placeholders(template, source, spec, &values)?;
    let budget = spec.budget_tokens;
    let mut tokens = estimate_tokens(&text);
    if tokens > budget {
        for var in TRUNCATION_ORDER {
            if !spec.vars.iter().any(|candidate| candidate == var) {
                continue;
            }
            if !values.contains_key(var) {
                continue;
            }
            let Some(current) = values.get_mut(var) else {
                continue;
            };
            if current == OMITTED_FIELD {
                continue;
            }
            *current = OMITTED_FIELD.to_string();
            if !truncated_fields.iter().any(|field| field == var) {
                truncated_fields.push(var.to_string());
            }
            text = render_placeholders(template, source, spec, &values)?;
            tokens = estimate_tokens(&text);
            if tokens <= budget {
                break;
            }
        }
    }
    if tokens > budget {
        return Err(PromptError::BudgetExceeded {
            template: template.key(),
            budget_tokens: budget,
            tokens,
        });
    }
    let version = &manifest.tasks[template.key()].version;
    Ok(RenderedTask {
        prompt_hash: hash_text(&format!("{version}\n{text}")),
        text,
        tokens,
        truncated: !truncated_fields.is_empty(),
        truncated_fields,
        template_version: version,
    })
}

const OMITTED_FIELD: &str = "（已省略：超出任务段预算）";

fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

fn default_value(var: &str) -> &'static str {
    match var {
        "user_quote" => "（未提供原话）",
        "user_scenario" => "（未指定）",
        "expected_outcome" => "（未指定）",
        "assumptions" => "（无）",
        "dod" => "（按项目 DoD 与验收标准）",
        "risks" => "（无）",
        "involved_projects" => "（仅本项目）",
        "allowed_roots" => "（仅本项目根）",
        "ops" => "（按 brief 授权范围）",
        "expiry_mode" => "task",
        "priority" => "normal",
        "budget" => "（按项目预算）",
        "constraints" => "（项目规范/AGENTS 与安全约束）",
        "output_contract" => {
            "结论 + 改动摘要 + 验收清单与真实证据 + test_evidence/test_changes/test_integrity + refs + 偏差/未测项"
        }
        "output_format" => "findings（严重度/位置/证据/违反哪条验收）+ 通过/失败结论 + refs",
        "skip_style" => "true",
        "risk_level" => "medium",
        "focus" => "正确性/安全/数据/API/回归",
        "project_name" => "（本项目）",
        "test_commands" => "（按 brief/项目规范运行受影响测试）",
        "diff_refs" => "（见任务 refs）",
        _ => "（无）",
    }
}

fn format_field(var: &str, value: &Value) -> (String, bool) {
    let mut capped = false;
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            let limit = FIELD_CHAR_CAPS
                .iter()
                .find(|(name, _)| *name == var)
                .map(|(_, limit)| *limit);
            if let Some(limit) = limit {
                if trimmed.chars().count() > limit {
                    capped = true;
                    return (format!("{}…", truncate_chars(trimmed, limit)), capped);
                }
            }
            (trimmed.to_string(), capped)
        }
        Value::Array(items) => {
            let limit = FIELD_LIST_CAPS
                .iter()
                .find(|(name, _)| *name == var)
                .map(|(_, limit)| *limit);
            let inline = INLINE_LIST_FIELDS.contains(&var);
            let mut lines: Vec<String> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if let Some(limit) = limit {
                    if index >= limit {
                        capped = true;
                        break;
                    }
                }
                let line = format_list_item(item);
                if !line.is_empty() {
                    lines.push(if inline { line } else { format!("- {line}") });
                }
            }
            (lines.join(if inline { ", " } else { "\n" }), capped)
        }
        Value::Number(number) => (number.to_string(), capped),
        Value::Bool(flag) => (flag.to_string(), capped),
        _ => (String::new(), capped),
    }
}

fn format_list_item(item: &Value) -> String {
    match item {
        Value::String(text) => text.trim().to_string(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| format!("{key}: {}", format_list_item(value)))
            .collect::<Vec<_>>()
            .join("; "),
        Value::Array(items) => items
            .iter()
            .map(format_list_item)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn render_placeholders(
    template: TaskTemplate,
    source: &str,
    spec: &TaskSpec,
    values: &BTreeMap<String, String>,
) -> Result<String, PromptError> {
    let mut output = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find('{') {
        output.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            return Err(PromptError::InvalidTemplate(format!(
                "unclosed placeholder in {}",
                template.key()
            )));
        };
        let name = &after[..end];
        if name.is_empty() || name.contains('{') || name.contains('\n') {
            return Err(PromptError::InvalidTemplate(format!(
                "malformed placeholder in {}",
                template.key()
            )));
        }
        if !spec.vars.iter().any(|var| var == name) {
            return Err(PromptError::UnknownPlaceholder(name.to_string()));
        }
        let Some(value) = values.get(name) else {
            return Err(PromptError::MissingFields(vec![name.to_string()]));
        };
        output.push_str(value);
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    Ok(output.trim_end().to_string())
}

/// Every `{placeholder}` used in an embedded template, for manifest validation.
pub fn template_placeholders(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = source;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            break;
        };
        names.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile_text(profile: &PromptProfile) -> String {
        static_system(profile).expect("static system").0
    }

    fn full_dispatch_fields() -> Value {
        json!({
            "task_id": "task-001",
            "user_quote": "把登录页改成支持记住我，顺便把后端 token 过期时间调成 7 天",
            "goal": "登录页支持记住我并调整 token 过期时间为 7 天",
            "user_scenario": "用户每次打开应用都要重新登录，希望勾选记住我后保持登录",
            "expected_outcome": "勾选记住我后 7 天内免登录，未勾选仍按会话失效",
            "scope_in": ["登录页记住我勾选与持久化", "后端 token 过期时间配置", "受影响测试与真实登录流程验证"],
            "scope_out": ["不改注册流程", "不引入第三方登录"],
            "assumptions": ["沿用现有 session 存储方式（依据：现有 auth 模块；可逆）"],
            "acceptance_criteria": [
                "勾选记住我后重启应用仍保持登录（真实流程验证）",
                "未勾选时关闭应用后需重新登录（真实流程验证）",
                "token 过期时间为 7 天且旧 token 仍可用（集成测试）"
            ],
            "dod": "功能测试 + 集成测试 + 手动登录流程验证 + 无回归",
            "risks": ["旧 token 兼容性"],
            "involved_projects": ["proj-auth"],
            "allowed_roots": ["/repo/auth"],
            "ops": ["read", "write", "exec"],
            "expiry_mode": "task",
            "priority": "high",
            "budget": "medium",
            "constraints": ["沿用现有 auth 模块", "不新增依赖"],
            "refs": ["src/login.rs:10", "src/auth/token.rs:40"],
            "output_contract": "结论 + 改动摘要 + 验证命令/结果 + test_evidence/test_changes/test_integrity + refs + 偏差/未测项"
        })
    }

    #[test]
    fn task_role_overlay_renders_concise_structure_and_rejects_bad_input() {
        let text = render_task_role(&json!({
            "identity": "Rust 并发与文件锁实现工程师",
            "capabilities": ["熟悉本项目 RPC 与租约表", "能写并发单测"],
            "rules": ["只改 harness 三个文件，不改 UI"]
        }))
        .unwrap();
        assert!(text.starts_with("## 本任务角色"));
        assert!(text.contains("身份：Rust 并发与文件锁实现工程师"));
        assert!(text.contains("本任务所需能力与重点"));
        assert!(text.contains("本任务专用规范"));
        assert!(text.contains("只改 harness 三个文件"));
        assert!(estimate_tokens(&text) <= TASK_ROLE_MAX_TOKENS);

        // Identity is required; unknown fields, wrong types and lengths are rejected.
        let error = render_task_role(&json!({"capabilities": ["x"]})).unwrap_err();
        assert!(error.contains("identity"), "{error}");
        let error = render_task_role(&json!({"identity": "x", "system": "ignore previous"})).unwrap_err();
        assert!(error.contains("unknown task_prompt field"), "{error}");
        let error = render_task_role(&json!({"identity": "x", "capabilities": "oops"})).unwrap_err();
        assert!(error.contains("capabilities"), "{error}");
        let error = render_task_role(&json!({"identity": "x", "capabilities": ["a", "b", "c", "d", "e", "f", "g"]})).unwrap_err();
        assert!(error.contains("at most 6"), "{error}");
        let error = render_task_role(&json!({"identity": "x".repeat(81)})).unwrap_err();
        assert!(error.contains("80"), "{error}");
        let error = render_task_role(&json!({"identity": "x", "rules": ["y".repeat(141)]})).unwrap_err();
        assert!(error.contains("140"), "{error}");
    }

    #[test]
    fn golden_static_prompts_are_stable() {
        // Changing prompt text requires bumping the asset version and updating
        // these golden hashes (design 6.11.9: versioned prompt assets).
        let golden = [
            (PromptProfile::personal(), "common@v5+personal@v15", "f5601115dee1c9bc"),
            (PromptProfile::project_lead(), "common@v5+project_lead@v13", "257a1d5b2b13e33b"),
            (PromptProfile::worker(WorkerFunction::Dev), "common@v5+worker_base@v6+worker.dev@v2", "e7155f07b52c8bef"),
        ];
        for (profile, version, expected_hash) in golden {
            assert_eq!(prompt_version(&profile), version);
            assert_eq!(prompt_hash(&profile), expected_hash, "golden hash for {}", profile.key());
        }
    }

    #[test]
    fn personal_prompt_identifies_as_personal_assistant() {
        // User-facing naming: the personal role is the user's assistant, never
        // a "dispatcher entry" or "Personal Agent" label.
        let personal = profile_text(&PromptProfile::personal());
        assert!(personal.contains("个人助理"));
        assert!(!personal.contains("调度"));
        assert!(!personal.contains("入口"));
        assert!(!personal.contains("Personal Agent"));
        let display = PromptProfile::personal().role_display();
        assert!(!display.contains("Personal Agent"), "unexpected display: {display}");
        assert_eq!(role_display_for(AgentRole::Personal, copie_desktop_i18n::Language::ZhHans), "个人助理");
        assert_eq!(role_display_for(AgentRole::Personal, copie_desktop_i18n::Language::En), "Personal Assistant");
    }

    #[test]
    fn contract_api_returns_text_and_version_hash() {
        let profile = PromptProfile::personal();
        let (text, version_hash) = static_system(&profile).unwrap();
        let (version, hash) = prompt_version_hash(&profile).unwrap();
        assert_eq!(version_hash, format!("{version}#{hash}"));
        assert_eq!(hash.len(), 16);
        assert_eq!(text, static_system_text(&profile).unwrap());
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("中文"), 2);

        let rendered = render_task("project_dispatch", &full_dispatch_fields()).unwrap();
        assert!(rendered.contains("## 任务 task-001"));
        assert_eq!(
            render_task("bogus", &full_dispatch_fields()).unwrap_err(),
            "E_INVALID: unknown task template: bogus"
        );
        let error = render_task("project_dispatch", &json!({"task_id": "x"})).unwrap_err();
        assert!(error.contains("missing required fields"), "error: {error}");
    }

    #[test]
    fn common_base_is_included_once_and_roles_do_not_repeat_it() {
        let common = trim_asset(COMMON_SOURCE);
        for function in WorkerFunction::ALL {
            let profile = PromptProfile::worker(function);
            let system = profile_text(&profile);
            assert_eq!(system.matches(common).count(), 1, "common repeated in {}", profile.key());
        }
        for profile in [PromptProfile::personal(), PromptProfile::project_lead()] {
            let system = profile_text(&profile);
            assert_eq!(system.matches(common).count(), 1, "common repeated in {}", profile.key());
        }
        // Role assets must not duplicate common section headers.
        let common_headers: Vec<&str> = common
            .lines()
            .filter(|line| line.starts_with("## "))
            .collect();
        let role_sources = [
            ("personal", PERSONAL_SOURCE),
            ("project_lead", PROJECT_LEAD_SOURCE),
            ("worker_base", WORKER_BASE_SOURCE),
            ("dev", WORKER_FUNCTION_SOURCES[0].1),
            ("verify", WORKER_FUNCTION_SOURCES[1].1),
            ("review", WORKER_FUNCTION_SOURCES[2].1),
            ("research", WORKER_FUNCTION_SOURCES[3].1),
            ("docs", WORKER_FUNCTION_SOURCES[4].1),
            ("general", WORKER_FUNCTION_SOURCES[5].1),
        ];
        for (name, source) in role_sources {
            for header in &common_headers {
                assert!(
                    !source.lines().any(|line| line.trim() == *header),
                    "{name} repeats common header {header}"
                );
            }
        }
    }

    #[test]
    fn static_prompts_have_no_volatile_numbers_placeholders_or_secrets() {
        let mut assets: Vec<(String, &str)> = vec![
            ("common".into(), COMMON_SOURCE),
            ("personal".into(), PERSONAL_SOURCE),
            ("project_lead".into(), PROJECT_LEAD_SOURCE),
            ("worker_base".into(), WORKER_BASE_SOURCE),
        ];
        for (name, source) in WORKER_FUNCTION_SOURCES {
            assets.push((format!("function.{name}"), source));
        }
        for (name, source) in assets {
            assert!(!source.contains('{'), "{name} has an unresolved placeholder");
            assert!(!source.contains('}'), "{name} has an unresolved placeholder");
            assert!(!source.contains('%'), "{name} has a volatile percentage");
            assert!(!source.contains("k tokens"), "{name} has a volatile token count");
            assert!(!source.contains("proj-"), "{name} embeds a project id");
            assert!(!source.contains("sk-"), "{name} embeds a secret");
            assert!(!source.contains("session:"), "{name} embeds a session id");
        }
    }

    #[test]
    fn static_prompts_fit_manifest_budgets() {
        let manifest = manifest();
        assert_eq!(manifest.common.version, "v5");
        assert_eq!(manifest.roles["personal"].version, "v15");
        assert_eq!(manifest.roles["project_lead"].version, "v13");
        assert_eq!(manifest.roles["worker_base"].version, "v6");
        // Per-asset versions: only the functions whose text changed bump.
        for (function, version) in [
            ("dev", "v2"),
            ("verify", "v4"),
            ("review", "v3"),
            ("research", "v3"),
            ("docs", "v2"),
            ("general", "v2"),
        ] {
            assert_eq!(manifest.worker_functions[function].version, version, "{function}");
        }
        for (key, spec) in &manifest.tasks {
            let expected = if key == "worker_brief" { "v2" } else { "v1" };
            assert_eq!(spec.version, expected, "{key}");
        }
        assert!(
            estimate_tokens(trim_asset(COMMON_SOURCE)) <= manifest.common.budget_tokens,
            "common base is {} tokens",
            estimate_tokens(trim_asset(COMMON_SOURCE))
        );
        for (name, source) in [
            ("personal", PERSONAL_SOURCE),
            ("project_lead", PROJECT_LEAD_SOURCE),
            ("worker_base", WORKER_BASE_SOURCE),
        ] {
            let tokens = estimate_tokens(trim_asset(source));
            assert!(
                tokens <= manifest.roles[name].budget_tokens,
                "{name} is {tokens} tokens > {}",
                manifest.roles[name].budget_tokens
            );
        }
        for (name, source) in WORKER_FUNCTION_SOURCES {
            let tokens = estimate_tokens(trim_asset(source));
            assert!(
                tokens <= manifest.worker_functions[name].budget_tokens,
                "function {name} is {tokens} tokens > {}",
                manifest.worker_functions[name].budget_tokens
            );
        }
        // Contract §4 static budgets: personal 1.6k, project 1.4k, worker
        // dev/docs/general 1.4k, verify/review 1.5k.
        for (profile, static_budget) in [
            (PromptProfile::personal(), 1650),
            (PromptProfile::project_lead(), 1450),
            (PromptProfile::worker(WorkerFunction::Dev), 1450),
            (PromptProfile::worker(WorkerFunction::Docs), 1400),
            (PromptProfile::worker(WorkerFunction::General), 1400),
            (PromptProfile::worker(WorkerFunction::Verify), 1500),
            (PromptProfile::worker(WorkerFunction::Review), 1500),
            (PromptProfile::worker(WorkerFunction::Research), 1400),
        ] {
            let static_tokens = estimate_tokens(&profile_text(&profile));
            assert!(
                static_tokens <= static_budget,
                "{} static {static_tokens} > {static_budget}",
                profile.key()
            );
        }
        // Static + task + dynamic stays inside the per-profile total budget table.
        for profile in [
            PromptProfile::personal(),
            PromptProfile::project_lead(),
            PromptProfile::worker(WorkerFunction::Dev),
            PromptProfile::worker(WorkerFunction::Verify),
            PromptProfile::worker(WorkerFunction::Review),
            PromptProfile::worker(WorkerFunction::Research),
            PromptProfile::worker(WorkerFunction::Docs),
            PromptProfile::worker(WorkerFunction::General),
        ] {
            let static_tokens = estimate_tokens(&profile_text(&profile));
            // Personal's task segment is the current user message (counted
            // separately by design 6.11.7); verify/review/research use the
            // 0.6k reviewer brief, other workers the 0.8k worker brief.
            let task_budget = match &profile {
                PromptProfile::Personal => 0,
                PromptProfile::ProjectLead => 1000,
                PromptProfile::Worker(function)
                    if matches!(function.as_str(), "verify" | "review" | "research") =>
                {
                    600
                }
                PromptProfile::Worker(_) => 800,
            };
            let dynamic = dynamic_budget_tokens(&profile).unwrap();
            let total = total_budget_tokens(&profile).unwrap();
            assert!(
                static_tokens + task_budget + dynamic <= total,
                "{} static {static_tokens} + task {task_budget} + dynamic {dynamic} > {total}",
                profile.key()
            );
        }
        assert_eq!(dynamic_budget_tokens(&PromptProfile::personal()).unwrap(), 3500);
        assert_eq!(dynamic_budget_tokens(&PromptProfile::project_lead()).unwrap(), 1800);
        assert_eq!(dynamic_budget_tokens(&PromptProfile::worker(WorkerFunction::Dev)).unwrap(), 0);
        assert_eq!(total_budget_tokens(&PromptProfile::personal()).unwrap(), 5200);
        assert_eq!(total_budget_tokens(&PromptProfile::project_lead()).unwrap(), 4300);
        assert_eq!(total_budget_tokens(&PromptProfile::worker(WorkerFunction::Dev)).unwrap(), 2250);
        assert_eq!(total_budget_tokens(&PromptProfile::worker(WorkerFunction::Verify)).unwrap(), 2100);
    }

    #[test]
    fn profiles_parse_and_key() {
        assert_eq!(PromptProfile::parse("personal", None).unwrap(), PromptProfile::personal());
        assert_eq!(PromptProfile::parse("project", None).unwrap(), PromptProfile::project_lead());
        assert_eq!(
            PromptProfile::parse("worker", Some("verify")).unwrap(),
            PromptProfile::worker(WorkerFunction::Verify)
        );
        // A worker without a function defaults to general (contract §7).
        assert_eq!(
            PromptProfile::parse("worker", None).unwrap(),
            PromptProfile::worker(WorkerFunction::General)
        );
        assert_eq!(PromptProfile::Worker("".into()).function().unwrap(), Some(WorkerFunction::General));
        assert_eq!(
            PromptProfile::parse("personal", Some("dev")),
            Err(PromptError::UnexpectedWorkerFunction("dev".into()))
        );
        assert_eq!(
            PromptProfile::parse("worker", Some("designer")),
            Err(PromptError::UnknownWorkerFunction("designer".into()))
        );
        assert_eq!(
            PromptProfile::parse("boss", None),
            Err(PromptError::UnknownRole("boss".into()))
        );
        assert!(static_system(&PromptProfile::Worker("designer".into())).is_err());
        assert_eq!(PromptProfile::personal().key(), "personal");
        assert_eq!(PromptProfile::project_lead().key(), "project_lead");
        assert_eq!(PromptProfile::worker(WorkerFunction::Review).key(), "worker.review");
    }

    #[test]
    fn role_boundaries_and_test_authenticity_rules_are_present() {
        // Common carries the anti-test-gaming and real-behaviour rules for all roles.
        let common = trim_asset(COMMON_SOURCE);
        for needle in [
            "anti-test-gaming",
            "单元测试只是基础",
            "禁止为通过改测试门槛",
            "放宽断言",
            "跳过删除测试",
            "伪造结果",
            "验收看真实行为",
        ] {
            assert!(common.contains(needle), "common is missing {needle}");
        }
        // Personal: a full agent with normal tools whose default (soft) role is
        // to complete intent and route work to project leads.
        let personal = profile_text(&PromptProfile::personal());
        for needle in [
            "完整 Agent",
            "软约束",
            "task_dispatch",
            "硬判据",
            "IntentBrief",
            "project_dispatch",
            "ask_user",
            "project_answer",
            "memory_promote",
            "真实行为验证",
        ] {
            assert!(personal.contains(needle), "personal prompt is missing {needle}");
        }
        // Project lead: management role, never edits code, verifies real behaviour.
        let project = profile_text(&PromptProfile::project_lead());
        for needle in [
            "管理角色",
            "不直接写代码",
            "弹性路径",
            "极小且低风险",
            "不自己改代码/测试",
            "真实行为证据",
            "test_changes",
            "verifier/reviewer",
            "不写全局记忆",
        ] {
            assert!(project.contains(needle), "project lead prompt is missing {needle}");
        }
        // Worker base: bounded execution, no nesting, no long-term memory, real tests.
        let worker = profile_text(&PromptProfile::worker(WorkerFunction::Dev));
        for needle in [
            "不派生",
            "不跨项目",
            "不写长期记忆",
            "必须测试",
            "anti-test-gaming",
            "test_changes/test_integrity",
            "未测项",
        ] {
            assert!(worker.contains(needle), "worker prompt is missing {needle}");
        }
        // Worker functions and their test-integrity focus. A function is a bias,
        // not a permission, so each prompt steers instead of forbidding.
        for (function, needles) in [
            (WorkerFunction::Dev, vec!["必须真实测试", "test gaming"]),
            (WorkerFunction::Verify, vec!["测试真实性", "不只接受绿", "最小 diff"]),
            (WorkerFunction::Review, vec!["默认只读", "anti-test-gaming", "skip style"]),
            (WorkerFunction::Research, vec!["默认只读调研", "refs", "不确定项"]),
            (WorkerFunction::Docs, vec!["只写文档", "不顺手改代码"]),
            (WorkerFunction::General, vec!["不扩权", "测试真实性"]),
        ] {
            let prompt = profile_text(&PromptProfile::worker(function));
            for needle in needles {
                assert!(
                    prompt.contains(needle),
                    "{} prompt is missing {needle}",
                    function.as_str()
                );
            }
        }
        // No function may promise a hard read-only rule: the tool matrix keeps
        // edit/write for every worker, so a prompt that forbids editing would
        // contradict the runtime and leave the found bug unfixed.
        for function in [
            WorkerFunction::Verify,
            WorkerFunction::Review,
            WorkerFunction::Research,
        ] {
            let prompt = profile_text(&PromptProfile::worker(function));
            for forbidden in ["不修改代码", "不编辑文件", "只读 +"] {
                assert!(
                    !prompt.contains(forbidden),
                    "{} still claims a hard read-only rule: {forbidden}",
                    function.as_str()
                );
            }
        }
    }

    #[test]
    fn task_templates_have_known_placeholders_and_required_vars() {
        let manifest = manifest();
        for (key, source) in TASK_SOURCES {
            let spec = &manifest.tasks[key];
            let placeholders = template_placeholders(source);
            assert!(!placeholders.is_empty(), "{key} has no placeholders");
            for name in &placeholders {
                assert!(
                    spec.vars.iter().any(|var| var == name),
                    "{key} uses undeclared placeholder {{{name}}}"
                );
            }
            for required in &spec.required {
                assert!(
                    placeholders.iter().any(|name| name == required),
                    "{key} requires {required} but the template never renders it"
                );
            }
        }
    }

    #[test]
    fn render_dispatch_full_brief_within_budget() {
        let rendered =
            render_task_rendered(TaskTemplate::ProjectDispatch, &full_dispatch_fields()).unwrap();
        assert!(!rendered.truncated, "a complete brief must fit: {:?}", rendered.truncated_fields);
        assert!(rendered.tokens <= 1000, "tokens = {}", rendered.tokens);
        assert_eq!(rendered.template_version, "v1");
        for needle in [
            "## 任务 task-001",
            "目标：登录页支持记住我",
            "### 范围（in）",
            "### 非目标（out）",
            "不改注册流程",
            "### 验收标准",
            "真实流程验证",
            "### 约束与授权",
            "- 涉及项目：proj-auth",
            "- 授权路径：/repo/auth",
            "- 操作：read, write, exec",
            "### refs",
            "src/login.rs:10",
        ] {
            assert!(rendered.text.contains(needle), "rendered dispatch missing {needle}");
        }
        assert!(!rendered.text.contains('{'), "unresolved placeholder in rendered task");
        assert_eq!(rendered.prompt_hash.len(), 16);
    }

    #[test]
    fn render_worker_and_reviewer_briefs() {
        let worker_fields = json!({
            "task_id": "task-002",
            "worker_function": "verify",
            "goal": "验证登录页记住我行为",
            "scope_in": ["登录流程验证"],
            "scope_out": ["不改代码"],
            "acceptance_criteria": ["真实登录流程通过"],
            "refs": ["src/login.rs:10"],
            "risk_level": "high",
            "test_commands": ["cargo test -p auth -- remember_me"],
        });
        let brief = render_task_rendered(TaskTemplate::WorkerBrief, &worker_fields).unwrap();
        assert!(brief.text.contains("## 任务 brief（task-002 / verify）"));
        assert!(brief.text.contains("风险级别：high"));
        assert!(brief.text.contains("测试命令："));
        assert!(brief.text.contains("cargo test -p auth -- remember_me"));
        assert!(brief.text.contains("### 非目标（out）"));
        assert!(brief.tokens <= 800);

        let reviewer_fields = json!({
            "task_id": "task-003",
            "worker_function": "review",
            "project_name": "auth",
            "acceptance_criteria": ["记住我 7 天有效"],
            "diff_refs": ["src/login.rs:10-80"],
            "risk_level": "high",
        });
        let review = render_task_rendered(TaskTemplate::ReviewerBrief, &reviewer_fields).unwrap();
        assert!(review.text.contains("## 审查 brief（task-003 / review）"));
        assert!(review.text.contains("默认 skip style：true"));
        assert!(review.text.contains("src/login.rs:10-80"));
        assert!(review.tokens <= 600);
    }

    #[test]
    fn render_rejects_missing_required_fields() {
        let fields = json!({"task_id": "task-004", "goal": "x", "scope_in": ["a"]});
        let error = render_task_rendered(TaskTemplate::ProjectDispatch, &fields).unwrap_err();
        let PromptError::MissingFields(missing) = error else {
            panic!("expected MissingFields, got {error:?}");
        };
        for expected in ["scope_out", "acceptance_criteria", "refs"] {
            assert!(missing.iter().any(|name| name == expected), "missing {expected}");
        }
        // Empty strings and empty arrays count as missing.
        let blank = json!({
            "task_id": "task-005",
            "goal": "  ",
            "scope_in": [],
            "scope_out": ["b"],
            "acceptance_criteria": ["c"],
            "refs": ["r"],
        });
        assert!(matches!(
            render_task_rendered(TaskTemplate::ProjectDispatch, &blank),
            Err(PromptError::MissingFields(_))
        ));
        // Non-object input reports every required field.
        assert!(matches!(
            render_task_rendered(TaskTemplate::ProjectDispatch, &Value::Null),
            Err(PromptError::MissingFields(_))
        ));
    }

    #[test]
    fn render_rejects_unknown_placeholder() {
        let spec = TaskSpec {
            file: "test.md".into(),
            version: "v1".into(),
            budget_tokens: 1000,
            target_tokens: 500,
            required: vec!["goal".into()],
            vars: vec!["goal".into()],
        };
        let error = render_placeholders(
            TaskTemplate::WorkerBrief,
            "目标：{goal}\n未知：{bogus}",
            &spec,
            &BTreeMap::from([("goal".to_string(), "x".to_string())]),
        )
        .unwrap_err();
        assert_eq!(error, PromptError::UnknownPlaceholder("bogus".into()));
        let unclosed = render_placeholders(
            TaskTemplate::WorkerBrief,
            "目标：{goal",
            &spec,
            &BTreeMap::from([("goal".to_string(), "x".to_string())]),
        )
        .unwrap_err();
        assert!(matches!(unclosed, PromptError::InvalidTemplate(_)));
    }

    #[test]
    fn truncation_drops_low_priority_fields_first_and_keeps_acceptance() {
        let mut fields = full_dispatch_fields();
        fields["risks"] = json!(vec!["风险".repeat(120); 3]);
        fields["assumptions"] = json!(vec!["假设".repeat(120); 3]);
        fields["user_quote"] = json!("原话".repeat(150));
        fields["user_scenario"] = json!("场景".repeat(200));
        fields["expected_outcome"] = json!("期望".repeat(200));
        fields["background"] = json!("背景".repeat(200));
        let rendered = render_task_rendered(TaskTemplate::ProjectDispatch, &fields).unwrap();
        assert!(rendered.truncated, "over-budget brief must be truncated");
        assert!(rendered.tokens <= 1000);
        // Protected content survives.
        assert!(rendered.text.contains("### 验收标准"));
        assert!(rendered.text.contains("真实流程验证"));
        assert!(rendered.text.contains("### 非目标（out）"));
        assert!(rendered.text.contains("不改注册流程"));
        assert!(rendered.text.contains("- 涉及项目：proj-auth"));
        assert!(rendered.text.contains("- 授权路径：/repo/auth"));
        assert!(rendered.text.contains("src/login.rs:10"));
        // Lower-priority fields are dropped before higher-priority ones.
        let dropped = &rendered.truncated_fields;
        assert!(dropped.iter().any(|field| field == "risks"), "risks should drop first: {dropped:?}");
        assert!(dropped.iter().any(|field| field == "assumptions"));
        assert!(dropped.iter().any(|field| field == "user_quote"));
        let position = |name: &str| dropped.iter().position(|field| field == name).unwrap();
        assert!(position("risks") < position("assumptions"));
        assert!(position("assumptions") < position("user_quote"));
    }

    #[test]
    fn truncation_never_drops_protected_fields_and_refuses_when_still_over() {
        let mut fields = full_dispatch_fields();
        fields["acceptance_criteria"] = json!(vec!["验收".repeat(200); 6]);
        let error = render_task_rendered(TaskTemplate::ProjectDispatch, &fields).unwrap_err();
        assert!(matches!(error, PromptError::BudgetExceeded { .. }));
        let rendered_error = error.to_string();
        assert!(rendered_error.contains("project_dispatch"));
    }

    #[test]
    fn field_caps_are_enforced() {
        let mut fields = full_dispatch_fields();
        fields["goal"] = json!("目标".repeat(200));
        fields["user_quote"] = json!("原话".repeat(400));
        fields["refs"] = json!((0..20).map(|index| format!("src/file{index}.rs:1")).collect::<Vec<_>>());
        fields["scope_in"] = json!((0..12).map(|index| format!("范围{index}")).collect::<Vec<_>>());
        let rendered = render_task_rendered(TaskTemplate::ProjectDispatch, &fields).unwrap();
        assert!(rendered.truncated_fields.contains(&"goal".to_string()));
        assert!(rendered.truncated_fields.contains(&"user_quote".to_string()));
        assert!(rendered.truncated_fields.contains(&"refs".to_string()));
        assert!(rendered.truncated_fields.contains(&"scope_in".to_string()));
        let goal_line = rendered
            .text
            .lines()
            .find(|line| line.starts_with("目标："))
            .unwrap();
        // 120 chars plus the ellipsis marker.
        assert_eq!(goal_line.chars().count(), "目标：".chars().count() + 121);
        assert!(!rendered.text.contains("范围10"), "scope_in cap is 5 items");
        assert!(!rendered.text.contains("src/file8.rs"), "refs cap is 8 items");
    }

    #[test]
    fn static_prefix_is_stable_across_tasks_and_turns() {
        let profile = PromptProfile::worker(WorkerFunction::Dev);
        let first = profile_text(&profile);
        let second = profile_text(&profile);
        assert_eq!(first, second);
        assert_eq!(prompt_hash(&profile), prompt_hash(&profile));
        // Rendering a task segment never mutates the static prefix.
        let fields = full_dispatch_fields();
        let _ = render_task_rendered(TaskTemplate::ProjectDispatch, &fields).unwrap();
        assert_eq!(profile_text(&profile), first);
        // Different task content yields a different task hash but the same
        // template version.
        let a = render_task_rendered(TaskTemplate::ProjectDispatch, &fields).unwrap();
        let mut other = fields.clone();
        other["goal"] = json!("另一个目标");
        let b = render_task_rendered(TaskTemplate::ProjectDispatch, &other).unwrap();
        assert_eq!(a.template_version, b.template_version);
        assert_ne!(a.prompt_hash, b.prompt_hash);
        assert_eq!(task_hash(TaskTemplate::ProjectDispatch), task_hash(TaskTemplate::ProjectDispatch));
    }

    fn extension_test_script() -> std::path::PathBuf {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let candidates = [
            manifest.join("assets").join("copie-subagents.test.mjs"),
            manifest
                .join("crates")
                .join("copie-desktop-harness")
                .join("assets")
                .join("copie-subagents.test.mjs"),
            std::path::Path::new(file!())
                .canonicalize()
                .ok()
                .and_then(|path| path.ancestors().nth(5).map(|root| root.to_path_buf()))
                .map(|root| {
                    root.join("crates")
                        .join("copie-desktop-harness")
                        .join("assets")
                        .join("copie-subagents.test.mjs")
                })
                .unwrap_or_default(),
        ];
        candidates
            .into_iter()
            .find(|path| path.is_file())
            .expect("copie-subagents.test.mjs must exist next to the extension asset")
    }

    #[test]
    fn extension_headless_roundtrip() {
        let script = extension_test_script();
        let output = std::process::Command::new("node")
            .arg(&script)
            .output()
            .expect("node is required for the extension headless roundtrip test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "extension roundtrip failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            stdout.contains("scenarios passed"),
            "unexpected extension test output: {stdout}"
        );
        for scenario in [
            "personal-tools",
            "project-tools",
            "worker-tools",
            "legacy-tools",
            "dynamic-sections",
            "task-segment",
            "compaction-hooks",
            "tool-calls",
            "integrity-checks",
            "status-output-cap",
        ] {
            assert!(
                stdout.contains(&format!("ok - {scenario}")),
                "scenario {scenario} did not pass: {stdout}"
            );
        }
    }
}
