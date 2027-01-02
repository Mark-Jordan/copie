//! Pi provider and model settings stored in copie's own agent directory.
//!
//! The desktop reads and writes the same file names Pi itself uses, but inside
//! `<state-dir>/agent` so the stock pi CLI's files are never shared:
//! `models.json` defines custom providers and model overrides, `auth.json`
//! stores API keys and OAuth credentials, and `copie-providers.json` keeps the
//! desktop's enable/disable choices. No secret is ever returned to the UI;
//! views expose only whether a credential exists and where it came from.

use copie_desktop_i18n::{tr, tr_fmt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Curated preset providers: common services that need a dedicated endpoint,
/// auth flow, or model list. Other OpenAI/Anthropic-compatible APIs belong in
/// Settings > Providers > Add custom provider instead of the preset catalog.
const CATALOG_JSON: &str = include_str!("../assets/provider-catalog.json");
const PREFERENCES_FILE: &str = "copie-providers.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ERROR_BODY: usize = 300;

const POPULAR_PROVIDERS: &[&str] = &[
    "openai",
    "openai-codex",
    "anthropic",
    "google",
    "github-copilot",
    "deepseek",
    "openrouter",
    "xai",
    "groq",
    "mistral",
    "moonshotai",
    "kimi-coding",
    "zai",
    "minimax",
];

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Deserialize)]
struct CatalogFile {
    #[serde(default)]
    providers: Vec<CatalogProvider>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogProvider {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api: String,
    #[serde(default)]
    pub chat_apis: Vec<String>,
    #[serde(default)]
    pub env_vars: Vec<String>,
    #[serde(default)]
    pub docs_url: Option<String>,
    #[serde(default)]
    pub default_model_id: Option<String>,
    #[serde(default)]
    pub auth: CatalogAuth,
    #[serde(default)]
    pub models: Vec<CatalogModel>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogAuth {
    #[serde(default)]
    pub api_key_name: Option<String>,
    #[serde(default)]
    pub oauth_name: Option<String>,
    #[serde(default)]
    pub oauth_login_label: Option<String>,
    #[serde(default)]
    pub oauth_subscription: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub api: String,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default)]
    pub vision: bool,
}

/// The built-in provider catalog generated from the installed pi runtime.
pub fn catalog() -> &'static [CatalogProvider] {
    static CATALOG: OnceLock<Vec<CatalogProvider>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str::<CatalogFile>(CATALOG_JSON)
            .map(|file| file.providers)
            .unwrap_or_default()
    })
}

pub fn catalog_provider(id: &str) -> Option<&'static CatalogProvider> {
    catalog().iter().find(|provider| provider.id == id)
}

/// copie's own pi agent directory (`<state-dir>/agent`), honoring
/// `COPIE_AGENT_DIR` for isolated runs. The harness passes it to pi as
/// `PI_CODING_AGENT_DIR` when spawning, so the stock `~/.pi/agent` is never
/// read or written.
pub fn agent_dir() -> PathBuf {
    agent_dir_from(
        std::env::var_os("COPIE_AGENT_DIR"),
        crate::platform_dirs::state_dir(),
    )
}

fn agent_dir_from(
    override_dir: Option<std::ffi::OsString>,
    state_dir: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = override_dir.filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    state_dir
        .unwrap_or_else(|| PathBuf::from(".copie"))
        .join("agent")
}

/// The stock pi CLI agent directory, read only to seed copie's own copy once.
fn legacy_pi_agent_dir() -> Option<PathBuf> {
    crate::platform_dirs::home_dir().map(|home| home.join(".pi").join("agent"))
}

const SEED_FILES: &[&str] = &[
    "auth.json",
    "models.json",
    "settings.json",
    "mcp.json",
    "trust.json",
    PREFERENCES_FILE,
];

const MODELS_SYNC_MARKER: &str = ".pi-models-sync";

/// Create copie's agent directory, copying the stock pi config once when the
/// directory does not exist yet. Sessions are never copied, and `sessionDir`
/// is dropped from the copied settings so sessions cannot point back at pi's
/// directory. Existing files are never overwritten by seeding; on every launch
/// `~/.pi/agent/models.json` is synced again only when its content changed.
pub fn ensure_agent_dir() {
    static DONE: Mutex<bool> = Mutex::new(false);
    let mut done = DONE.lock().unwrap_or_else(|error| error.into_inner());
    if *done {
        return;
    }
    *done = true;
    let target = agent_dir();
    if let Some(legacy) = legacy_pi_agent_dir() {
        seed_agent_dir(&target, &legacy);
        sync_legacy_models(&target, &legacy);
    }
}

/// Copy `~/.pi/agent/models.json` over copie's copy when the source content
/// differs from the last synced content, so local desktop edits survive
/// restarts until the pi file actually changes.
fn sync_legacy_models(target: &Path, legacy: &Path) {
    if legacy == target {
        return;
    }
    let Ok(bytes) = fs::read(legacy.join("models.json")) else {
        return;
    };
    let marker = target.join(MODELS_SYNC_MARKER);
    if fs::read(&marker).ok().as_deref() == Some(bytes.as_slice()) {
        return;
    }
    if fs::create_dir_all(target).is_err() {
        return;
    }
    if write_seed_file(&target.join("models.json"), &bytes) {
        write_seed_file(&marker, &bytes);
    }
}

fn seed_agent_dir(target: &Path, legacy: &Path) {
    if target.exists() || !legacy.is_dir() || legacy == target {
        return;
    }
    if fs::create_dir_all(target).is_err() {
        return;
    }
    for name in SEED_FILES {
        let source = legacy.join(name);
        let destination = target.join(name);
        if !source.is_file() || destination.exists() {
            continue;
        }
        let Ok(bytes) = fs::read(&source) else {
            continue;
        };
        if *name == "settings.json" {
            let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            if let Some(object) = value.as_object_mut() {
                object.remove("sessionDir");
            }
            let Ok(bytes) = serde_json::to_vec_pretty(&value) else {
                continue;
            };
            write_seed_file(&destination, &bytes);
        } else {
            write_seed_file(&destination, &bytes);
        }
    }
    copy_dir(&legacy.join("extensions"), &target.join("extensions"));
}

/// Write through a temporary sibling so an interrupted seed never leaves a
/// half-written config file behind.
fn write_seed_file(destination: &Path, bytes: &[u8]) -> bool {
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("seed");
    let temporary = destination.with_file_name(format!("{name}.seed"));
    fs::write(&temporary, bytes).is_ok() && fs::rename(&temporary, destination).is_ok()
}

fn copy_dir(source: &Path, destination: &Path) {
    if !source.is_dir() || fs::create_dir_all(destination).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(source) else {
        return;
    };
    for entry in entries.flatten() {
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to);
        } else if !to.exists()
            && let Ok(bytes) = fs::read(&from)
        {
            write_seed_file(&to, &bytes);
        }
    }
}

pub fn models_path_at(dir: &Path) -> PathBuf {
    dir.join("models.json")
}

pub fn auth_path_at(dir: &Path) -> PathBuf {
    dir.join("auth.json")
}

pub fn preferences_path_at(dir: &Path) -> PathBuf {
    dir.join(PREFERENCES_FILE)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeySource {
    #[default]
    None,
    Stored,
    Config,
    Env,
    OAuth,
}

#[derive(Clone, Debug, Default)]
pub struct ProviderSettings {
    pub providers: Vec<ProviderView>,
    pub error: Option<String>,
    pub models_path: String,
    pub auth_path: String,
}

#[derive(Clone, Debug)]
pub struct ProviderView {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub default_base_url: String,
    pub api: String,
    pub default_api: String,
    pub chat_apis: Vec<String>,
    pub env_vars: Vec<String>,
    pub docs_url: Option<String>,
    pub default_model_id: Option<String>,
    pub api_key_label: String,
    pub oauth_name: Option<String>,
    pub oauth_login_label: Option<String>,
    pub oauth_available: bool,
    pub oauth_configured: bool,
    pub builtin: bool,
    pub custom: bool,
    pub enabled: bool,
    pub configured: bool,
    pub has_saved_key: bool,
    pub key_source: KeySource,
    pub key_source_detail: Option<String>,
    pub models: Vec<ProviderModelView>,
}

#[derive(Clone, Debug)]
pub struct ProviderModelView {
    pub id: String,
    pub name: String,
    pub api: String,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    pub reasoning: bool,
    pub vision: bool,
    pub custom: bool,
    pub modified: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Preferences {
    #[serde(default)]
    providers: HashMap<String, ProviderPreference>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProviderPreference {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    models: HashMap<String, bool>,
}

impl Default for ProviderPreference {
    fn default() -> Self {
        Self {
            enabled: true,
            models: HashMap::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Model visibility filter for the Pi worker. Providers and models are
/// enabled by default; only explicit desktop preferences hide them.
#[derive(Clone, Debug, Default)]
pub struct ProviderFilter {
    preferences: HashMap<String, ProviderPreference>,
}

impl ProviderFilter {
    pub fn load() -> Self {
        Self::load_at(&agent_dir())
    }

    pub fn load_at(dir: &Path) -> Self {
        let (preferences, _) = read_preferences_at(dir);
        Self { preferences }
    }

    pub fn allows(&self, provider: &str, model: &str) -> bool {
        let Some(preference) = self.preferences.get(provider) else {
            return true;
        };
        preference.enabled && preference.models.get(model).copied().unwrap_or(true)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ApiKeyChange {
    #[default]
    Keep,
    Set(String),
    Clear,
}

#[derive(Clone, Debug, Default)]
pub struct ProviderUpdate {
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub api: Option<String>,
    pub api_key: ApiKeyChange,
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct NewProvider {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api: String,
    pub api_key: Option<String>,
    pub models: Vec<FetchedModel>,
    pub enabled: bool,
}

/// Result of a live connection test against a provider configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionTest {
    pub model: String,
    pub latency_ms: u64,
}

#[derive(Clone, Debug)]
pub struct NewModel {
    pub id: String,
    pub name: String,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    pub reasoning: bool,
    pub vision: bool,
    pub api: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedModel {
    pub id: String,
    pub name: String,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    pub reasoning: bool,
    pub vision: bool,
}

pub fn load() -> ProviderSettings {
    load_at(&agent_dir())
}

pub fn load_at(dir: &Path) -> ProviderSettings {
    let mut error = None;
    let models = match read_json_object(&models_path_at(dir)) {
        Ok(value) => value,
        Err(message) => {
            error = Some(message);
            Map::new()
        }
    };
    let auth = match read_json_object(&auth_path_at(dir)) {
        Ok(value) => value,
        Err(message) => {
            if error.is_none() {
                error = Some(message);
            }
            Map::new()
        }
    };
    let (preferences, preference_error) = read_preferences_at(dir);
    if error.is_none() {
        error = preference_error;
    }

    let models_providers = models
        .get("providers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let auth_entries = auth_entries_map(&auth);

    let mut providers = Vec::new();
    let mut known = HashSet::new();
    for provider in catalog() {
        known.insert(provider.id.clone());
        providers.push(build_builtin_view(
            provider,
            models_providers.get(&provider.id),
            &auth_entries,
            &preferences,
        ));
    }
    for (id, config) in &models_providers {
        if known.contains(id) {
            continue;
        }
        known.insert(id.clone());
        providers.push(build_custom_view(
            id,
            config,
            &auth_entries,
            &preferences,
        ));
    }
    for (id, credential) in &auth_entries {
        if known.contains(id) {
            continue;
        }
        known.insert(id.clone());
        providers.push(build_external_view(id, credential, &preferences));
    }
    sort_providers(&mut providers);

    ProviderSettings {
        providers,
        error,
        models_path: models_path_at(dir).display().to_string(),
        auth_path: auth_path_at(dir).display().to_string(),
    }
}

fn sort_providers(providers: &mut [ProviderView]) {
    providers.sort_by(|left, right| {
        let left_group = provider_group(left);
        let right_group = provider_group(right);
        left_group
            .cmp(&right_group)
            .then_with(|| provider_rank(&left.id).cmp(&provider_rank(&right.id)))
            .then_with(|| {
                left.name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase())
            })
            .then_with(|| left.id.cmp(&right.id))
    });
}

fn provider_group(provider: &ProviderView) -> u8 {
    match (provider.custom, provider.configured) {
        (true, true) => 0,
        (false, true) => 1,
        (true, false) => 2,
        (false, false) => 3,
    }
}

fn provider_rank(id: &str) -> usize {
    POPULAR_PROVIDERS
        .iter()
        .position(|candidate| *candidate == id)
        .unwrap_or(usize::MAX)
}

fn build_builtin_view(
    catalog: &CatalogProvider,
    config: Option<&Value>,
    auth_entries: &Map<String, Value>,
    preferences: &HashMap<String, ProviderPreference>,
) -> ProviderView {
    let config = config.and_then(Value::as_object);
    let base_url = config
        .and_then(|value| value.get("baseUrl"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| catalog.base_url.clone());
    let api = config
        .and_then(|value| value.get("api"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| catalog.api.clone());
    let name = config
        .and_then(|value| value.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| catalog.name.clone());
    let credential = auth_entries.get(&catalog.id);
    let models = configured_models(&catalog.models, config, preferences.get(&catalog.id));
    let key = key_state(
        credential,
        config
            .and_then(|value| value.get("apiKey"))
            .and_then(Value::as_str),
        &catalog.env_vars,
    );
    let oauth_configured = credential.is_some_and(auth_is_oauth);
    ProviderView {
        id: catalog.id.clone(),
        name,
        base_url,
        default_base_url: catalog.base_url.clone(),
        api: api.clone(),
        default_api: catalog.api.clone(),
        chat_apis: if catalog.chat_apis.is_empty() && !api.is_empty() {
            vec![api]
        } else {
            catalog.chat_apis.clone()
        },
        env_vars: catalog.env_vars.clone(),
        docs_url: catalog.docs_url.clone(),
        default_model_id: catalog.default_model_id.clone(),
        api_key_label: catalog
            .auth
            .api_key_name
            .clone()
            .unwrap_or_else(|| tr("API key").to_owned()),
        oauth_name: catalog.auth.oauth_name.clone(),
        oauth_login_label: catalog.auth.oauth_login_label.clone(),
        oauth_available: catalog.auth.oauth_name.is_some(),
        oauth_configured,
        builtin: true,
        custom: false,
        enabled: preference_enabled(preferences.get(&catalog.id)),
        configured: key.configured || oauth_configured,
        has_saved_key: key.has_saved_key,
        key_source: key.source,
        key_source_detail: key.detail,
        models,
    }
}

fn build_custom_view(
    id: &str,
    config: &Value,
    auth_entries: &Map<String, Value>,
    preferences: &HashMap<String, ProviderPreference>,
) -> ProviderView {
    let config = config.as_object();
    let base_url = config
        .and_then(|value| value.get("baseUrl"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let api = config
        .and_then(|value| value.get("api"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("openai-completions")
        .to_owned();
    let name = config
        .and_then(|value| value.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| id.to_owned());
    let credential = auth_entries.get(id);
    let models = custom_models(config, preferences.get(id));
    let key = key_state(
        credential,
        config
            .and_then(|value| value.get("apiKey"))
            .and_then(Value::as_str),
        &[],
    );
    let oauth_configured = credential.is_some_and(auth_is_oauth);
    let oauth_available = config.is_some_and(|value| value.get("oauth").is_some());
    // Local OpenAI-compatible endpoints often need no key; an endpoint plus at
    // least one model is already a usable custom provider.
    let configured = key.configured
        || oauth_configured
        || (!base_url.trim().is_empty() && !models.is_empty());
    ProviderView {
        id: id.to_owned(),
        name,
        base_url,
        default_base_url: String::new(),
        api: api.clone(),
        default_api: "openai-completions".to_owned(),
        chat_apis: vec![api],
        env_vars: Vec::new(),
        docs_url: None,
        default_model_id: None,
        api_key_label: tr("API key").to_owned(),
        oauth_name: oauth_available.then(|| tr("OAuth").to_owned()),
        oauth_login_label: None,
        oauth_available,
        oauth_configured,
        builtin: false,
        custom: true,
        enabled: preference_enabled(preferences.get(id)),
        configured,
        has_saved_key: key.has_saved_key,
        key_source: key.source,
        key_source_detail: key.detail,
        models,
    }
}

fn build_external_view(
    id: &str,
    credential: &Value,
    preferences: &HashMap<String, ProviderPreference>,
) -> ProviderView {
    let key = key_state(Some(credential), None, &[]);
    let oauth_configured = auth_is_oauth(credential);
    ProviderView {
        id: id.to_owned(),
        name: id.to_owned(),
        base_url: String::new(),
        default_base_url: String::new(),
        api: String::new(),
        default_api: String::new(),
        chat_apis: Vec::new(),
        env_vars: Vec::new(),
        docs_url: None,
        default_model_id: None,
        api_key_label: tr("API key").to_owned(),
        oauth_name: oauth_configured.then(|| tr("OAuth").to_owned()),
        oauth_login_label: None,
        oauth_available: oauth_configured,
        oauth_configured,
        builtin: false,
        custom: false,
        enabled: preference_enabled(preferences.get(id)),
        configured: key.configured || oauth_configured,
        has_saved_key: key.has_saved_key,
        key_source: key.source,
        key_source_detail: key.detail,
        models: Vec::new(),
    }
}

fn preference_enabled(preference: Option<&ProviderPreference>) -> bool {
    preference.map(|value| value.enabled).unwrap_or(true)
}

struct KeyState {
    configured: bool,
    has_saved_key: bool,
    source: KeySource,
    detail: Option<String>,
}

fn key_state(
    credential: Option<&Value>,
    models_api_key: Option<&str>,
    env_vars: &[String],
) -> KeyState {
    let stored_key = credential.and_then(auth_api_key);
    let oauth = credential.is_some_and(auth_is_oauth);
    let stored_configured = stored_key.is_some_and(key_configured);
    let config_configured = models_api_key.is_some_and(key_configured);
    let env_var = env_vars.iter().find(|name| env_set(name));
    let configured = stored_configured || config_configured || env_var.is_some() || oauth;
    let has_saved_key = stored_key.is_some() || models_api_key.is_some();

    let (source, detail) = if let Some(raw) = stored_key {
        (
            KeySource::Stored,
            Some(match env_names_in(raw).first() {
                Some(name) => format!("auth.json · {name}"),
                None => "auth.json".to_owned(),
            }),
        )
    } else if let Some(raw) = models_api_key {
        let detail = if raw.trim_start().starts_with('!') {
            "models.json · command".to_owned()
        } else if let Some(name) = env_names_in(raw).first() {
            format!("models.json · {name}")
        } else {
            "models.json".to_owned()
        };
        (KeySource::Config, Some(detail))
    } else if let Some(name) = env_var {
        (KeySource::Env, Some(name.clone()))
    } else if oauth {
        (
            KeySource::OAuth,
            credential
                .and_then(|value| value.get("type"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    } else {
        (KeySource::None, None)
    };

    KeyState {
        configured,
        has_saved_key,
        source,
        detail,
    }
}

/// Models the user actually has for this provider: fetched from its endpoint
/// or added by hand. The built-in catalog only identifies provider templates
/// and supplies metadata defaults; it never populates the model list.
fn configured_models(
    catalog_models: &[CatalogModel],
    config: Option<&Map<String, Value>>,
    preference: Option<&ProviderPreference>,
) -> Vec<ProviderModelView> {
    let catalog_ids: HashSet<&str> = catalog_models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    let mut models = Vec::new();
    let mut seen = HashSet::new();
    if let Some(entries) = config
        .and_then(|value| value.get("models"))
        .and_then(Value::as_array)
    {
        for entry in entries {
            let Some(id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            let custom = !catalog_ids.contains(id);
            let mut view = model_view_from_json(id, entry, config, preference, custom);
            if !custom {
                view.modified = true;
            }
            models.push(view);
        }
    }
    models
}

fn custom_models(
    config: Option<&Map<String, Value>>,
    preference: Option<&ProviderPreference>,
) -> Vec<ProviderModelView> {
    let mut models = Vec::new();
    let mut seen = HashSet::new();
    if let Some(entries) = config
        .and_then(|value| value.get("models"))
        .and_then(Value::as_array)
    {
        for entry in entries {
            let Some(id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            models.push(model_view_from_json(id, entry, config, preference, true));
        }
    }
    models
}

fn model_view_from_json(
    id: &str,
    entry: &Value,
    config: Option<&Map<String, Value>>,
    preference: Option<&ProviderPreference>,
    custom: bool,
) -> ProviderModelView {
    let entry = entry.as_object();
    let default_api = config
        .and_then(|value| value.get("api"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut view = ProviderModelView {
        id: id.to_owned(),
        name: entry
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(id)
            .to_owned(),
        api: entry
            .and_then(|value| value.get("api"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or(default_api),
        context_window: None,
        max_tokens: None,
        reasoning: false,
        vision: false,
        custom,
        modified: false,
        enabled: preference
            .and_then(|value| value.models.get(id))
            .copied()
            .unwrap_or(true),
    };
    if let Some(entry) = entry {
        apply_model_fields(&mut view, entry);
    }
    view
}

fn apply_model_fields(view: &mut ProviderModelView, entry: &Map<String, Value>) {
    if let Some(name) = entry
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        view.name = name.to_owned();
    }
    if let Some(api) = entry
        .get("api")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        view.api = api.to_owned();
    }
    if let Some(value) = entry.get("contextWindow").and_then(Value::as_u64) {
        view.context_window = Some(value);
    }
    if let Some(value) = entry.get("maxTokens").and_then(Value::as_u64) {
        view.max_tokens = Some(value);
    }
    if let Some(value) = entry.get("reasoning").and_then(Value::as_bool) {
        view.reasoning = value;
    }
    if let Some(input) = entry.get("input").and_then(Value::as_array) {
        view.vision = input.iter().any(|value| value.as_str() == Some("image"));
    }
}

fn read_preferences_at(dir: &Path) -> (HashMap<String, ProviderPreference>, Option<String>) {
    let path = preferences_path_at(dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (HashMap::new(), None);
        }
        Err(error) => {
            return (
                HashMap::new(),
                Some(tr_fmt(
                    "Provider preferences could not be read: {}",
                    &[&error.to_string()],
                )),
            );
        }
    };
    if text.trim().is_empty() {
        return (HashMap::new(), None);
    }
    match serde_json::from_str::<Preferences>(&text) {
        Ok(preferences) => (preferences.providers, None),
        Err(error) => (
            HashMap::new(),
            Some(tr_fmt(
                "Provider preferences could not be read: {}",
                &[&error.to_string()],
            )),
        ),
    }
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Map::new());
        }
        Err(error) => {
            return Err(tr_fmt(
                "{} could not be read: {}",
                &[&path.display().to_string(), &error.to_string()],
            ));
        }
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&text) {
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

fn write_json_object(path: &Path, object: &Map<String, Value>) -> Result<(), String> {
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600));
    }
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(_) if path.exists() => {
            fs::remove_file(path).map_err(|remove_error| {
                tr_fmt(
                    "Could not replace {}: {}",
                    &[&path.display().to_string(), &remove_error.to_string()],
                )
            })?;
            fs::rename(&temporary, path).map_err(|rename_error| {
                tr_fmt(
                    "Could not write {}: {}",
                    &[&path.display().to_string(), &rename_error.to_string()],
                )
            })
        }
        Err(error) => Err(tr_fmt(
            "Could not write {}: {}",
            &[&path.display().to_string(), &error.to_string()],
        )),
    }
}

fn write_preferences_at(
    dir: &Path,
    preferences: &HashMap<String, ProviderPreference>,
) -> Result<(), String> {
    let mut root = Map::new();
    let providers = preferences
        .iter()
        .map(|(id, preference)| {
            let mut entry = Map::new();
            entry.insert("enabled".into(), Value::Bool(preference.enabled));
            if !preference.models.is_empty() {
                let models = preference
                    .models
                    .iter()
                    .map(|(id, enabled)| (id.clone(), Value::Bool(*enabled)))
                    .collect::<Map<_, _>>();
                entry.insert("models".into(), Value::Object(models));
            }
            (id.clone(), Value::Object(entry))
        })
        .collect::<Map<_, _>>();
    root.insert("providers".into(), Value::Object(providers));
    write_json_object(&preferences_path_at(dir), &root)
}

fn read_preferences_for_write(
    dir: &Path,
) -> Result<HashMap<String, ProviderPreference>, String> {
    let path = preferences_path_at(dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HashMap::new());
        }
        Err(error) => {
            return Err(tr_fmt(
                "{} could not be read: {}",
                &[&path.display().to_string(), &error.to_string()],
            ));
        }
    };
    if text.trim().is_empty() {
        return Ok(HashMap::new());
    }
    serde_json::from_str::<Preferences>(&text)
        .map(|preferences| preferences.providers)
        .map_err(|error| {
            tr_fmt(
                "{} could not be parsed: {}",
                &[&path.display().to_string(), &error.to_string()],
            )
        })
}

fn lock_writes() -> std::sync::MutexGuard<'static, ()> {
    WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

fn validate_provider_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err(tr("Provider id is required.").to_owned());
    }
    if id.len() > 64
        || id
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')))
    {
        return Err(
            tr("Provider id can only contain letters, numbers, dot, dash, and underscore.")
                .to_owned(),
        );
    }
    Ok(())
}

fn validate_base_url(value: &str) -> Result<String, String> {
    let trimmed = value.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(tr("Base URL is required.").to_owned());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(tr("Base URL must start with http:// or https://.").to_owned());
    }
    Ok(trimmed.to_owned())
}

fn validate_api_type(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(tr("API type is required.").to_owned());
    }
    Ok(trimmed.to_owned())
}

fn validate_model_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err(tr("Model id is required.").to_owned());
    }
    if id.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(tr("Model id cannot contain spaces.").to_owned());
    }
    Ok(())
}

fn validate_positive(value: Option<u64>, message: &'static str) -> Result<(), String> {
    if let Some(value) = value
        && value == 0
    {
        return Err(tr(message).to_owned());
    }
    Ok(())
}

/// Save provider-level fields and/or an API key.
pub fn save_provider_at(dir: &Path, id: &str, update: ProviderUpdate) -> Result<(), String> {
    let _guard = lock_writes();
    let id = id.trim();
    if id.is_empty() {
        return Err(tr("Provider id is required.").to_owned());
    }
    let mut models = read_json_object(&models_path_at(dir))?;
    let mut auth = read_json_object(&auth_path_at(dir))?;
    let mut preferences = read_preferences_for_write(dir)?;
    let builtin = catalog_provider(id);

    let mut models_changed = false;
    let mut auth_changed = false;
    let mut preferences_changed = false;

    if let Some(provider) = builtin {
        if let Some(name) = update.name.as_deref() {
            let trimmed = name.trim();
            // An empty name, or the catalog's own name, means "use the
            // default" instead of pinning a redundant override in models.json.
            if trimmed.is_empty() || trimmed == provider.name {
                models_changed |= remove_provider_field(&mut models, id, "name");
            } else if models
                .get("providers")
                .and_then(Value::as_object)
                .and_then(|providers| providers.get(id))
                .and_then(Value::as_object)
                .and_then(|provider| provider.get("name"))
                .and_then(Value::as_str)
                != Some(trimmed)
            {
                set_provider_field(
                    &mut models,
                    id,
                    "name",
                    Some(Value::String(trimmed.to_owned())),
                );
                models_changed = true;
            }
        }
        if let Some(base_url) = update.base_url.as_deref() {
            let trimmed = base_url.trim().trim_end_matches('/');
            if trimmed.is_empty() || trimmed == provider.base_url.trim_end_matches('/') {
                remove_provider_field(&mut models, id, "baseUrl");
            } else {
                set_provider_field(
                    &mut models,
                    id,
                    "baseUrl",
                    Some(Value::String(trimmed.to_owned())),
                );
            }
            models_changed = true;
        }
        if let Some(api) = update.api.as_deref() {
            let trimmed = api.trim();
            if trimmed.is_empty() || trimmed == provider.api {
                remove_provider_field(&mut models, id, "api");
            } else {
                set_provider_field(
                    &mut models,
                    id,
                    "api",
                    Some(Value::String(trimmed.to_owned())),
                );
            }
            models_changed = true;
        }
    } else {
        let exists = models
            .get("providers")
            .and_then(Value::as_object)
            .is_some_and(|providers| providers.contains_key(id));
        if exists {
            if let Some(name) = update.name.as_deref() {
                let trimmed = name.trim();
                // Clearing a custom provider's display name falls back to its id.
                if trimmed.is_empty() || trimmed == id {
                    models_changed |= remove_provider_field(&mut models, id, "name");
                } else if models
                    .get("providers")
                    .and_then(Value::as_object)
                    .and_then(|providers| providers.get(id))
                    .and_then(Value::as_object)
                    .and_then(|provider| provider.get("name"))
                    .and_then(Value::as_str)
                    != Some(trimmed)
                {
                    set_provider_field(
                        &mut models,
                        id,
                        "name",
                        Some(Value::String(trimmed.to_owned())),
                    );
                    models_changed = true;
                }
            }
            if let Some(base_url) = update.base_url.as_deref() {
                let validated = validate_base_url(base_url)?;
                set_provider_field(
                    &mut models,
                    id,
                    "baseUrl",
                    Some(Value::String(validated)),
                );
                models_changed = true;
            }
            if let Some(api) = update.api.as_deref() {
                let validated = validate_api_type(api)?;
                set_provider_field(&mut models, id, "api", Some(Value::String(validated)));
                models_changed = true;
            }
        } else {
            // Credentials from a Pi extension can exist in auth.json without a
            // models.json entry. The key can be set or cleared, but there is no
            // editable endpoint or model list here.
            if update.name.is_some() || update.base_url.is_some() || update.api.is_some() {
                return Err(tr(
                    "This provider is provided by a Pi extension; its endpoint cannot be edited here.",
                )
                .to_owned());
            }
        }
    }

    match update.api_key {
        ApiKeyChange::Keep => {}
        ApiKeyChange::Set(key) => {
            let key = key.trim().to_owned();
            if !key.is_empty() {
                set_auth_api_key(&mut auth, id, &key);
                auth_changed = true;
                remove_provider_field(&mut models, id, "apiKey");
                models_changed = true;
            }
        }
        ApiKeyChange::Clear => {
            if remove_auth_entry(&mut auth, id) {
                auth_changed = true;
            }
            if remove_provider_field(&mut models, id, "apiKey") {
                models_changed = true;
            }
        }
    }

    if let Some(enabled) = update.enabled {
        preferences_changed |= set_preference_enabled(&mut preferences, id, enabled);
    }

    if models_changed {
        prune_provider_entry(&mut models, id);
        write_json_object(&models_path_at(dir), &models)?;
    }
    if auth_changed {
        migrate_auth_root(&mut auth);
        prune_auth_root(&mut auth);
        write_json_object(&auth_path_at(dir), &auth)?;
    }
    if preferences_changed {
        prune_preferences(&mut preferences);
        write_preferences_at(dir, &preferences)?;
    }
    Ok(())
}

pub fn set_provider_enabled_at(dir: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let _guard = lock_writes();
    let mut preferences = read_preferences_for_write(dir)?;
    if set_preference_enabled(&mut preferences, id, enabled) {
        prune_preferences(&mut preferences);
        write_preferences_at(dir, &preferences)?;
    }
    Ok(())
}

pub fn set_model_enabled_at(
    dir: &Path,
    provider_id: &str,
    model_id: &str,
    enabled: bool,
) -> Result<(), String> {
    let _guard = lock_writes();
    let mut preferences = read_preferences_for_write(dir)?;
    if set_preference_model(&mut preferences, provider_id, model_id, enabled) {
        prune_preferences(&mut preferences);
        write_preferences_at(dir, &preferences)?;
    }
    Ok(())
}

pub fn set_all_models_enabled_at(
    dir: &Path,
    provider_id: &str,
    model_ids: &[String],
    enabled: bool,
) -> Result<(), String> {
    let _guard = lock_writes();
    let mut preferences = read_preferences_for_write(dir)?;
    let mut changed = false;
    for model_id in model_ids {
        changed |= set_preference_model(&mut preferences, provider_id, model_id, enabled);
    }
    if changed {
        prune_preferences(&mut preferences);
        write_preferences_at(dir, &preferences)?;
    }
    Ok(())
}

fn fetched_model_entry(model_id: &str, model: &FetchedModel) -> Value {
    let name = model.name.trim();
    let name = if name.is_empty() { model_id } else { name };
    let mut entry = Map::new();
    entry.insert("id".into(), Value::String(model_id.to_owned()));
    entry.insert("name".into(), Value::String(name.to_owned()));
    if let Some(value) = model.context_window {
        entry.insert("contextWindow".into(), Value::Number(value.into()));
    }
    if let Some(value) = model.max_tokens {
        entry.insert("maxTokens".into(), Value::Number(value.into()));
    }
    entry.insert("reasoning".into(), Value::Bool(model.reasoning));
    entry.insert("input".into(), input_value(model.vision));
    Value::Object(entry)
}

pub fn add_custom_provider_at(dir: &Path, input: NewProvider) -> Result<String, String> {
    let _guard = lock_writes();
    let id = input.id.trim().to_owned();
    validate_provider_id(&id)?;
    if catalog_provider(&id).is_some() {
        return Err(tr("Provider id conflicts with a built-in provider.").to_owned());
    }
    let base_url = validate_base_url(&input.base_url)?;
    let api = validate_api_type(&input.api)?;
    let mut models = read_json_object(&models_path_at(dir))?;
    let providers = ensure_object_field(&mut models, "providers");
    if providers.contains_key(&id) {
        return Err(tr("Provider id is already in use.").to_owned());
    }
    let mut provider = Map::new();
    let name = input.name.trim();
    provider.insert(
        "name".into(),
        Value::String(if name.is_empty() {
            id.clone()
        } else {
            name.to_owned()
        }),
    );
    provider.insert("baseUrl".into(), Value::String(base_url));
    provider.insert("api".into(), Value::String(api));
    let mut model_entries = Vec::new();
    let mut seen = HashSet::new();
    for model in &input.models {
        let model_id = model.id.trim();
        if model_id.is_empty() {
            continue;
        }
        validate_model_id(model_id)?;
        if !seen.insert(model_id.to_owned()) {
            continue;
        }
        model_entries.push(fetched_model_entry(model_id, model));
    }
    if !model_entries.is_empty() {
        provider.insert("models".into(), Value::Array(model_entries));
    }
    providers.insert(id.clone(), Value::Object(provider));
    write_json_object(&models_path_at(dir), &models)?;

    if let Some(key) = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        let mut auth = read_json_object(&auth_path_at(dir))?;
        migrate_auth_root(&mut auth);
        set_auth_api_key(&mut auth, &id, key);
        write_json_object(&auth_path_at(dir), &auth)?;
    }

    let mut preferences = read_preferences_for_write(dir)?;
    if set_preference_enabled(&mut preferences, &id, input.enabled) {
        prune_preferences(&mut preferences);
        write_preferences_at(dir, &preferences)?;
    }
    Ok(id)
}

pub fn delete_custom_provider_at(dir: &Path, id: &str) -> Result<(), String> {
    let _guard = lock_writes();
    if catalog_provider(id).is_some() {
        return Err(tr("Built-in providers cannot be deleted.").to_owned());
    }
    let mut models = read_json_object(&models_path_at(dir))?;
    let mut auth = read_json_object(&auth_path_at(dir))?;
    let mut preferences = read_preferences_for_write(dir)?;

    let mut removed = false;
    if let Some(providers) = models.get_mut("providers").and_then(Value::as_object_mut) {
        removed |= providers.remove(id).is_some();
    }
    removed |= remove_auth_entry(&mut auth, id);
    removed |= preferences.remove(id).is_some();
    if !removed {
        return Err(tr("Custom provider not found.").to_owned());
    }
    migrate_auth_root(&mut auth);
    prune_auth_root(&mut auth);
    write_json_object(&models_path_at(dir), &models)?;
    write_json_object(&auth_path_at(dir), &auth)?;
    write_preferences_at(dir, &preferences)?;
    Ok(())
}

pub fn add_model_at(dir: &Path, provider_id: &str, input: NewModel) -> Result<(), String> {
    let _guard = lock_writes();
    let id = input.id.trim().to_owned();
    validate_model_id(&id)?;
    validate_positive(
        input.context_window,
        "Context window must be a positive number.",
    )?;
    validate_positive(input.max_tokens, "Max tokens must be a positive number.")?;

    let builtin = catalog_provider(provider_id).is_some();
    let mut models = read_json_object(&models_path_at(dir))?;
    let providers = ensure_object_field(&mut models, "providers");
    if !builtin && !providers.contains_key(provider_id) {
        return Err(tr("Custom provider not found.").to_owned());
    }
    let provider = providers
        .entry(provider_id.to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| tr("Provider configuration is not a JSON object.").to_owned())?;
    let entries = provider
        .entry("models")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| tr("Provider models are not a JSON array.").to_owned())?;
    let name = input.name.trim();
    let name = if name.is_empty() { id.as_str() } else { name };
    let api = input
        .api
        .as_deref()
        .map(str::trim)
        .filter(|api| !api.is_empty());
    let existing = entries
        .iter_mut()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str()));
    let target = if let Some(existing) = existing {
        existing
            .as_object_mut()
            .ok_or_else(|| tr("Model configuration is not a JSON object.").to_owned())?
    } else {
        entries.push(Value::Object(Map::new()));
        entries
            .last_mut()
            .and_then(Value::as_object_mut)
            .expect("inserted object")
    };
    target.insert("id".into(), Value::String(id.clone()));
    target.insert("name".into(), Value::String(name.to_owned()));
    match api {
        Some(api) => {
            target.insert("api".into(), Value::String(api.to_owned()));
        }
        None => {
            target.remove("api");
        }
    }
    match input.context_window {
        Some(value) => {
            target.insert("contextWindow".into(), Value::Number(value.into()));
        }
        None => {
            target.remove("contextWindow");
        }
    }
    match input.max_tokens {
        Some(value) => {
            target.insert("maxTokens".into(), Value::Number(value.into()));
        }
        None => {
            target.remove("maxTokens");
        }
    }
    target.insert("reasoning".into(), Value::Bool(input.reasoning));
    target.insert("input".into(), input_value(input.vision));
    write_json_object(&models_path_at(dir), &models)?;
    Ok(())
}

pub fn remove_model_at(dir: &Path, provider_id: &str, model_id: &str) -> Result<(), String> {
    let _guard = lock_writes();
    let mut models = read_json_object(&models_path_at(dir))?;
    let Some(providers) = models.get_mut("providers").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    let Some(provider) = providers
        .get_mut(provider_id)
        .and_then(Value::as_object_mut)
    else {
        return Ok(());
    };
    let Some(entries) = provider.get_mut("models").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let before = entries.len();
    entries.retain(|entry| entry.get("id").and_then(Value::as_str) != Some(model_id));
    if entries.len() != before {
        prune_provider_entry(&mut models, provider_id);
        write_json_object(&models_path_at(dir), &models)?;
    }
    Ok(())
}

/// Merge fetched models into models.json. Built-in catalog entries are never
/// overwritten; only missing or explicitly configured models are added.
pub fn merge_fetched_models_at(
    dir: &Path,
    provider_id: &str,
    fetched: &[FetchedModel],
) -> Result<usize, String> {
    let _guard = lock_writes();
    let builtin = catalog_provider(provider_id);
    let mut models = read_json_object(&models_path_at(dir))?;
    let providers = ensure_object_field(&mut models, "providers");
    if builtin.is_none() && !providers.contains_key(provider_id) {
        return Err(tr("Custom provider not found.").to_owned());
    }
    let provider = providers
        .entry(provider_id.to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| tr("Provider configuration is not a JSON object.").to_owned())?;
    let entries = provider
        .entry("models")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| tr("Provider models are not a JSON array.").to_owned())?;
    let mut changed = 0;
    for model in fetched {
        let existing = entries
            .iter_mut()
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some(model.id.as_str()));
        let target = if let Some(existing) = existing {
            existing
                .as_object_mut()
                .ok_or_else(|| tr("Model configuration is not a JSON object.").to_owned())?
        } else {
            entries.push(Value::Object(Map::new()));
            entries
                .last_mut()
                .and_then(Value::as_object_mut)
                .expect("inserted object")
        };
        let mut entry_changed = false;
        if target.get("id").and_then(Value::as_str) != Some(model.id.as_str()) {
            target.insert("id".into(), Value::String(model.id.clone()));
            entry_changed = true;
        }
        // Fetched metadata fills gaps only. Names and limits the user edited by
        // hand must survive a later Fetch instead of being reset every time.
        let existing_name = target
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if existing_name.is_none() && !model.name.trim().is_empty() {
            target.insert("name".into(), Value::String(model.name.clone()));
            entry_changed = true;
        }
        if target.get("contextWindow").and_then(Value::as_u64).is_none()
            && let Some(value) = model.context_window
        {
            target.insert("contextWindow".into(), Value::Number(value.into()));
            entry_changed = true;
        }
        if target.get("maxTokens").and_then(Value::as_u64).is_none()
            && let Some(value) = model.max_tokens
        {
            target.insert("maxTokens".into(), Value::Number(value.into()));
            entry_changed = true;
        }
        if target.get("reasoning").and_then(Value::as_bool).is_none() {
            target.insert("reasoning".into(), Value::Bool(model.reasoning));
            entry_changed = true;
        }
        // Fill a missing capability, and repair text-only entries written by
        // an older fetch that did not understand `modalities.input`. Never
        // clear a user's explicitly enabled vision capability.
        let input_missing = target.get("input").is_none();
        let text_only = target.get("input") == Some(&json!(["text"]));
        if input_missing || (model.vision && text_only) {
            target.insert("input".into(), input_value(model.vision));
            entry_changed = true;
        }
        if entry_changed {
            changed += 1;
        }
    }
    if changed > 0 {
        write_json_object(&models_path_at(dir), &models)?;
    }
    Ok(changed)
}

/// Fetch the model list for a provider, using overrides when the form has not
/// been saved yet.
pub fn fetch_models_at(
    dir: &Path,
    provider_id: &str,
    base_url_override: Option<&str>,
    api_override: Option<&str>,
    api_key_override: Option<&str>,
) -> Result<Vec<FetchedModel>, String> {
    let settings = load_at(dir);
    let view = settings
        .providers
        .iter()
        .find(|provider| provider.id == provider_id)
        .ok_or_else(|| tr("Custom provider not found.").to_owned())?;
    let base_url = base_url_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&view.base_url);
    let api = api_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&view.api);
    let key = if let Some(key) = api_key_override
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        resolve_raw_key(key)?
    } else {
        resolve_provider_key_at(dir, view)?
    };
    fetch_models(base_url, api, &key)
}

fn resolve_provider_key_at(dir: &Path, view: &ProviderView) -> Result<String, String> {
    let auth = read_json_object(&auth_path_at(dir))?;
    let models = read_json_object(&models_path_at(dir))?;
    if let Some(raw) = auth_entries_map(&auth)
        .get(&view.id)
        .and_then(auth_api_key)
    {
        return resolve_raw_key(raw);
    }
    if let Some(raw) = models
        .get("providers")
        .and_then(Value::as_object)
        .and_then(|providers| providers.get(&view.id))
        .and_then(Value::as_object)
        .and_then(|provider| provider.get("apiKey"))
        .and_then(Value::as_str)
    {
        return resolve_raw_key(raw);
    }
    for name in &view.env_vars {
        if let Some(value) = env_value(name) {
            return Ok(value);
        }
    }
    Err(tr("No API key configured.").to_owned())
}

fn resolve_raw_key(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(tr("API key is required.").to_owned());
    }
    if raw.starts_with('!') {
        return Err(tr("Command API keys cannot be used to fetch models.").to_owned());
    }
    if !raw.contains('$') {
        return Ok(raw.to_owned());
    }
    let mut output = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '$' {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        let (name, next) = parse_env_reference(&chars, index);
        let Some(name) = name else {
            output.push('$');
            index += 1;
            continue;
        };
        let Some(value) = env_value(&name) else {
            return Err(tr_fmt("Environment variable {} is not set.", &[&name]));
        };
        output.push_str(&value);
        index = next;
    }
    Ok(output)
}

fn fetch_models(base_url: &str, api: &str, api_key: &str) -> Result<Vec<FetchedModel>, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(tr("Set the Base URL before fetching models.").to_owned());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(tr("Base URL must start with http:// or https://.").to_owned());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent("copie")
        .build()
        .map_err(|error| tr_fmt("Could not fetch models: {}", &[&error.to_string()]))?;
    let anthropic = api.contains("anthropic");
    let google = api.contains("google-generative-ai")
        || trimmed.contains("generativelanguage.googleapis.com");
    let url = if anthropic {
        if trimmed.ends_with("/v1") {
            format!("{trimmed}/models")
        } else {
            format!("{trimmed}/v1/models")
        }
    } else if trimmed.ends_with("/models") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/models")
    };
    let request = if anthropic {
        let mut request = client.get(&url).header("anthropic-version", "2023-06-01");
        if !api_key.is_empty() {
            request = request.header("x-api-key", api_key);
        }
        request
    } else if google {
        let mut request = client.get(&url);
        if !api_key.is_empty() {
            request = request.query(&[("key", api_key)]);
        }
        request
    } else {
        let mut request = client.get(&url);
        if !api_key.is_empty() {
            request = request.bearer_auth(api_key);
        }
        request
    };
    let response = request
        .header("accept", "application/json")
        .send()
        .map_err(|error| fetch_transport_error(&url, &error))?;
    let status = response.status();
    let text = response.text().unwrap_or_default();
    if !status.is_success() {
        return Err(http_status_error(status, &url, &text));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| tr_fmt("Invalid response from {}: {}", &[&url, &error.to_string()]))?;
    let models = parse_models_response(api, &value);
    if models.is_empty() {
        return Err(tr("The provider returned no models.").to_owned());
    }
    Ok(models)
}

/// Fetch models with unsaved form values, before the provider exists.
pub fn fetch_models_for_config(
    base_url: &str,
    api: &str,
    api_key: &str,
) -> Result<Vec<FetchedModel>, String> {
    let base_url = validate_base_url(base_url)?;
    let api = validate_api_type(api)?;
    let key = if api_key.trim().is_empty() {
        String::new()
    } else {
        resolve_raw_key(api_key)?
    };
    fetch_models(&base_url, &api, &key)
}

/// Send one minimal request with unsaved form values to verify the endpoint,
/// API key, and model actually answer.
pub fn test_provider_config(
    base_url: &str,
    api: &str,
    api_key: &str,
    model: &str,
) -> Result<ConnectionTest, String> {
    let base_url = validate_base_url(base_url)?;
    let api = validate_api_type(api)?;
    let model = model.trim();
    if model.is_empty() {
        return Err(tr("Enter a model id to test.").to_owned());
    }
    let key = if api_key.trim().is_empty() {
        String::new()
    } else {
        resolve_raw_key(api_key)?
    };
    test_provider(&base_url, &api, &key, model)
}

/// Test a saved provider, letting the form override unsaved endpoint values.
pub fn test_provider_at(
    dir: &Path,
    provider_id: &str,
    base_url_override: Option<&str>,
    api_override: Option<&str>,
    api_key_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<ConnectionTest, String> {
    let settings = load_at(dir);
    let view = settings
        .providers
        .iter()
        .find(|provider| provider.id == provider_id)
        .ok_or_else(|| tr("Custom provider not found.").to_owned())?;
    let base_url = base_url_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&view.base_url);
    let api = api_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&view.api);
    let key = if let Some(key) = api_key_override
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        resolve_raw_key(key)?
    } else {
        match resolve_provider_key_at(dir, view) {
            Ok(key) => key,
            Err(_) if view.key_source == KeySource::None => String::new(),
            Err(error) => return Err(error),
        }
    };
    let model = match model_override
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
    {
        Some(model) => model,
        None => view
            .models
            .iter()
            .find(|model| model.enabled)
            .or_else(|| view.models.first())
            .map(|model| model.id.clone())
            .ok_or_else(|| tr("Add or fetch a model before testing.").to_owned())?,
    };
    test_provider(base_url, api, &key, &model)
}

fn test_provider(
    base_url: &str,
    api: &str,
    api_key: &str,
    model: &str,
) -> Result<ConnectionTest, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent("copie")
        .build()
        .map_err(|error| tr_fmt("Connection test failed: {}", &[&error.to_string()]))?;
    let lower = api.to_ascii_lowercase();
    let (url, request) = if lower.contains("anthropic") {
        let url = if trimmed.ends_with("/messages") {
            trimmed.to_owned()
        } else if trimmed.ends_with("/v1") {
            format!("{trimmed}/messages")
        } else {
            format!("{trimmed}/v1/messages")
        };
        let body = json!({
            "model": model,
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "ping"}],
        });
        let mut request = client
            .post(&url)
            .header("anthropic-version", "2023-06-01")
            .header("accept", "application/json")
            .json(&body);
        if !api_key.is_empty() {
            request = request.header("x-api-key", api_key);
        }
        (url, request)
    } else if lower.contains("responses") {
        let url = if trimmed.ends_with("/responses") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/responses")
        };
        let body = json!({
            "model": model,
            "input": "ping",
            "max_output_tokens": 16,
        });
        let mut request = client.post(&url).header("accept", "application/json").json(&body);
        if !api_key.is_empty() {
            request = request.bearer_auth(api_key);
        }
        (url, request)
    } else if lower.contains("google-generative-ai") {
        let url = if trimmed.ends_with(":generateContent") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/models/{model}:generateContent")
        };
        let body = json!({"contents": [{"parts": [{"text": "ping"}]}]});
        let mut request = client.post(&url).header("accept", "application/json").json(&body);
        if !api_key.is_empty() {
            request = request.query(&[("key", api_key)]);
        }
        (url, request)
    } else {
        let url = if trimmed.ends_with("/chat/completions") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/chat/completions")
        };
        let body = json!({
            "model": model,
            "messages": [{"role": "user", "content": "ping"}],
            "max_tokens": 16,
            "stream": false,
        });
        let mut request = client.post(&url).header("accept", "application/json").json(&body);
        if !api_key.is_empty() {
            request = request.bearer_auth(api_key);
        }
        (url, request)
    };
    let started = Instant::now();
    let response = request
        .send()
        .map_err(|error| fetch_transport_error(&url, &error))?;
    let status = response.status();
    let text = response.text().unwrap_or_default();
    if !status.is_success() {
        return Err(http_status_error(status, &url, &text));
    }
    if let Ok(value) = serde_json::from_str::<Value>(&text)
        && let Some(error) = value.get("error")
        && !error.is_null()
    {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        let message: String = message.chars().take(MAX_ERROR_BODY).collect();
        return Err(tr_fmt("Provider returned an error: {}", &[&message]));
    }
    Ok(ConnectionTest {
        model: model.to_owned(),
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

fn http_status_error(status: reqwest::StatusCode, url: &str, text: &str) -> String {
    let body = text.trim();
    let body = if body.is_empty() {
        status
            .canonical_reason()
            .unwrap_or("request failed")
            .to_owned()
    } else {
        body.chars().take(MAX_ERROR_BODY).collect()
    };
    match status.as_u16() {
        401 | 403 => tr_fmt(
            "Authentication failed (HTTP {}): check the API key. {}",
            &[&status.as_u16().to_string(), &body],
        ),
        404 => tr_fmt(
            "Endpoint not found (HTTP 404) at {}: check the Base URL. {}",
            &[&url, &body],
        ),
        code => tr_fmt("HTTP {}: {}", &[&code.to_string(), &body]),
    }
}

/// Explain a transport failure in terms the user can act on: a bad address,
/// a network that cannot reach it, or a request that never answered.
fn fetch_transport_error(url: &str, error: &reqwest::Error) -> String {
    if error.is_builder() || error.is_redirect() {
        return tr_fmt("Invalid Base URL for {}: {}", &[url, &error.to_string()]);
    }
    if error.is_timeout() {
        return tr_fmt("Timed out reaching {}: {}", &[url, &error.to_string()]);
    }
    if error.is_connect() {
        return tr_fmt(
            "Could not connect to {}: check the Base URL and your network. {}",
            &[url, &error.to_string()],
        );
    }
    tr_fmt("Network error requesting {}: {}", &[url, &error.to_string()])
}

fn parse_models_response(api: &str, value: &Value) -> Vec<FetchedModel> {
    let array = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array))
        .or_else(|| value.as_array());
    let Some(array) = array else {
        return Vec::new();
    };
    let _ = api;
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for entry in array {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let raw_id = object
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| object.get("name").and_then(Value::as_str))
            .or_else(|| object.get("model").and_then(Value::as_str));
        let Some(raw_id) = raw_id else {
            continue;
        };
        let id = raw_id
            .trim()
            .strip_prefix("models/")
            .unwrap_or(raw_id.trim());
        if id.is_empty() || !seen.insert(id.to_owned()) {
            continue;
        }
        let display = object
            .get("display_name")
            .and_then(Value::as_str)
            .or_else(|| object.get("displayName").and_then(Value::as_str))
            .or_else(|| object.get("name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty() && *name != id && *name != raw_id);
        let context_window = first_u64(
            object,
            &[
                "context_length",
                "context_window",
                "contextWindow",
                "max_context_length",
                "inputTokenLimit",
                "input_token_limit",
            ],
        );
        let max_tokens = first_u64(
            object,
            &[
                "max_output_tokens",
                "maxOutputTokens",
                "max_completion_tokens",
                "maxTokens",
                "outputTokenLimit",
                "output_token_limit",
            ],
        )
        .or_else(|| {
            object
                .get("top_provider")
                .and_then(Value::as_object)
                .and_then(|top| first_u64(top, &["max_completion_tokens", "context_length"]))
        });
        let reasoning = object
            .get("capabilities")
            .and_then(|caps| caps.get("reasoning"))
            .and_then(Value::as_bool)
            .or_else(|| object.get("reasoning").and_then(Value::as_bool))
            .unwrap_or_else(|| {
                let lower = id.to_ascii_lowercase();
                lower.contains("reasoner") || lower.contains("thinking")
            });
        let vision = object
            .get("capabilities")
            .and_then(|caps| caps.get("vision"))
            .and_then(Value::as_bool)
            .or_else(|| {
                object
                    .get("architecture")
                    .and_then(|value| value.get("input_modalities"))
                    .and_then(Value::as_array)
                    .map(|values| values.iter().any(|value| value.as_str() == Some("image")))
            })
            .or_else(|| {
                object.get("modalities").and_then(|modalities| {
                    modalities
                        .get("input")
                        .unwrap_or(modalities)
                        .as_array()
                        .map(|values| values.iter().any(|value| value.as_str() == Some("image")))
                })
            })
            .or_else(|| {
                object.get("input").and_then(Value::as_array).map(|values| {
                    values.iter().any(|value| value.as_str() == Some("image"))
                })
            })
            .unwrap_or(false);
        models.push(FetchedModel {
            id: id.to_owned(),
            name: display.unwrap_or(id).to_owned(),
            context_window,
            max_tokens,
            reasoning,
            vision,
        });
    }
    models
}

fn first_u64(object: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(value) = object.get(*key) else {
            continue;
        };
        if let Some(value) = value.as_u64().filter(|value| *value > 0) {
            return Some(value);
        }
        if let Some(value) = value.as_i64().filter(|value| *value > 0) {
            return Some(value as u64);
        }
        if let Some(value) = value
            .as_str()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|value| *value > 0)
        {
            return Some(value);
        }
    }
    None
}

fn input_value(vision: bool) -> Value {
    if vision {
        json!(["text", "image"])
    } else {
        json!(["text"])
    }
}

fn ensure_object_field<'a>(
    root: &'a mut Map<String, Value>,
    key: &str,
) -> &'a mut Map<String, Value> {
    if !root.get(key).is_some_and(Value::is_object) {
        root.insert(key.to_owned(), Value::Object(Map::new()));
    }
    root.get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("object inserted")
}

fn set_provider_field(root: &mut Map<String, Value>, id: &str, key: &str, value: Option<Value>) {
    let providers = ensure_object_field(root, "providers");
    let provider = providers
        .entry(id.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !provider.is_object() {
        *provider = Value::Object(Map::new());
    }
    let provider = provider.as_object_mut().expect("object");
    if let Some(value) = value {
        provider.insert(key.to_owned(), value);
    } else {
        provider.remove(key);
    }
}

fn remove_provider_field(root: &mut Map<String, Value>, id: &str, key: &str) -> bool {
    let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(provider) = providers.get_mut(id).and_then(Value::as_object_mut) else {
        return false;
    };
    provider.remove(key).is_some()
}

fn prune_provider_entry(root: &mut Map<String, Value>, id: &str) {
    let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut) else {
        return;
    };
    let remove = providers.get(id).is_some_and(|value| match value.as_object() {
        Some(provider) => {
            provider.is_empty()
                || (provider.len() == 1
                    && provider
                        .get("models")
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty))
        }
        None => true,
    });
    if remove {
        providers.remove(id);
    }
    if providers.is_empty() {
        root.remove("providers");
    }
}

/// Pi stores credentials in `auth.json` as a flat object keyed by provider id:
/// `{"openai": {"type": "api_key", "key": "..."}}`. Earlier builds of this
/// settings page nested the same entries under `"providers"`, which Pi ignores
/// (so a key saved here never reached Pi). Reads accept both spellings and the
/// next write migrates the legacy container away.
fn auth_is_credential(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|entry| entry.get("type").and_then(Value::as_str).is_some())
}

fn auth_entries_map(root: &Map<String, Value>) -> Map<String, Value> {
    let mut entries = Map::new();
    if let Some(legacy) = root.get("providers").and_then(Value::as_object) {
        for (id, credential) in legacy {
            if auth_is_credential(credential) {
                entries.insert(id.clone(), credential.clone());
            }
        }
    }
    for (id, credential) in root {
        if auth_is_credential(credential) {
            entries.insert(id.clone(), credential.clone());
        }
    }
    entries
}

fn migrate_auth_root(root: &mut Map<String, Value>) {
    let Some(legacy) = root.remove("providers") else {
        return;
    };
    let Some(legacy) = legacy.as_object() else {
        return;
    };
    for (id, credential) in legacy {
        if auth_is_credential(credential) && !root.contains_key(id) {
            root.insert(id.clone(), credential.clone());
        }
    }
}

fn set_auth_api_key(root: &mut Map<String, Value>, id: &str, key: &str) {
    let mut entry = Map::new();
    entry.insert("type".into(), Value::String("api_key".into()));
    entry.insert("key".into(), Value::String(key.to_owned()));
    root.insert(id.to_owned(), Value::Object(entry));
}

fn remove_auth_entry(root: &mut Map<String, Value>, id: &str) -> bool {
    let mut removed = auth_is_credential(root.get(id).unwrap_or(&Value::Null));
    if removed {
        root.remove(id);
    }
    if let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut) {
        removed |= providers.remove(id).is_some();
    }
    removed
}

fn prune_auth_root(root: &mut Map<String, Value>) {
    let empty = root
        .get("providers")
        .and_then(Value::as_object)
        .is_some_and(Map::is_empty);
    if empty {
        root.remove("providers");
    }
}

fn set_preference_enabled(
    preferences: &mut HashMap<String, ProviderPreference>,
    id: &str,
    enabled: bool,
) -> bool {
    let entry = preferences.entry(id.to_owned()).or_default();
    if entry.enabled == enabled {
        return false;
    }
    entry.enabled = enabled;
    true
}

fn set_preference_model(
    preferences: &mut HashMap<String, ProviderPreference>,
    provider_id: &str,
    model_id: &str,
    enabled: bool,
) -> bool {
    let entry = preferences.entry(provider_id.to_owned()).or_default();
    if enabled {
        entry.models.remove(model_id).is_some()
    } else {
        entry.models.insert(model_id.to_owned(), false) != Some(false)
    }
}

fn prune_preferences(preferences: &mut HashMap<String, ProviderPreference>) {
    preferences.retain(|_, preference| !preference.enabled || !preference.models.is_empty());
}

fn auth_api_key(value: &Value) -> Option<&str> {
    let object = value.as_object()?;
    if object.get("type").and_then(Value::as_str) != Some("api_key") {
        return None;
    }
    object.get("key").and_then(Value::as_str)
}

fn auth_is_oauth(value: &Value) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == "oauth")
}

fn key_configured(raw: &str) -> bool {
    let raw = raw.trim();
    if raw.is_empty() {
        return false;
    }
    if raw.starts_with('!') {
        return true;
    }
    let names = env_names_in(raw);
    if names.is_empty() {
        return true;
    }
    names.iter().any(|name| env_set(name))
}

fn env_names_in(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut names = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '$' {
            index += 1;
            continue;
        }
        let (name, next) = parse_env_reference(&chars, index);
        if let Some(name) = name {
            names.push(name);
            index = next;
        } else {
            index += 1;
        }
    }
    names
}

fn parse_env_reference(chars: &[char], start: usize) -> (Option<String>, usize) {
    let mut index = start + 1;
    if index >= chars.len() {
        return (None, start + 1);
    }
    if chars[index] == '{' {
        index += 1;
        let begin = index;
        while index < chars.len() && chars[index] != '}' {
            index += 1;
        }
        if index >= chars.len() || index == begin {
            return (None, start + 1);
        }
        let name: String = chars[begin..index].iter().collect();
        return (Some(name), index + 1);
    }
    if !(chars[index].is_ascii_alphabetic() || chars[index] == '_') {
        return (None, start + 1);
    }
    let begin = index;
    index += 1;
    while index < chars.len() && (chars[index].is_ascii_alphanumeric() || chars[index] == '_') {
        index += 1;
    }
    (Some(chars[begin..index].iter().collect()), index)
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("tempdir")
    }

    fn fetched_model(id: &str) -> FetchedModel {
        FetchedModel {
            id: id.to_owned(),
            name: id.to_owned(),
            context_window: None,
            max_tokens: None,
            reasoning: false,
            vision: false,
        }
    }

    #[test]
    fn catalog_is_available_and_has_expected_providers() {
        let catalog = catalog();
        let ids = catalog
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            vec![
                "openai",
                "openai-codex",
                "anthropic",
                "google",
                "github-copilot",
                "deepseek",
                "openrouter",
                "xai",
                "groq",
                "mistral",
                "moonshotai",
                "kimi-coding",
                "zai",
                "minimax",
            ],
            "the preset catalog stays curated; long-tail compatible APIs use custom providers"
        );
        let deepseek = catalog_provider("deepseek").expect("deepseek");
        assert_eq!(deepseek.name, "DeepSeek");
        assert_eq!(deepseek.base_url, "https://api.deepseek.com");
        assert_eq!(deepseek.env_vars, vec!["DEEPSEEK_API_KEY"]);
        assert!(
            deepseek
                .models
                .iter()
                .any(|model| model.id.contains("deepseek"))
        );
    }

    #[test]
    fn load_merges_custom_providers_and_never_exposes_secrets() {
        let dir = temp_dir();
        fs::write(
            models_path_at(dir.path()),
            r#"{
                "providers": {
                    "magpie": {
                        "name": "Magpie",
                        "baseUrl": "http://127.0.0.1:3425/v1",
                        "api": "openai-completions",
                        "models": [{"id": "magpie-fast", "name": "Magpie Fast", "contextWindow": 400000}]
                    }
                }
            }"#,
        )
        .unwrap();
        fs::write(
            auth_path_at(dir.path()),
            r#"{"magpie":{"type":"api_key","key":"super-secret"}}"#,
        )
        .unwrap();
        let settings = load_at(dir.path());
        let magpie = settings
            .providers
            .iter()
            .find(|provider| provider.id == "magpie")
            .expect("custom provider");
        assert!(magpie.custom);
        assert!(magpie.configured);
        assert_eq!(magpie.models.len(), 1);
        assert_eq!(magpie.models[0].context_window, Some(400000));
        assert!(!format!("{settings:?}").contains("super-secret"));
    }

    #[test]
    fn save_api_key_writes_auth_and_clears_models_override() {
        let dir = temp_dir();
        fs::write(
            models_path_at(dir.path()),
            r#"{"providers":{"deepseek":{"baseUrl":"https://proxy.example/v1"}}}"#,
        )
        .unwrap();
        save_provider_at(
            dir.path(),
            "deepseek",
            ProviderUpdate {
                api_key: ApiKeyChange::Set("secret".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let auth = read_json_object(&auth_path_at(dir.path())).unwrap();
        assert_eq!(
            auth["deepseek"]["type"].as_str(),
            Some("api_key"),
            "Pi reads auth.json as a flat provider-id map"
        );
        assert_eq!(auth["deepseek"]["key"].as_str(), Some("secret"));
        assert!(auth.get("providers").is_none());
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert!(deepseek.configured);
        assert_eq!(deepseek.base_url, "https://proxy.example/v1");

        save_provider_at(
            dir.path(),
            "deepseek",
            ProviderUpdate {
                api_key: ApiKeyChange::Clear,
                ..Default::default()
            },
        )
        .unwrap();
        let auth = read_json_object(&auth_path_at(dir.path())).unwrap();
        assert!(auth.get("providers").is_none());
        assert!(auth.get("deepseek").is_none());
    }

    #[test]
    fn legacy_nested_auth_entries_stay_readable_and_migrate_on_save() {
        let dir = temp_dir();
        fs::write(
            auth_path_at(dir.path()),
            r#"{"providers":{"deepseek":{"type":"api_key","key":"legacy-key"}}}"#,
        )
        .unwrap();
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert!(deepseek.configured);
        assert_eq!(deepseek.key_source, KeySource::Stored);

        save_provider_at(
            dir.path(),
            "openai",
            ProviderUpdate {
                api_key: ApiKeyChange::Set("new-key".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let auth = read_json_object(&auth_path_at(dir.path())).unwrap();
        assert!(auth.get("providers").is_none(), "legacy container is removed");
        assert_eq!(auth["deepseek"]["key"].as_str(), Some("legacy-key"));
        assert_eq!(auth["openai"]["key"].as_str(), Some("new-key"));
    }

    #[test]
    fn custom_provider_lifecycle_round_trips_models() {
        let dir = temp_dir();
        let id = add_custom_provider_at(
            dir.path(),
            NewProvider {
                id: "local-ai".into(),
                name: "Local AI".into(),
                base_url: "http://localhost:11434/v1".into(),
                api: "openai-completions".into(),
                api_key: Some("local-key".into()),
                enabled: true,
                models: vec![fetched_model("llama3"), fetched_model("qwen3")],
            },
        )
        .unwrap();
        assert_eq!(id, "local-ai");
        add_model_at(
            dir.path(),
            &id,
            NewModel {
                id: "new-model".into(),
                name: "New Model".into(),
                context_window: Some(128000),
                max_tokens: Some(8192),
                reasoning: true,
                vision: true,
                api: None,
            },
        )
        .unwrap();
        let settings = load_at(dir.path());
        let provider = settings
            .providers
            .iter()
            .find(|provider| provider.id == id)
            .unwrap();
        assert!(provider.custom);
        assert!(provider.configured);
        assert_eq!(provider.models.len(), 3);
        let added = provider
            .models
            .iter()
            .find(|model| model.id == "new-model")
            .unwrap();
        assert_eq!(added.context_window, Some(128000));
        assert!(added.reasoning && added.vision);

        remove_model_at(dir.path(), &id, "new-model").unwrap();
        let settings = load_at(dir.path());
        let provider = settings
            .providers
            .iter()
            .find(|provider| provider.id == id)
            .unwrap();
        assert_eq!(provider.models.len(), 2);

        delete_custom_provider_at(dir.path(), &id).unwrap();
        let settings = load_at(dir.path());
        assert!(!settings.providers.iter().any(|provider| provider.id == id));
        let auth = read_json_object(&auth_path_at(dir.path())).unwrap();
        assert!(auth.get("providers").is_none());
        assert!(auth.get(&id).is_none());
    }

    #[test]
    fn provider_and_model_preferences_filter_routes() {
        let dir = temp_dir();
        set_provider_enabled_at(dir.path(), "deepseek", false).unwrap();
        assert!(!ProviderFilter::load_at(dir.path()).allows("deepseek", "deepseek-chat"));
        set_provider_enabled_at(dir.path(), "deepseek", true).unwrap();
        assert!(ProviderFilter::load_at(dir.path()).allows("deepseek", "deepseek-chat"));
        set_model_enabled_at(dir.path(), "deepseek", "deepseek-chat", false).unwrap();
        let filter = ProviderFilter::load_at(dir.path());
        assert!(!filter.allows("deepseek", "deepseek-chat"));
        assert!(filter.allows("deepseek", "deepseek-reasoner"));
        set_all_models_enabled_at(
            dir.path(),
            "deepseek",
            &["deepseek-chat".into(), "deepseek-reasoner".into()],
            true,
        )
        .unwrap();
        let filter = ProviderFilter::load_at(dir.path());
        assert!(filter.allows("deepseek", "deepseek-chat"));
        assert!(filter.allows("deepseek", "deepseek-reasoner"));
    }

    #[test]
    fn models_response_parses_openai_and_google_shapes() {
        let openai = serde_json::json!({
            "data": [
                {"id": "gpt-a", "context_length": 400000, "max_output_tokens": 16000, "capabilities": {"reasoning": true, "vision": true}},
                {"id": "gpt-b", "display_name": "GPT B"}
            ]
        });
        let models = parse_models_response("openai-completions", &openai);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-a");
        assert_eq!(models[0].context_window, Some(400000));
        assert_eq!(models[0].max_tokens, Some(16000));
        assert!(models[0].reasoning && models[0].vision);
        assert_eq!(models[1].name, "GPT B");

        let google = serde_json::json!({
            "models": [
                {"name": "models/gemini-test", "displayName": "Gemini Test", "inputTokenLimit": 1000000, "outputTokenLimit": 8192}
            ]
        });
        let models = parse_models_response("google-generative-ai", &google);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gemini-test");
        assert_eq!(models[0].name, "Gemini Test");
        assert_eq!(models[0].context_window, Some(1000000));
    }

    #[test]
    fn models_response_parses_aggregator_modalities_input() {
        let response = serde_json::json!({
            "data": [
                {
                    "id": "auto/vision-model",
                    "display_name": "Vision Model",
                    "context_length": 360000,
                    "max_output_tokens": 360000,
                    "modalities": {"input": ["text", "image"], "output": ["text"]},
                    "reasoning": true
                },
                {
                    "id": "auto/text-model",
                    "modalities": {"input": ["text"], "output": ["text"]}
                }
            ]
        });
        let models = parse_models_response("openai-completions", &response);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "auto/vision-model");
        assert_eq!(models[0].name, "Vision Model");
        assert_eq!(models[0].context_window, Some(360000));
        assert_eq!(models[0].max_tokens, Some(360000));
        assert!(models[0].reasoning && models[0].vision);
        assert!(!models[1].vision);
    }

    #[test]
    fn fetching_models_repairs_text_only_capability_but_keeps_explicit_vision() {
        let dir = temp_dir();
        let vision = FetchedModel {
            id: "auto/vision-model".into(),
            name: "Vision Model".into(),
            context_window: Some(360000),
            max_tokens: Some(360000),
            reasoning: true,
            vision: true,
        };
        merge_fetched_models_at(dir.path(), "deepseek", &[vision]).unwrap();
        let models = read_json_object(&models_path_at(dir.path())).unwrap();
        let entry = &models["providers"]["deepseek"]["models"][0];
        assert_eq!(entry["input"], json!(["text", "image"]));

        // Simulate an entry written by the old parser.
        let mut models = read_json_object(&models_path_at(dir.path())).unwrap();
        models["providers"]["deepseek"]["models"][0]["input"] = json!(["text"]);
        write_json_object(&models_path_at(dir.path()), &models).unwrap();
        merge_fetched_models_at(
            dir.path(),
            "deepseek",
            &[FetchedModel {
                id: "auto/vision-model".into(),
                name: "Vision Model".into(),
                context_window: Some(360000),
                max_tokens: Some(360000),
                reasoning: true,
                vision: true,
            }],
        )
        .unwrap();
        let repaired = read_json_object(&models_path_at(dir.path())).unwrap();
        assert_eq!(
            repaired["providers"]["deepseek"]["models"][0]["input"],
            json!(["text", "image"])
        );

        // A hand-enabled vision entry is never cleared by a text-only fetch.
        let mut models = read_json_object(&models_path_at(dir.path())).unwrap();
        models["providers"]["deepseek"]["models"][0]["input"] = json!(["text", "image"]);
        write_json_object(&models_path_at(dir.path()), &models).unwrap();
        merge_fetched_models_at(
            dir.path(),
            "deepseek",
            &[FetchedModel {
                id: "auto/vision-model".into(),
                name: "Vision Model".into(),
                context_window: Some(360000),
                max_tokens: Some(360000),
                reasoning: true,
                vision: false,
            }],
        )
        .unwrap();
        let preserved = read_json_object(&models_path_at(dir.path())).unwrap();
        assert_eq!(
            preserved["providers"]["deepseek"]["models"][0]["input"],
            json!(["text", "image"])
        );
    }

    #[test]
    fn builtin_providers_start_with_no_models_until_fetched() {
        let dir = temp_dir();
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert!(
            deepseek.models.is_empty(),
            "the catalog must not populate the model list: {:?}",
            deepseek.models.len()
        );
    }

    #[test]
    fn fetched_models_are_added_to_a_builtin_provider() {
        let dir = temp_dir();
        let added = merge_fetched_models_at(
            dir.path(),
            "deepseek",
            &[
                FetchedModel {
                    id: "deepseek-flash".into(),
                    name: "DeepSeek Flash".into(),
                    context_window: Some(64000),
                    max_tokens: None,
                    reasoning: false,
                    vision: false,
                },
                FetchedModel {
                    id: "deepseek-new".into(),
                    name: "DeepSeek New".into(),
                    context_window: Some(128000),
                    max_tokens: None,
                    reasoning: true,
                    vision: false,
                },
            ],
        )
        .unwrap();
        assert_eq!(added, 2);
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert_eq!(deepseek.models.len(), 2);
        let flash = deepseek
            .models
            .iter()
            .find(|model| model.id == "deepseek-flash")
            .unwrap();
        assert_eq!(flash.context_window, Some(64000));
        assert!(deepseek.models.iter().any(|model| model.id == "deepseek-new"));
    }

    #[test]
    fn custom_provider_keeps_fetched_model_metadata() {
        let dir = temp_dir();
        add_custom_provider_at(
            dir.path(),
            NewProvider {
                id: "a6".into(),
                name: "A6".into(),
                base_url: "https://example.com/v1".into(),
                api: "openai-completions".into(),
                api_key: None,
                models: vec![
                    FetchedModel {
                        id: "a6-pro".into(),
                        name: "A6 Pro".into(),
                        context_window: Some(200_000),
                        max_tokens: Some(8_192),
                        reasoning: true,
                        vision: true,
                    },
                    fetched_model("a6-mini"),
                ],
                enabled: true,
            },
        )
        .unwrap();
        let settings = load_at(dir.path());
        let provider = settings
            .providers
            .iter()
            .find(|provider| provider.id == "a6")
            .unwrap();
        assert_eq!(provider.models.len(), 2);
        assert!(
            provider.configured,
            "a local custom provider with an endpoint and models works without an API key"
        );
        let pro = provider
            .models
            .iter()
            .find(|model| model.id == "a6-pro")
            .unwrap();
        assert_eq!(pro.name, "A6 Pro");
        assert_eq!(pro.context_window, Some(200_000));
        assert_eq!(pro.max_tokens, Some(8_192));
        assert!(pro.reasoning && pro.vision);
    }

    #[test]
    fn custom_provider_validation_rejects_conflicts_and_bad_urls() {
        let dir = temp_dir();
        assert!(
            add_custom_provider_at(
                dir.path(),
                NewProvider {
                    id: "deepseek".into(),
                    name: "DeepSeek".into(),
                    base_url: "https://example.com/v1".into(),
                    api: "openai-completions".into(),
                    api_key: None,
                    enabled: true,
                models: Vec::new(),
                },
            )
            .is_err()
        );
        assert!(
            add_custom_provider_at(
                dir.path(),
                NewProvider {
                    id: "bad id".into(),
                    name: "Bad".into(),
                    base_url: "ftp://example.com".into(),
                    api: "openai-completions".into(),
                    api_key: None,
                    enabled: true,
                models: Vec::new(),
                },
            )
            .is_err()
        );
    }

    #[test]
    fn agent_dir_lives_under_desktop_state_unless_overridden() {
        assert_eq!(
            agent_dir_from(None, Some(PathBuf::from("/state/copie"))),
            PathBuf::from("/state/copie").join("agent")
        );
        assert_eq!(
            agent_dir_from(Some("".into()), Some(PathBuf::from("/state/copie"))),
            PathBuf::from("/state/copie").join("agent")
        );
        assert_eq!(
            agent_dir_from(Some("/custom/agent".into()), Some(PathBuf::from("/state"))),
            PathBuf::from("/custom/agent")
        );
        assert_eq!(
            agent_dir_from(None, None),
            PathBuf::from(".copie").join("agent")
        );
    }

    #[test]
    fn seeding_copies_pi_config_once_without_sessions_or_session_dir() {
        let root = temp_dir();
        let legacy = root.path().join("legacy");
        let target = root.path().join("agent");
        fs::create_dir_all(legacy.join("extensions")).unwrap();
        fs::create_dir_all(legacy.join("sessions")).unwrap();
        fs::write(legacy.join("models.json"), r#"{"providers":{}}"#).unwrap();
        fs::write(
            legacy.join("auth.json"),
            r#"{"openai":{"type":"api_key","key":"k"}}"#,
        )
        .unwrap();
        fs::write(
            legacy.join("settings.json"),
            r#"{"defaultProvider":"magpie","sessionDir":"/legacy/sessions"}"#,
        )
        .unwrap();
        fs::write(legacy.join("extensions").join("probe.js"), "// ext").unwrap();
        fs::write(legacy.join("sessions").join("old.jsonl"), "{}\n").unwrap();
        fs::write(
            legacy.join("copie-providers.json"),
            r#"{"providers":{}}"#,
        )
        .unwrap();

        seed_agent_dir(&target, &legacy);

        assert!(target.join("models.json").is_file());
        assert!(target.join("auth.json").is_file());
        assert!(target.join("copie-providers.json").is_file());
        assert!(target.join("extensions").join("probe.js").is_file());
        assert!(!target.join("sessions").exists());
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(target.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["defaultProvider"], "magpie");
        assert!(settings.get("sessionDir").is_none());

        // An existing desktop directory is never re-seeded or overwritten.
        fs::write(
            legacy.join("models.json"),
            r#"{"providers":{"changed":{}}}"#,
        )
        .unwrap();
        fs::write(
            target.join("settings.json"),
            r#"{"defaultProvider":"desktop"}"#,
        )
        .unwrap();
        seed_agent_dir(&target, &legacy);
        assert_eq!(
            fs::read_to_string(target.join("models.json")).unwrap(),
            r#"{"providers":{}}"#
        );
        assert!(
            fs::read_to_string(target.join("settings.json"))
                .unwrap()
                .contains("desktop")
        );
    }

    #[test]
    fn startup_syncs_pi_models_only_when_source_changes() {
        let root = temp_dir();
        let legacy = root.path().join("legacy");
        let target = root.path().join("agent");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("models.json"), r#"{"providers":{"a":{}}}"#).unwrap();

        sync_legacy_models(&target, &legacy);
        assert_eq!(
            fs::read_to_string(target.join("models.json")).unwrap(),
            r#"{"providers":{"a":{}}}"#
        );

        // Local edits survive while the pi file is unchanged.
        fs::write(target.join("models.json"), r#"{"providers":{"local":{}}}"#).unwrap();
        sync_legacy_models(&target, &legacy);
        assert_eq!(
            fs::read_to_string(target.join("models.json")).unwrap(),
            r#"{"providers":{"local":{}}}"#
        );

        // A real change in the pi file is synced over.
        fs::write(legacy.join("models.json"), r#"{"providers":{"b":{}}}"#).unwrap();
        sync_legacy_models(&target, &legacy);
        assert_eq!(
            fs::read_to_string(target.join("models.json")).unwrap(),
            r#"{"providers":{"b":{}}}"#
        );

        // A missing pi file leaves the desktop copy alone.
        fs::remove_file(legacy.join("models.json")).unwrap();
        sync_legacy_models(&target, &legacy);
        assert_eq!(
            fs::read_to_string(target.join("models.json")).unwrap(),
            r#"{"providers":{"b":{}}}"#
        );
    }

    /// Minimal one-shot HTTP server: returns the status line and full request
    /// text so tests can assert both the response handling and the request.
    fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 2048];
            loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < pos + 4 + length {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                break;
            }
            String::from_utf8_lossy(&buf).to_string()
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn connection_test_posts_a_chat_completion_for_openai_configs() {
        let (base, handle) = serve_once(
            "200 OK",
            r#"{"id":"x","choices":[{"message":{"content":"pong"}}]}"#,
        );
        let result = test_provider_config(
            &format!("{base}/v1"),
            "openai-completions",
            "sk-test",
            "a6-model",
        )
        .unwrap();
        assert_eq!(result.model, "a6-model");
        let request = handle.join().unwrap();
        assert!(
            request.starts_with("POST /v1/chat/completions "),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-test"),
            "{request}"
        );
        assert!(request.contains("\"model\":\"a6-model\""), "{request}");
        assert!(request.contains("\"stream\":false"), "{request}");
    }

    #[test]
    fn connection_test_reports_provider_errors_and_rejects_missing_inputs() {
        let (base, handle) = serve_once("401 Unauthorized", r#"{"error":"bad key"}"#);
        let error =
            test_provider_config(&format!("{base}/v1"), "openai-completions", "bad", "m")
                .unwrap_err();
        assert!(error.contains("Authentication failed"), "{error}");
        handle.join().unwrap();

        let error = test_provider_config("http://127.0.0.1:1/v1", "openai-completions", "k", "")
            .unwrap_err();
        assert!(error.contains("model id"), "{error}");
        assert!(test_provider_config("", "openai-completions", "k", "m").is_err());
        assert!(test_provider_config("ftp://example.com", "openai-completions", "k", "m").is_err());
    }

    #[test]
    fn fetch_models_for_config_works_before_the_provider_exists() {
        let (base, handle) = serve_once(
            "200 OK",
            r#"{"data":[{"id":"a6-chat"},{"id":"a6-mini"}]}"#,
        );
        let models =
            fetch_models_for_config(&format!("{base}/v1"), "openai-completions", "sk-test")
                .unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "a6-chat");
        let request = handle.join().unwrap();
        assert!(request.starts_with("GET /v1/models "), "{request}");

        // A local provider without an API key can still fetch its models.
        let (base, handle) = serve_once("200 OK", r#"{"data":[{"id":"local-a"}]}"#);
        let models =
            fetch_models_for_config(&format!("{base}/v1"), "openai-completions", "").unwrap();
        assert_eq!(models[0].id, "local-a");
        let request = handle.join().unwrap();
        assert!(!request.to_ascii_lowercase().contains("authorization:"), "{request}");
    }

    #[test]
    fn provider_display_names_can_be_renamed_and_restored() {
        let dir = temp_dir();
        save_provider_at(
            dir.path(),
            "deepseek",
            ProviderUpdate {
                name: Some("My DeepSeek".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert_eq!(deepseek.name, "My DeepSeek");

        // Clearing the name or typing the catalog name restores the default
        // instead of pinning a redundant override in models.json.
        save_provider_at(
            dir.path(),
            "deepseek",
            ProviderUpdate {
                name: Some("  ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let models = read_json_object(&models_path_at(dir.path())).unwrap();
        assert!(models
            .get("providers")
            .and_then(Value::as_object)
            .and_then(|providers| providers.get("deepseek"))
            .is_none(),
            "clearing the name prunes the override entry"
        );
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert_eq!(deepseek.name, "DeepSeek");

        add_custom_provider_at(
            dir.path(),
            NewProvider {
                id: "magpie".into(),
                name: "Magpie".into(),
                base_url: "http://127.0.0.1:3425/v1".into(),
                api: "openai-completions".into(),
                api_key: None,
                models: vec![fetched_model("m")],
                enabled: true,
            },
        )
        .unwrap();
        save_provider_at(
            dir.path(),
            "magpie",
            ProviderUpdate {
                name: Some("Local Gateway".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let settings = load_at(dir.path());
        let magpie = settings
            .providers
            .iter()
            .find(|provider| provider.id == "magpie")
            .unwrap();
        assert_eq!(magpie.name, "Local Gateway");
        save_provider_at(
            dir.path(),
            "magpie",
            ProviderUpdate {
                name: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        let settings = load_at(dir.path());
        let magpie = settings
            .providers
            .iter()
            .find(|provider| provider.id == "magpie")
            .unwrap();
        assert_eq!(magpie.name, "magpie");
    }

    #[test]
    fn editing_a_model_can_clear_optional_fields() {
        let dir = temp_dir();
        add_model_at(
            dir.path(),
            "deepseek",
            NewModel {
                id: "deepseek-custom".into(),
                name: "Custom".into(),
                context_window: Some(128000),
                max_tokens: Some(8192),
                reasoning: true,
                vision: true,
                api: Some("openai-completions".into()),
            },
        )
        .unwrap();
        add_model_at(
            dir.path(),
            "deepseek",
            NewModel {
                id: "deepseek-custom".into(),
                name: "Renamed".into(),
                context_window: None,
                max_tokens: None,
                reasoning: false,
                vision: false,
                api: None,
            },
        )
        .unwrap();
        let models = read_json_object(&models_path_at(dir.path())).unwrap();
        let entry = &models["providers"]["deepseek"]["models"][0];
        assert_eq!(entry["name"].as_str(), Some("Renamed"));
        assert!(entry.get("contextWindow").is_none());
        assert!(entry.get("maxTokens").is_none());
        assert!(entry.get("api").is_none());
        assert_eq!(entry["reasoning"].as_bool(), Some(false));
        assert_eq!(entry["input"], json!(["text"]));
    }

    #[test]
    fn fetching_models_preserves_hand_edited_names_and_metadata() {
        let dir = temp_dir();
        merge_fetched_models_at(
            dir.path(),
            "deepseek",
            &[FetchedModel {
                id: "deepseek-chat".into(),
                name: "DeepSeek Chat".into(),
                context_window: Some(64000),
                max_tokens: Some(4096),
                reasoning: false,
                vision: false,
            }],
        )
        .unwrap();
        add_model_at(
            dir.path(),
            "deepseek",
            NewModel {
                id: "deepseek-chat".into(),
                name: "My Chat".into(),
                context_window: Some(128000),
                max_tokens: Some(8192),
                reasoning: true,
                vision: true,
                api: None,
            },
        )
        .unwrap();
        let changed = merge_fetched_models_at(
            dir.path(),
            "deepseek",
            &[
                FetchedModel {
                    id: "deepseek-chat".into(),
                    name: "DeepSeek Chat".into(),
                    context_window: Some(64000),
                    max_tokens: Some(4096),
                    reasoning: false,
                    vision: false,
                },
                fetched_model("deepseek-new"),
            ],
        )
        .unwrap();
        assert_eq!(changed, 1, "only the new model changed");
        let settings = load_at(dir.path());
        let deepseek = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        let chat = deepseek
            .models
            .iter()
            .find(|model| model.id == "deepseek-chat")
            .unwrap();
        assert_eq!(chat.name, "My Chat");
        assert_eq!(chat.context_window, Some(128000));
        assert_eq!(chat.max_tokens, Some(8192));
        assert!(chat.reasoning && chat.vision);
        assert!(deepseek.models.iter().any(|model| model.id == "deepseek-new"));
    }

    #[test]
    fn extension_auth_providers_accept_key_changes_without_endpoint_edits() {
        let dir = temp_dir();
        fs::write(
            auth_path_at(dir.path()),
            r#"{"acme":{"type":"api_key","key":"old"}}"#,
        )
        .unwrap();
        let settings = load_at(dir.path());
        let acme = settings
            .providers
            .iter()
            .find(|provider| provider.id == "acme")
            .unwrap();
        assert!(!acme.builtin && !acme.custom && acme.configured);
        save_provider_at(
            dir.path(),
            "acme",
            ProviderUpdate {
                api_key: ApiKeyChange::Set("new-key".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let auth = read_json_object(&auth_path_at(dir.path())).unwrap();
        assert_eq!(auth["acme"]["key"].as_str(), Some("new-key"));
        assert!(
            save_provider_at(
                dir.path(),
                "acme",
                ProviderUpdate {
                    base_url: Some("https://example.com/v1".into()),
                    ..Default::default()
                },
            )
            .is_err()
        );
        save_provider_at(
            dir.path(),
            "acme",
            ProviderUpdate {
                api_key: ApiKeyChange::Clear,
                ..Default::default()
            },
        )
        .unwrap();
        let auth = read_json_object(&auth_path_at(dir.path())).unwrap();
        assert!(auth.get("acme").is_none());
    }

    #[test]
    fn custom_provider_can_be_added_disabled() {
        let dir = temp_dir();
        add_custom_provider_at(
            dir.path(),
            NewProvider {
                id: "paused".into(),
                name: "Paused".into(),
                base_url: "https://example.com/v1".into(),
                api: "openai-completions".into(),
                api_key: None,
                models: vec![fetched_model("m")],
                enabled: false,
            },
        )
        .unwrap();
        assert!(!ProviderFilter::load_at(dir.path()).allows("paused", "m"));
        set_provider_enabled_at(dir.path(), "paused", true).unwrap();
        assert!(ProviderFilter::load_at(dir.path()).allows("paused", "m"));
    }
}
