//! Provider and model management inside the settings window.
//!
//! The left column lists built-in and custom Pi providers. The right column
//! edits the selected provider's endpoint, API key, OAuth status, and models.
//! All edits go through `copie_desktop_model::providers`, which owns the
//! models.json/auth.json contract and keeps secrets out of view state.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::login_input::LoginInput;
use crate::providers::{
    self, ApiKeyChange, FetchedModel, KeySource, NewModel, NewProvider, ProviderModelView,
    ProviderSettings, ProviderUpdate, ProviderView,
};
use gpui::{AnyElement, Entity, Task};

const PROVIDER_LIST_WIDTH: f32 = 272.0;
const FIELD_HEIGHT: f32 = 40.0;
const MODEL_LIST_LIMIT: usize = 50;
const CUSTOM_MODEL_LIST_LIMIT: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProviderListFilter {
    All,
    Configured,
    Custom,
}

impl ProviderListFilter {
    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Configured => "configured",
            Self::Custom => "custom",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Configured => "Configured",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Search,
    ModelSearch,
    CustomModelSearch,
    BaseUrl,
    ApiType,
    ProviderName,
    CustomId,
    CustomName,
    CustomBaseUrl,
    CustomApi,
    CustomModelIds,
    AddModelId,
    AddModelName,
    AddModelContext,
    AddModelMax,
    AddModelApi,
    ApiKeyPlain,
}

#[derive(Clone, Debug, Default)]
pub(super) struct CustomForm {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api: String,
    pub model_ids: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct AddModelForm {
    pub editing_id: Option<String>,
    pub id: String,
    pub name: String,
    pub context_window: String,
    pub max_tokens: String,
    pub api: String,
    pub reasoning: bool,
    pub vision: bool,
}

pub(super) struct ProviderInputs {
    pub search: Entity<PromptInput>,
    pub model_search: Entity<PromptInput>,
    pub custom_model_search: Entity<PromptInput>,
    pub base_url: Entity<PromptInput>,
    pub api_type: Entity<PromptInput>,
    pub provider_name: Entity<PromptInput>,
    pub custom_id: Entity<PromptInput>,
    pub custom_name: Entity<PromptInput>,
    pub custom_base_url: Entity<PromptInput>,
    pub custom_api: Entity<PromptInput>,
    pub custom_model_ids: Entity<PromptInput>,
    pub custom_api_key: Entity<LoginInput>,
    pub add_model_id: Entity<PromptInput>,
    pub add_model_name: Entity<PromptInput>,
    pub add_model_context: Entity<PromptInput>,
    pub add_model_max: Entity<PromptInput>,
    pub add_model_api: Entity<PromptInput>,
    pub api_key: Entity<LoginInput>,
    pub api_key_plain: Entity<PromptInput>,
}

impl ProviderInputs {
    fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            search: prompt_input(cx, Field::Search, tr("Search providers")),
            model_search: prompt_input(cx, Field::ModelSearch, tr("Search models")),
            custom_model_search: prompt_input(cx, Field::CustomModelSearch, tr("Search models")),
            base_url: prompt_input(cx, Field::BaseUrl, tr("Base URL")),
            api_type: prompt_input(cx, Field::ApiType, tr("API type")),
            provider_name: prompt_input(cx, Field::ProviderName, tr("Display name")),
            custom_id: prompt_input(cx, Field::CustomId, tr("Provider id")),
            custom_name: prompt_input(cx, Field::CustomName, tr("Display name")),
            custom_base_url: prompt_input(cx, Field::CustomBaseUrl, tr("Base URL")),
            custom_api: prompt_input(cx, Field::CustomApi, tr("API type")),
            custom_model_ids: prompt_input(cx, Field::CustomModelIds, tr("Model ids")),
            custom_api_key: secret_input(cx, tr("API key")),
            add_model_id: prompt_input(cx, Field::AddModelId, tr("Model id")),
            add_model_name: prompt_input(cx, Field::AddModelName, tr("Display name")),
            add_model_context: prompt_input(cx, Field::AddModelContext, tr("Context window")),
            add_model_max: prompt_input(cx, Field::AddModelMax, tr("Max tokens")),
            add_model_api: prompt_input(cx, Field::AddModelApi, tr("API type (optional)")),
            api_key: secret_input(cx, tr("API key")),
            api_key_plain: prompt_input(cx, Field::ApiKeyPlain, tr("API key")),
        }
    }
}

fn prompt_input(
    cx: &mut Context<Workspace>,
    field: Field,
    placeholder: &'static str,
) -> Entity<PromptInput> {
    let weak = cx.weak_entity();
    cx.new(move |cx| {
        let mut input = PromptInput::new(cx, placeholder, |_, _, _, _| {})
            .without_command_completion()
            .without_chrome()
            .with_on_change(move |text, app| {
                let text = text.to_owned();
                let weak = weak.clone();
                app.defer(move |app| {
                    let _ = weak.update(app, |this, cx| {
                        this.provider_field_changed(field, text, cx);
                    });
                });
            });
        input.set_submission_enabled(false, cx);
        input
    })
}

fn secret_input(cx: &mut Context<Workspace>, placeholder: &'static str) -> Entity<LoginInput> {
    cx.new(|cx| LoginInput::new(cx, placeholder))
}

pub(super) struct ProviderState {
    pub dir: PathBuf,
    pub settings: ProviderSettings,
    pub selected: Option<String>,
    pub search: String,
    pub model_search: String,
    pub advanced_open: bool,
    pub reveal_key: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub custom_open: bool,
    pub custom: CustomForm,
    pub add_model_open: bool,
    pub add_model: AddModelForm,
    pub filter: ProviderListFilter,
    pub delete_confirm: bool,
    pub show_all_models: bool,
    pub fetching: bool,
    pub fetch_task: Option<Task<()>>,
    pub testing: bool,
    pub test_task: Option<Task<()>>,
    pub custom_fetched: Vec<FetchedModel>,
    pub custom_selected: std::collections::HashSet<String>,
    pub custom_model_query: String,
    pub custom_fetching: bool,
    pub custom_testing: bool,
    pub custom_status: Option<(String, bool)>,
    pub custom_fetch_task: Option<Task<()>>,
    pub custom_test_task: Option<Task<()>>,
    pub inputs: ProviderInputs,
}

impl ProviderState {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        providers::ensure_agent_dir();
        Self::new_at(cx, &providers::agent_dir())
    }

    #[cfg(test)]
    pub(super) fn new_for_test(cx: &mut Context<Workspace>) -> Self {
        Self::new_at(cx, Path::new("__copie_test_no_agent__"))
    }

    fn new_at(cx: &mut Context<Workspace>, dir: &Path) -> Self {
        let settings = providers::load_at(dir);
        let selected = settings.providers.first().map(|provider| provider.id.clone());
        // Open on the providers the user already configured or added, so the
        // 60-entry built-in catalog does not swamp the list on first visit.
        let filter = if settings
            .providers
            .iter()
            .any(|provider| provider.configured || provider.custom)
        {
            ProviderListFilter::Configured
        } else {
            ProviderListFilter::All
        };
        let inputs = ProviderInputs::new(cx);
        let mut state = Self {
            dir: dir.to_path_buf(),
            settings,
            selected,
            search: String::new(),
            model_search: String::new(),
            advanced_open: false,
            reveal_key: false,
            error: None,
            notice: None,
            custom_open: false,
            custom: CustomForm {
                api: "openai-completions".into(),
                enabled: true,
                ..Default::default()
            },
            add_model_open: false,
            add_model: AddModelForm::default(),
            filter,
            delete_confirm: false,
            show_all_models: false,
            fetching: false,
            fetch_task: None,
            testing: false,
            test_task: None,
            custom_fetched: Vec::new(),
            custom_selected: std::collections::HashSet::new(),
            custom_model_query: String::new(),
            custom_fetching: false,
            custom_testing: false,
            custom_status: None,
            custom_fetch_task: None,
            custom_test_task: None,
            inputs,
        };
        state.sync_selected_fields(cx);
        state
    }

    fn selected_view(&self) -> Option<&ProviderView> {
        let id = self.selected.as_deref()?;
        self.settings.providers.iter().find(|provider| provider.id == id)
    }

    fn reload(&mut self, cx: &mut Context<Workspace>) {
        let previous = self.selected.clone();
        self.settings = providers::load_at(&self.dir);
        if previous
            .as_deref()
            .is_none_or(|id| !self.settings.providers.iter().any(|provider| provider.id == id))
        {
            self.selected = self.settings.providers.first().map(|provider| provider.id.clone());
            self.show_all_models = false;
        }
        self.delete_confirm = false;
        self.sync_selected_fields(cx);
        cx.notify();
    }

    /// Refresh derived provider data after an action that does not edit the
    /// name/endpoint form, so unsaved drafts in that form survive a toggle,
    /// key save, or model fetch.
    fn reload_keep_fields(&mut self, cx: &mut Context<Workspace>) {
        let previous = self.selected.clone();
        self.settings = providers::load_at(&self.dir);
        if previous
            .as_deref()
            .is_none_or(|id| !self.settings.providers.iter().any(|provider| provider.id == id))
        {
            self.selected = self.settings.providers.first().map(|provider| provider.id.clone());
            self.show_all_models = false;
            self.sync_selected_fields(cx);
        }
        self.delete_confirm = false;
        cx.notify();
    }

    pub(super) fn display_names(&self) -> HashMap<String, String> {
        self.settings
            .providers
            .iter()
            .map(|provider| (provider.id.clone(), provider.name.clone()))
            .collect()
    }

    /// Route spec (`provider/model`) -> configured model display name.
    pub(super) fn model_display_names(&self) -> HashMap<String, String> {
        let mut names = HashMap::new();
        for provider in &self.settings.providers {
            for model in &provider.models {
                names.insert(
                    format!("{}/{}", provider.id, model.id),
                    model.name.clone(),
                );
            }
        }
        names
    }

    fn sync_selected_fields(&mut self, cx: &mut Context<Workspace>) {
        let Some(view) = self.selected_view().cloned() else {
            self.set_text_field(Field::BaseUrl, String::new(), cx);
            self.set_text_field(Field::ApiType, String::new(), cx);
            self.set_text_field(Field::ProviderName, String::new(), cx);
            return;
        };
        self.set_text_field(Field::BaseUrl, view.base_url.clone(), cx);
        self.set_text_field(Field::ApiType, view.api.clone(), cx);
        self.set_text_field(Field::ProviderName, view.name.clone(), cx);
    }

    fn set_text_field(&self, field: Field, value: String, cx: &mut Context<Workspace>) {
        let input = match field {
            Field::Search => &self.inputs.search,
            Field::ModelSearch => &self.inputs.model_search,
            Field::CustomModelSearch => &self.inputs.custom_model_search,
            Field::BaseUrl => &self.inputs.base_url,
            Field::ApiType => &self.inputs.api_type,
            Field::ProviderName => &self.inputs.provider_name,
            Field::CustomId => &self.inputs.custom_id,
            Field::CustomName => &self.inputs.custom_name,
            Field::CustomBaseUrl => &self.inputs.custom_base_url,
            Field::CustomApi => &self.inputs.custom_api,
            Field::CustomModelIds => &self.inputs.custom_model_ids,
            Field::AddModelId => &self.inputs.add_model_id,
            Field::AddModelName => &self.inputs.add_model_name,
            Field::AddModelContext => &self.inputs.add_model_context,
            Field::AddModelMax => &self.inputs.add_model_max,
            Field::AddModelApi => &self.inputs.add_model_api,
            Field::ApiKeyPlain => &self.inputs.api_key_plain,
        };
        input.update(cx, |input, cx| input.set_content(value, cx));
    }

    fn clear_key_inputs(&self, cx: &mut Context<Workspace>) {
        self.inputs.api_key.update(cx, |input, cx| input.clear(cx));
        self.inputs
            .api_key_plain
            .update(cx, |input, cx| input.set_content(String::new(), cx));
    }

    fn api_key_draft(&self, cx: &App) -> String {
        if self.reveal_key {
            self.inputs.api_key_plain.read(cx).content.to_string()
        } else {
            self.inputs.api_key.read(cx).value().to_owned()
        }
    }

    fn fetch_models(&mut self, cx: &mut Context<Workspace>) {
        let Some(provider) = self.selected_view().cloned() else {
            return;
        };
        if self.fetching {
            return;
        }
        let id = provider.id.clone();
        let base_url = self.inputs.base_url.read(cx).content.trim().to_owned();
        let api = self.inputs.api_type.read(cx).content.trim().to_owned();
        let key = self.api_key_draft(cx).trim().to_owned();
        self.fetching = true;
        self.error = None;
        self.notice = None;
        let dir = self.dir.clone();
        let fetch_id = id.clone();
        let fetch_dir = dir.clone();
        let request = cx.background_executor().spawn(async move {
            providers::fetch_models_at(
                &fetch_dir,
                &fetch_id,
                (!base_url.is_empty()).then_some(base_url.as_str()),
                (!api.is_empty()).then_some(api.as_str()),
                (!key.is_empty()).then_some(key.as_str()),
            )
        });
        self.fetch_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.providers_ui.fetching = false;
                this.providers_ui.fetch_task = None;
                match result {
                    Ok(models) => {
                        match providers::merge_fetched_models_at(&dir, &id, &models)
                        {
                            Ok(0) => {
                                this.providers_ui.notice = Some(tr_fmt(
                                    "Fetched {} models; the list is already up to date.",
                                    &[&models.len().to_string()],
                                ));
                            }
                            Ok(count) => {
                                this.providers_ui.notice = Some(tr_fmt(
                                    "Added {} models.",
                                    &[&count.to_string()],
                                ));
                                this.reload_provider_settings_keep_drafts(cx);
                                this.request_pi_reload(cx);
                            }
                            Err(error) => this.providers_ui.error = Some(error),
                        }
                    }
                    Err(error) => this.providers_ui.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn reset_custom_fetched(&mut self, cx: &mut Context<Workspace>) {
        self.custom_fetched.clear();
        self.custom_selected.clear();
        self.custom_model_query.clear();
        self.custom_status = None;
        self.custom_fetching = false;
        self.custom_testing = false;
        self.custom_fetch_task = None;
        self.custom_test_task = None;
        self.inputs
            .custom_model_search
            .update(cx, |input, cx| input.set_content(String::new(), cx));
    }

    fn select_all_custom_models(&mut self, cx: &mut Context<Workspace>) {
        let ids = self
            .custom_fetched
            .iter()
            .map(|model| model.id.clone())
            .collect::<Vec<_>>();
        self.custom_selected.extend(ids);
        cx.notify();
    }

    fn invert_custom_selection(&mut self, cx: &mut Context<Workspace>) {
        for model in &self.custom_fetched {
            if !self.custom_selected.insert(model.id.clone()) {
                self.custom_selected.remove(&model.id);
            }
        }
        cx.notify();
    }

    fn toggle_custom_model(&mut self, model_id: String, cx: &mut Context<Workspace>) {
        if !self.custom_selected.insert(model_id.clone()) {
            self.custom_selected.remove(&model_id);
        }
        cx.notify();
    }

    fn custom_model_candidates(&self, cx: &App) -> (String, String, String) {
        let base_url = self.inputs.custom_base_url.read(cx).content.trim().to_owned();
        let api = self.inputs.custom_api.read(cx).content.trim().to_owned();
        let key = self.inputs.custom_api_key.read(cx).value().to_owned();
        (base_url, api, key)
    }

    fn custom_test_model(&self) -> Option<String> {
        let manual = self
            .custom
            .model_ids
            .split(|ch: char| ch == ',' || ch.is_whitespace())
            .map(str::trim)
            .find(|id| !id.is_empty())
            .map(str::to_owned);
        manual.or_else(|| {
            self.custom_fetched
                .iter()
                .find(|model| self.custom_selected.contains(&model.id))
                .map(|model| model.id.clone())
        })
    }

    fn test_custom_provider(&mut self, cx: &mut Context<Workspace>) {
        if self.custom_testing {
            return;
        }
        let (base_url, api, key) = self.custom_model_candidates(cx);
        let Some(model) = self.custom_test_model() else {
            self.custom_status = Some((tr("Enter a model id to test.").to_owned(), true));
            cx.notify();
            return;
        };
        self.custom_testing = true;
        self.custom_status = None;
        let request = cx.background_executor().spawn(async move {
            providers::test_provider_config(&base_url, &api, &key, &model)
        });
        self.custom_test_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.providers_ui.custom_testing = false;
                this.providers_ui.custom_test_task = None;
                this.providers_ui.custom_status = Some(match result {
                    Ok(test) => (
                        tr_fmt(
                            "Connection succeeded ({} ms)",
                            &[&test.latency_ms.to_string()],
                        ),
                        false,
                    ),
                    Err(error) => (error, true),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn fetch_custom_models(&mut self, cx: &mut Context<Workspace>) {
        if self.custom_fetching {
            return;
        }
        let (base_url, api, key) = self.custom_model_candidates(cx);
        self.custom_fetching = true;
        self.custom_status = None;
        let request = cx.background_executor().spawn(async move {
            providers::fetch_models_for_config(&base_url, &api, &key)
        });
        self.custom_fetch_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.providers_ui.custom_fetching = false;
                this.providers_ui.custom_fetch_task = None;
                match result {
                    Ok(models) => {
                        let count = models.len();
                        this.providers_ui.custom_selected =
                            models.iter().map(|model| model.id.clone()).collect();
                        this.providers_ui.custom_fetched = models;
                        this.providers_ui.custom_status = Some((
                            tr_fmt("Fetched {} models.", &[&count.to_string()]),
                            false,
                        ));
                    }
                    Err(error) => this.providers_ui.custom_status = Some((error, true)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn test_saved_provider(&mut self, cx: &mut Context<Workspace>) {
        if self.testing {
            return;
        }
        let Some(provider) = self.selected_view().cloned() else {
            return;
        };
        if provider.models.is_empty() {
            self.error = Some(tr("Add or fetch a model before testing.").to_owned());
            self.notice = None;
            cx.notify();
            return;
        }
        let base_url = self.inputs.base_url.read(cx).content.trim().to_owned();
        let api = self.inputs.api_type.read(cx).content.trim().to_owned();
        let key = self.api_key_draft(cx).trim().to_owned();
        let dir = self.dir.clone();
        let id = provider.id.clone();
        self.testing = true;
        self.error = None;
        self.notice = None;
        let request = cx.background_executor().spawn(async move {
            providers::test_provider_at(
                &dir,
                &id,
                (!base_url.is_empty()).then_some(base_url.as_str()),
                (!api.is_empty()).then_some(api.as_str()),
                (!key.is_empty()).then_some(key.as_str()),
                None,
            )
        });
        self.test_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.providers_ui.testing = false;
                this.providers_ui.test_task = None;
                match result {
                    Ok(test) => {
                        this.providers_ui.notice = Some(tr_fmt(
                            "Connection succeeded ({} ms)",
                            &[&test.latency_ms.to_string()],
                        ));
                    }
                    Err(error) => this.providers_ui.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Workspace {
    fn provider_dir(&self) -> PathBuf {
        self.providers_ui.dir.clone()
    }

    /// Push configured provider display names to every panel so the composer
    /// identity pill and model picker headers follow Settings > Providers.
    pub(super) fn sync_provider_display_names(&mut self, cx: &mut Context<Self>) {
        let names = self.providers_ui.display_names();
        let model_names = self.providers_ui.model_display_names();
        for slot in &self.slots {
            slot.panel.update(cx, |panel, cx| {
                panel.set_provider_display_names(&names, cx);
                panel.set_configured_model_names(&model_names, cx);
            });
        }
    }

    /// Reload provider settings from disk after a mutation and propagate names.
    pub(super) fn reload_provider_settings(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.reload(cx);
        self.sync_provider_display_names(cx);
    }

    /// Reload derived provider data without discarding drafts in the open
    /// name/endpoint form.
    fn reload_provider_settings_keep_drafts(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.reload_keep_fields(cx);
        self.sync_provider_display_names(cx);
    }

    /// Reload from disk on demand (external edits or OAuth login) and refresh
    /// the running Pi runtimes so their model catalogs match.
    pub(super) fn refresh_provider_settings(&mut self, cx: &mut Context<Self>) {
        self.reload_provider_settings(cx);
        self.providers_ui.error = None;
        self.providers_ui.notice = Some(tr("Provider settings reloaded.").to_owned());
        self.request_pi_reload(cx);
        cx.notify();
    }

    fn provider_field_changed(&mut self, field: Field, text: String, cx: &mut Context<Self>) {
        match field {
            Field::Search => self.providers_ui.search = text,
            Field::ModelSearch => self.providers_ui.model_search = text,
            Field::CustomModelSearch => self.providers_ui.custom_model_query = text,
            Field::BaseUrl => {}
            Field::ApiType => {}
            Field::ProviderName => {}
            Field::CustomId => self.providers_ui.custom.id = text,
            Field::CustomName => self.providers_ui.custom.name = text,
            Field::CustomBaseUrl => self.providers_ui.custom.base_url = text,
            Field::CustomApi => self.providers_ui.custom.api = text,
            Field::CustomModelIds => self.providers_ui.custom.model_ids = text,
            Field::AddModelId => self.providers_ui.add_model.id = text,
            Field::AddModelName => self.providers_ui.add_model.name = text,
            Field::AddModelContext => self.providers_ui.add_model.context_window = text,
            Field::AddModelMax => self.providers_ui.add_model.max_tokens = text,
            Field::AddModelApi => self.providers_ui.add_model.api = text,
            Field::ApiKeyPlain => {}
        }
        cx.notify();
    }

    fn select_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.providers_ui.selected.as_deref() == Some(id.as_str()) {
            return;
        }
        self.providers_ui.selected = Some(id);
        self.providers_ui.model_search.clear();
        self.providers_ui
            .inputs
            .model_search
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui.advanced_open = false;
        self.providers_ui.reveal_key = false;
        self.providers_ui.error = None;
        self.providers_ui.notice = None;
        self.providers_ui.add_model_open = false;
        self.providers_ui.custom_open = false;
        self.providers_ui.delete_confirm = false;
        self.providers_ui.show_all_models = false;
        self.providers_ui.reset_custom_fetched(cx);
        self.providers_ui.clear_key_inputs(cx);
        self.providers_ui.sync_selected_fields(cx);
        cx.notify();
    }

    fn toggle_reveal_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.providers_ui.reveal_key {
            let plain = self.providers_ui.inputs.api_key_plain.read(cx).content.to_string();
            self.providers_ui
                .inputs
                .api_key
                .update(cx, |input, cx| input.set_text(&plain, cx));
            self.providers_ui
                .inputs
                .api_key_plain
                .update(cx, |input, cx| input.set_content(String::new(), cx));
        } else {
            let masked = self.providers_ui.inputs.api_key.read(cx).value().to_owned();
            self.providers_ui
                .inputs
                .api_key_plain
                .update(cx, |input, cx| input.set_content(masked, cx));
        }
        self.providers_ui.reveal_key = !self.providers_ui.reveal_key;
        let handle = if self.providers_ui.reveal_key {
            self.providers_ui.inputs.api_key_plain.read(cx).focus_handle.clone()
        } else {
            self.providers_ui.inputs.api_key.read(cx).focus_handle.clone()
        };
        window.focus(&handle, cx);
        cx.notify();
    }

    fn save_provider_api_key(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.providers_ui.selected.clone() else {
            return;
        };
        let key = self.providers_ui.api_key_draft(cx).trim().to_owned();
        if key.is_empty() {
            self.providers_ui.error = Some(tr("API key is required.").to_owned());
            self.providers_ui.notice = None;
            cx.notify();
            return;
        }
        match providers::save_provider_at(
            &self.provider_dir(),
            &id,
            ProviderUpdate {
                api_key: ApiKeyChange::Set(key),
                ..Default::default()
            },
        ) {
            Ok(()) => {
                self.providers_ui.clear_key_inputs(cx);
                self.providers_ui.reveal_key = false;
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(tr("API key saved.").to_owned());
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                self.providers_ui.notice = None;
                cx.notify();
            }
        }
    }

    fn clear_provider_api_key(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.providers_ui.selected.clone() else {
            return;
        };
        match providers::save_provider_at(
            &self.provider_dir(),
            &id,
            ProviderUpdate {
                api_key: ApiKeyChange::Clear,
                ..Default::default()
            },
        ) {
            Ok(()) => {
                self.providers_ui.clear_key_inputs(cx);
                self.providers_ui.reveal_key = false;
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(tr("Credentials cleared.").to_owned());
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                self.providers_ui.notice = None;
                cx.notify();
            }
        }
    }

    fn toggle_provider_enabled(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        match providers::set_provider_enabled_at(
            &self.provider_dir(),
            &provider.id,
            !provider.enabled,
        ) {
            Ok(()) => {
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(if provider.enabled {
                    tr("Provider disabled.").to_owned()
                } else {
                    tr("Provider enabled.").to_owned()
                });
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                cx.notify();
            }
        }
    }

    fn save_provider_advanced(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        let base_url = self.providers_ui.inputs.base_url.read(cx).content.trim().to_owned();
        let api = self.providers_ui.inputs.api_type.read(cx).content.trim().to_owned();
        let name = self
            .providers_ui
            .inputs
            .provider_name
            .read(cx)
            .content
            .trim()
            .to_owned();
        match providers::save_provider_at(
            &self.provider_dir(),
            &provider.id,
            ProviderUpdate {
                name: Some(name),
                base_url: Some(base_url),
                api: Some(api),
                ..Default::default()
            },
        ) {
            Ok(()) => {
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(tr("Provider settings saved.").to_owned());
                self.reload_provider_settings(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                self.providers_ui.notice = None;
                cx.notify();
            }
        }
    }

    fn reset_provider_advanced(&mut self, cx: &mut Context<Self>) {
        self.providers_ui
            .inputs
            .provider_name
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui
            .inputs
            .base_url
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui
            .inputs
            .api_type
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.save_provider_advanced(cx);
    }

    fn open_custom_provider(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.custom_open = true;
        self.providers_ui.add_model_open = false;
        self.providers_ui.advanced_open = false;
        self.providers_ui.delete_confirm = false;
        self.providers_ui.error = None;
        self.providers_ui.notice = None;
        self.providers_ui.reset_custom_fetched(cx);
        self.providers_ui.custom = CustomForm {
            api: "openai-completions".into(),
            enabled: true,
            ..Default::default()
        };
        self.providers_ui
            .inputs
            .custom_id
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui
            .inputs
            .custom_name
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui
            .inputs
            .custom_base_url
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui
            .inputs
            .custom_api
            .update(cx, |input, cx| input.set_content("openai-completions".into(), cx));
        self.providers_ui
            .inputs
            .custom_model_ids
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        self.providers_ui
            .inputs
            .custom_api_key
            .update(cx, |input, cx| input.clear(cx));
        cx.notify();
    }

    fn cancel_custom_provider(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.custom_open = false;
        self.providers_ui.error = None;
        self.providers_ui.reset_custom_fetched(cx);
        self.providers_ui
            .inputs
            .custom_api_key
            .update(cx, |input, cx| input.clear(cx));
        cx.notify();
    }

    fn add_custom_provider(&mut self, cx: &mut Context<Self>) {
        let form = self.providers_ui.custom.clone();
        let mut models: Vec<FetchedModel> = form
            .model_ids
            .split(|ch: char| ch == ',' || ch.is_whitespace())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| FetchedModel {
                id: id.to_owned(),
                name: id.to_owned(),
                context_window: None,
                max_tokens: None,
                reasoning: false,
                vision: false,
            })
            .collect();
        for model in &self.providers_ui.custom_fetched {
            if self.providers_ui.custom_selected.contains(&model.id)
                && !models.iter().any(|existing| existing.id == model.id)
            {
                models.push(model.clone());
            }
        }
        let api_key = {
            let input = self.providers_ui.inputs.custom_api_key.read(cx);
            (!input.content_empty()).then(|| input.value().to_owned())
        };
        match providers::add_custom_provider_at(
            &self.provider_dir(),
            NewProvider {
                id: form.id,
                name: form.name,
                base_url: form.base_url,
                api: form.api,
                api_key,
                models,
                enabled: form.enabled,
            },
        ) {
            Ok(id) => {
                self.providers_ui.custom_open = false;
                self.providers_ui.selected = Some(id);
                self.providers_ui.error = None;
                self.providers_ui.reset_custom_fetched(cx);
                self.providers_ui.notice = Some(tr("Custom provider added.").to_owned());
                self.providers_ui
                    .inputs
                    .custom_api_key
                    .update(cx, |input, cx| input.clear(cx));
                self.reload_provider_settings(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                self.providers_ui.notice = None;
                cx.notify();
            }
        }
    }

    fn request_delete_custom_provider(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.delete_confirm = true;
        self.providers_ui.error = None;
        self.providers_ui.notice = None;
        cx.notify();
    }

    fn cancel_delete_custom_provider(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.delete_confirm = false;
        cx.notify();
    }

    fn delete_custom_provider(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        if !provider.custom {
            return;
        }
        match providers::delete_custom_provider_at(&self.provider_dir(), &provider.id) {
            Ok(()) => {
                self.providers_ui.selected = None;
                self.providers_ui.delete_confirm = false;
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(tr("Custom provider deleted.").to_owned());
                self.reload_provider_settings(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                self.providers_ui.notice = None;
                cx.notify();
            }
        }
    }

    fn open_add_model(&mut self, model: Option<&ProviderModelView>, cx: &mut Context<Self>) {
        self.providers_ui.add_model_open = true;
        self.providers_ui.custom_open = false;
        self.providers_ui.error = None;
        self.providers_ui.notice = None;
        let form = match model {
            Some(model) => AddModelForm {
                editing_id: Some(model.id.clone()),
                id: model.id.clone(),
                name: model.name.clone(),
                context_window: model
                    .context_window
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                max_tokens: model
                    .max_tokens
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                api: model.api.clone(),
                reasoning: model.reasoning,
                vision: model.vision,
            },
            None => AddModelForm::default(),
        };
        self.providers_ui.set_text_field(Field::AddModelId, form.id.clone(), cx);
        self.providers_ui
            .set_text_field(Field::AddModelName, form.name.clone(), cx);
        self.providers_ui
            .set_text_field(Field::AddModelContext, form.context_window.clone(), cx);
        self.providers_ui
            .set_text_field(Field::AddModelMax, form.max_tokens.clone(), cx);
        self.providers_ui
            .set_text_field(Field::AddModelApi, form.api.clone(), cx);
        self.providers_ui.add_model = form;
        cx.notify();
    }

    fn close_add_model(&mut self, cx: &mut Context<Self>) {
        self.providers_ui.add_model_open = false;
        self.providers_ui.add_model = AddModelForm::default();
        self.providers_ui.error = None;
        cx.notify();
    }

    fn save_model(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        let form = self.providers_ui.add_model.clone();
        let id = form.editing_id.clone().unwrap_or_else(|| {
            self.providers_ui
                .inputs
                .add_model_id
                .read(cx)
                .content
                .trim()
                .to_owned()
        });
        let name = self
            .providers_ui
            .inputs
            .add_model_name
            .read(cx)
            .content
            .trim()
            .to_owned();
        let context_text = self
            .providers_ui
            .inputs
            .add_model_context
            .read(cx)
            .content
            .to_string();
        let max_text = self
            .providers_ui
            .inputs
            .add_model_max
            .read(cx)
            .content
            .to_string();
        let context_window = match parse_optional_u64_checked(&context_text) {
            Ok(value) => value,
            Err(()) => {
                self.providers_ui.error = Some(
                    tr("Context window must be a positive number.").to_owned(),
                );
                self.providers_ui.notice = None;
                cx.notify();
                return;
            }
        };
        let max_tokens = match parse_optional_u64_checked(&max_text) {
            Ok(value) => value,
            Err(()) => {
                self.providers_ui.error =
                    Some(tr("Max tokens must be a positive number.").to_owned());
                self.providers_ui.notice = None;
                cx.notify();
                return;
            }
        };
        let api = self
            .providers_ui
            .inputs
            .add_model_api
            .read(cx)
            .content
            .trim()
            .to_owned();
        match providers::add_model_at(
            &self.provider_dir(),
            &provider.id,
            NewModel {
                id,
                name,
                context_window,
                max_tokens,
                reasoning: form.reasoning,
                vision: form.vision,
                api: (!api.is_empty()).then_some(api),
            },
        ) {
            Ok(()) => {
                self.providers_ui.add_model_open = false;
                self.providers_ui.add_model = AddModelForm::default();
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(tr("Model saved.").to_owned());
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                self.providers_ui.notice = None;
                cx.notify();
            }
        }
    }

    fn remove_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        match providers::remove_model_at(&self.provider_dir(), &provider.id, &model_id) {
            Ok(()) => {
                self.providers_ui.error = None;
                self.providers_ui.notice = Some(tr("Model removed.").to_owned());
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                cx.notify();
            }
        }
    }

    fn toggle_model_enabled(&mut self, model_id: String, enabled: bool, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        match providers::set_model_enabled_at(
            &self.provider_dir(),
            &provider.id,
            &model_id,
            enabled,
        ) {
            Ok(()) => {
                self.providers_ui.error = None;
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                cx.notify();
            }
        }
    }

    fn set_all_models_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(provider) = self.providers_ui.selected_view().cloned() else {
            return;
        };
        let model_ids = self
            .filtered_models(&provider)
            .into_iter()
            .map(|model| model.id.clone())
            .collect::<Vec<_>>();
        match providers::set_all_models_enabled_at(
            &self.provider_dir(),
            &provider.id,
            &model_ids,
            enabled,
        ) {
            Ok(()) => {
                self.providers_ui.error = None;
                self.reload_provider_settings_keep_drafts(cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.providers_ui.error = Some(error);
                cx.notify();
            }
        }
    }

    fn filtered_models(&self, provider: &ProviderView) -> Vec<ProviderModelView> {
        let query = self.providers_ui.model_search.trim().to_ascii_lowercase();
        provider
            .models
            .iter()
            .filter(|model| {
                query.is_empty()
                    || model.id.to_ascii_lowercase().contains(&query)
                    || model.name.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    }

    /// Whether the open name/endpoint form differs from the saved provider.
    fn provider_advanced_dirty(&self, provider: &ProviderView, cx: &App) -> bool {
        let name_draft = self
            .providers_ui
            .inputs
            .provider_name
            .read(cx)
            .content
            .trim()
            .to_owned();
        let base_draft = self
            .providers_ui
            .inputs
            .base_url
            .read(cx)
            .content
            .trim()
            .to_owned();
        let api_draft = self
            .providers_ui
            .inputs
            .api_type
            .read(cx)
            .content
            .trim()
            .to_owned();
        let effective_name = if name_draft.is_empty() {
            if provider.builtin {
                providers::catalog_provider(&provider.id)
                    .map(|catalog| catalog.name.clone())
                    .unwrap_or_default()
            } else {
                provider.id.clone()
            }
        } else {
            name_draft
        };
        let effective_base = if base_draft.is_empty() && provider.builtin {
            provider.default_base_url.clone()
        } else {
            base_draft
        };
        let effective_api = if api_draft.is_empty() && provider.builtin {
            provider.default_api.clone()
        } else {
            api_draft
        };
        effective_name != provider.name
            || effective_base.trim_end_matches('/') != provider.base_url.trim_end_matches('/')
            || effective_api != provider.api
    }

    pub(super) fn request_pi_reload(&mut self, cx: &mut Context<Self>) {
        let sessions = self
            .slots
            .iter()
            .filter(|slot| !slot.closing)
            .map(|slot| slot.panel.read(cx).session_id.clone())
            .collect::<Vec<_>>();
        for session_id in sessions {
            self.bridge.send(Command::RefreshRuntime { session_id });
        }
    }

    pub(super) fn render_providers_settings_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let settings = &state.settings;
        let query = state.search.trim().to_ascii_lowercase();
        let providers = settings
            .providers
            .iter()
            .filter(|provider| {
                if !query.is_empty() {
                    // Search reaches every provider regardless of the browse tab.
                    return provider.id.to_ascii_lowercase().contains(&query)
                        || provider.name.to_ascii_lowercase().contains(&query);
                }
                match state.filter {
                    ProviderListFilter::All => true,
                    ProviderListFilter::Configured => provider.configured || provider.custom,
                    ProviderListFilter::Custom => provider.custom,
                }
            })
            .collect::<Vec<_>>();

        let mut root = div()
            .id("provider-settings")
            .debug_selector(|| "provider-settings".into())
            .flex()
            .flex_col()
            .gap_4()
            .h_full()
            .min_h_0();

        root = root.child(
            div()
                .flex_none()
                .flex()
                .items_start()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.TEXT)
                                .child(tr("Providers")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.TEXT_DIM)
                                .child(tr("Manage API keys, endpoints, and models for Pi.")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .id("provider-refresh")
                                .debug_selector(|| "provider-refresh".into())
                                .flex_none()
                                .px_4()
                                .py_2()
                                .rounded_full()
                                .cursor_pointer()
                                .bg(theme.TOOL_BG)
                                .text_size(px(11.0))
                                .text_color(theme.TEXT)
                                .hover(|el| el.bg(theme.HEADER_BG))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.refresh_provider_settings(cx);
                                }))
                                .child(tr("Refresh")),
                        )
                        .child(
                            div()
                                .id("provider-add-custom")
                                .debug_selector(|| "provider-add-custom".into())
                                .flex_none()
                                .px_4()
                                .py_2()
                                .rounded_full()
                                .cursor_pointer()
                                .bg(theme.ACCENT)
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.canvas_ink())
                                .hover(|el| el.opacity(0.9))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_custom_provider(cx);
                                }))
                                .child(tr("Add custom provider")),
                        ),
                ),
        );

        if let Some(error) = &settings.error {
            root = root.child(self.provider_banner(error, true));
        }
        if let Some(error) = &state.error {
            root = root.child(self.provider_banner(error, true));
        }
        if let Some(notice) = &state.notice {
            root = root.child(self.provider_banner(notice, false));
        }

        let mut columns = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_4()
            .child(self.render_provider_list(&providers, cx));

        if state.custom_open {
            columns = columns.child(self.render_custom_provider_form(cx));
        } else if let Some(provider) = state.selected_view() {
            columns = columns.child(self.render_provider_detail(provider, cx));
        } else {
            columns = columns.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(theme.TEXT_DIM)
                    .child(tr("Select a provider to configure it.")),
            );
        }
        root = root.child(columns);
        root.into_any_element()
    }

    fn provider_banner(&self, message: &str, error: bool) -> AnyElement {
        let theme = Theme::global();
        div()
            .flex_none()
            .px_4()
            .py_2()
            .rounded_full()
            .bg(if error {
                theme.ACCENT_DIM
            } else {
                theme.TOOL_BG
            })
            .text_size(px(11.0))
            .text_color(if error { theme.ACCENT } else { theme.TEXT_DIM })
            .child(message.to_owned())
            .into_any_element()
    }

    fn render_provider_list(
        &self,
        providers: &[&ProviderView],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let query = state.search.trim();
        let all_count = state.settings.providers.len();
        let configured_count = state
            .settings
            .providers
            .iter()
            .filter(|provider| provider.configured || provider.custom)
            .count();
        let custom_count = state
            .settings
            .providers
            .iter()
            .filter(|provider| provider.custom)
            .count();
        let mut list = div()
            .id("provider-list")
            .debug_selector(|| "provider-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();
        if providers.is_empty() {
            let message = if !query.is_empty() {
                tr("No providers match this search.").to_owned()
            } else {
                match state.filter {
                    ProviderListFilter::Configured => {
                        tr("No providers are configured yet.").to_owned()
                    }
                    ProviderListFilter::Custom => tr("No custom providers yet.").to_owned(),
                    ProviderListFilter::All => tr("No providers match this search.").to_owned(),
                }
            };
            list = list.child(
                div()
                    .p_4()
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .child(message),
            );
        }
        for (index, provider) in providers.iter().enumerate() {
            let selected = state.selected.as_deref() == Some(provider.id.as_str());
            let id = provider.id.clone();
            let name = provider.name.clone();
            let configured = provider.configured;
            let enabled = provider.enabled;
            let custom = provider.custom;
            let logo = provider_logo(provider);
            list = list.child(
                div()
                    .id(("provider-item", index))
                    .debug_selector({
                        let id = provider.id.clone();
                        move || format!("provider-item-{}", id)
                    })
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if selected {
                        theme.ACCENT_DIM
                    } else {
                        theme.TOOL_BG
                    })
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.select_provider(id.clone(), cx);
                    }))
                    .child(logo)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(if selected {
                                        theme.ACCENT
                                    } else if enabled {
                                        theme.TEXT
                                    } else {
                                        theme.TEXT_DIM
                                    })
                                    .child(name),
                            )
                            .when(custom, |el| el.child(self.small_pill(tr("Custom")))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.0))
                            .text_color(if configured {
                                theme.ACCENT
                            } else {
                                theme.TEXT_FAINT
                            })
                            .child(if configured {
                                tr("Connected")
                            } else {
                                tr("Not configured")
                            }),
                    ),
            );
        }
        let filter_row = div()
            .id("provider-filter-row")
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .children([
                (ProviderListFilter::All, all_count),
                (ProviderListFilter::Configured, configured_count),
                (ProviderListFilter::Custom, custom_count),
            ]
            .map(|(filter, count)| {
                let selected = state.filter == filter && query.is_empty();
                div()
                    .id(format!("provider-filter-{}", filter.id()))
                    .debug_selector(move || format!("provider-filter-{}", filter.id()))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .py_1p5()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if selected {
                        theme.ACCENT_DIM
                    } else {
                        theme.TOOL_BG
                    })
                    .text_size(px(10.0))
                    .text_color(if selected { theme.ACCENT } else { theme.TEXT_DIM })
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.providers_ui.filter = filter;
                        cx.notify();
                    }))
                    .child(format!("{} {}", tr(filter.label()), count))
            }));
        div()
            .id("provider-list-column")
            .debug_selector(|| "provider-list-column".into())
            .w(px(PROVIDER_LIST_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .min_h_0()
            .child(self.pill_text_input(
                "provider-search",
                state.inputs.search.clone(),
                cx,
            ))
            .child(filter_row)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    // The bordered box must be a bounded flex column, or the
                    // list inside grows to every provider row and is clipped
                    // by the settings dialog.
                    .flex()
                    .flex_col()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.PANEL_BG)
                    .p_3()
                    .child(list),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_FAINT)
                    .child(tr("Missing a provider? Add a custom provider for any OpenAI- or Anthropic-compatible API, or install a Pi extension.")),
            )
            .into_any_element()
    }

    fn render_provider_detail(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let mut detail = div()
            .id("provider-detail")
            .debug_selector(|| "provider-detail".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.PANEL_BG)
            .p_4();

        let editable = provider.builtin || provider.custom;
        detail = detail.child(self.render_provider_header(provider, cx));
        if editable {
            detail = detail.child(self.render_provider_advanced_toggle(provider, cx));
            if state.advanced_open {
                detail = detail.child(self.render_provider_advanced_fields(provider, cx));
            }
        } else {
            detail = detail.child(
                div()
                    .flex_none()
                    .p_4()
                    .rounded_xl()
                    .bg(theme.TEXT.opacity(0.02))
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .child(tr(
                        "This provider comes from a Pi extension. Its endpoint and model list are managed there.",
                    )),
            );
        }
        detail = detail.child(self.render_provider_api_key(provider, cx));
        if provider.oauth_available {
            detail = detail.child(self.render_provider_oauth(provider, cx));
        }
        if editable {
            detail = detail.child(self.render_provider_models(provider, cx));
            if state.add_model_open {
                detail = detail.child(self.render_add_model_form(provider, cx));
            }
        }
        if provider.custom {
            detail = detail.child(if state.delete_confirm {
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.ACCENT)
                    .bg(theme.ACCENT_DIM)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(tr("Delete provider?")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT_DIM)
                                    .child(tr(
                                        "Delete this provider? Its saved API key and model overrides will be removed.",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_3()
                            .child(
                                div()
                                    .id("provider-delete-cancel")
                                    .debug_selector(|| "provider-delete-cancel".into())
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.cancel_delete_custom_provider(cx);
                                    }))
                                    .child(tr("Cancel")),
                            )
                            .child(
                                div()
                                    .id("provider-delete-confirm")
                                    .debug_selector(|| "provider-delete-confirm".into())
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.ACCENT)
                                    .text_size(px(11.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.canvas_ink())
                                    .hover(|el| el.opacity(0.9))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.delete_custom_provider(cx);
                                    }))
                                    .child(tr("Delete provider")),
                            ),
                    )
            } else {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.TEXT.opacity(0.02))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(tr("Remove provider")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT_DIM)
                                    .child(tr(
                                        "Removes this custom provider and its saved API key and model overrides.",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("provider-delete")
                            .debug_selector(|| "provider-delete".into())
                            .flex_none()
                            .px_4()
                            .py_2()
                            .rounded_full()
                            .cursor_pointer()
                            .border_1()
                            .border_color(theme.PANEL_BORDER)
                            .text_size(px(11.0))
                            .text_color(theme.TEXT)
                            .hover(|el| el.bg(theme.TOOL_BG))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.request_delete_custom_provider(cx);
                            }))
                            .child(tr("Delete provider")),
                    )
            });
        }
        detail.into_any_element()
    }

    fn render_provider_header(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let enabled = provider.enabled;
        let custom = provider.custom;
        let subtitle = if provider.custom {
            provider.base_url.clone()
        } else if provider.builtin {
            if provider.base_url.is_empty() {
                tr("Built-in Pi provider").to_owned()
            } else {
                provider.base_url.clone()
            }
        } else {
            tr("Provided by a Pi extension").to_owned()
        };
        div()
            .flex_none()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(18.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(provider.name.clone()),
                            )
                            .child(if enabled {
                                self.status_pill(tr("Enabled"), true)
                            } else {
                                self.status_pill(tr("Disabled"), false)
                            })
                            .when(custom, |el| el.child(self.small_pill(tr("Custom")))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.TEXT_DIM)
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_FAINT)
                            .child(provider.id.clone()),
                    )
                    .child(self.toggle_switch(
                        "provider-enabled-toggle",
                        enabled,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_provider_enabled(cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_provider_advanced_toggle(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let open = self.providers_ui.advanced_open;
        let dirty = self.provider_advanced_dirty(provider, cx);
        div()
            .id("provider-advanced-toggle")
            .debug_selector(|| "provider-advanced-toggle".into())
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .px_4()
            .py_2()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.TOOL_BG)
            .cursor_pointer()
            .hover(|el| el.bg(theme.HEADER_BG))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.providers_ui.advanced_open = !this.providers_ui.advanced_open;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        gpui::svg()
                            .data(include_bytes!("../../../assets/icons/plug.svg"))
                            .size(px(14.0))
                            .text_color(theme.TEXT_DIM),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.TEXT)
                            .child(tr("Name & endpoint")),
                    )
                    .child(self.small_pill(tr("Advanced"))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(dirty, |el| el.child(self.status_pill(tr("Unsaved changes"), true)))
                    .when(provider.base_url != provider.default_base_url && provider.builtin, |el| {
                        el.child(self.small_pill(tr("Overridden")))
                    })
                    .child(
                        gpui::svg()
                            .data(if open {
                                include_bytes!("../../../assets/icons/arrow-down.svg")
                            } else {
                                include_bytes!("../../../assets/icons/arrow-right.svg")
                            })
                            .size(px(12.0))
                            .text_color(theme.TEXT_DIM),
                    ),
            )
            .into_any_element()
    }

    fn render_provider_advanced_fields(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let mut fields = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.TEXT.opacity(0.02));
        fields = fields.child(self.labelled_input(
            "provider-name-field",
            tr("Display name"),
            self.providers_ui.inputs.provider_name.clone(),
            cx,
        ));
        if provider.builtin
            && let Some(catalog) = providers::catalog_provider(&provider.id)
            && provider.name != catalog.name
        {
            fields = fields.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_FAINT)
                    .child(tr_fmt("Default: {}", &[&catalog.name])),
            );
        }
        fields = fields.child(self.labelled_input(
            "provider-base-url-field",
            tr("Base URL"),
            self.providers_ui.inputs.base_url.clone(),
            cx,
        ));
        if provider.builtin && !provider.default_base_url.is_empty() {
            fields = fields.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_FAINT)
                    .child(tr_fmt(
                        "Default: {}",
                        &[&provider.default_base_url],
                    )),
            );
        }
        fields = fields.child(self.labelled_input(
            "provider-api-field",
            tr("API type"),
            self.providers_ui.inputs.api_type.clone(),
            cx,
        ));
        if provider.builtin && !provider.default_api.is_empty() {
            fields = fields.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_FAINT)
                    .child(tr_fmt("Default: {}", &[&provider.default_api])),
            );
        }
        let mut actions = div().flex().items_center().flex_wrap().gap_3();
        if self.provider_advanced_dirty(provider, cx) {
            actions = actions.child(self.status_pill(tr("Unsaved changes"), true));
        }
        actions = actions.child(
            div()
                .id("provider-advanced-save")
                .debug_selector(|| "provider-advanced-save".into())
                .px_4()
                .py_2()
                .rounded_full()
                .cursor_pointer()
                .bg(theme.ACCENT)
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.canvas_ink())
                .hover(|el| el.opacity(0.9))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.save_provider_advanced(cx);
                }))
                .child(tr("Save")),
        );
        if provider.builtin {
            actions = actions.child(
                div()
                    .id("provider-advanced-reset")
                    .debug_selector(|| "provider-advanced-reset".into())
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme.TOOL_BG)
                    .text_size(px(11.0))
                    .text_color(theme.TEXT)
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.reset_provider_advanced(cx);
                    }))
                    .child(tr("Restore default")),
            );
        }
        if let Some(docs_url) = &provider.docs_url {
            let url = docs_url.clone();
            actions = actions.child(
                div()
                    .id("provider-docs")
                    .debug_selector(|| "provider-docs".into())
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme.TOOL_BG)
                    .text_size(px(11.0))
                    .text_color(theme.TEXT)
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url);
                    }))
                    .child(tr("Documentation")),
            );
        }
        fields.child(actions).into_any_element()
    }

    fn render_provider_api_key(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let mut section = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.TEXT.opacity(0.02))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.TEXT)
                            .child(provider.api_key_label.clone()),
                    )
                    .when_some(provider.key_source_detail.clone(), |el, detail| {
                        el.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.TEXT_FAINT)
                                .child(detail),
                        )
                    }),
            );

        let input: AnyElement = if state.reveal_key {
            state.inputs.api_key_plain.clone().into_any_element()
        } else {
            state.inputs.api_key.clone().into_any_element()
        };
        let mut field_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .h(px(FIELD_HEIGHT))
                    .px_3()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.TEXT.opacity(0.04))
                    .flex()
                    .items_center()
                    .child(input),
            )
            .child(
                div()
                    .id("provider-key-reveal")
                    .debug_selector(|| "provider-key-reveal".into())
                    .flex_none()
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme.TOOL_BG)
                    .text_size(px(11.0))
                    .text_color(theme.TEXT)
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_reveal_key(window, cx);
                    }))
                    .child(if state.reveal_key {
                        tr("Hide")
                    } else {
                        tr("Show")
                    }),
            )
            .child(
                div()
                    .id("provider-key-save")
                    .debug_selector(|| "provider-key-save".into())
                    .flex_none()
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme.ACCENT)
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.canvas_ink())
                    .hover(|el| el.opacity(0.9))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.save_provider_api_key(cx);
                    }))
                    .child(tr("Save")),
            );
        if provider.has_saved_key {
            field_row = field_row.child(
                div()
                    .id("provider-key-clear")
                    .debug_selector(|| "provider-key-clear".into())
                    .flex_none()
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme.TOOL_BG)
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.clear_provider_api_key(cx);
                    }))
                    .child(tr("Clear")),
            );
        }
        section = section.child(field_row);

        let status = match provider.key_source {
            KeySource::Stored => tr("Stored in auth.json").to_owned(),
            KeySource::Config => tr("Configured in models.json").to_owned(),
            KeySource::Env => tr("Provided by an environment variable").to_owned(),
            KeySource::OAuth => tr("Signed in with OAuth").to_owned(),
            KeySource::None => tr("No API key configured").to_owned(),
        };
        section = section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(if provider.configured {
                            theme.TEXT_DIM
                        } else {
                            theme.TEXT_FAINT
                        })
                        .child(status),
                )
                .when_some(provider.docs_url.clone(), |el, url| {
                    el.child(
                        div()
                            .id("provider-get-key")
                            .debug_selector(|| "provider-get-key".into())
                            .px_4()
                            .py_1p5()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.TOOL_BG)
                            .text_size(px(10.0))
                            .text_color(theme.TEXT)
                            .hover(|el| el.bg(theme.HEADER_BG))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.open_url(&url);
                            }))
                            .child(tr("Get an API key")),
                    )
                }),
        );
        if !provider.env_vars.is_empty() {
            section = section.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_FAINT)
                    .child(tr_fmt(
                        "Environment: {}",
                        &[&provider.env_vars.join(", ")],
                    )),
            );
        }
        section.into_any_element()
    }

    fn render_provider_oauth(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let oauth_name = provider
            .oauth_name
            .clone()
            .unwrap_or_else(|| tr("OAuth").to_owned());
        let login_label = provider
            .oauth_login_label
            .clone()
            .unwrap_or_else(|| oauth_name.clone());
        let configured = provider.oauth_configured;
        let command = crate::harness::pi_auth_login_command(&provider.id);
        let mut section = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.TEXT.opacity(0.02))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(login_label),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.TEXT_DIM)
                                    .child(oauth_name),
                            ),
                    )
                    .child(if configured {
                        self.status_pill(tr("Signed in"), true)
                    } else {
                        self.status_pill(tr("Not signed in"), false)
                    }),
            );
        if configured {
            section = section.child(
                div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .id("provider-oauth-clear")
                            .debug_selector(|| "provider-oauth-clear".into())
                            .px_4()
                            .py_2()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.TOOL_BG)
                            .text_size(px(11.0))
                            .text_color(theme.TEXT_DIM)
                            .hover(|el| el.bg(theme.HEADER_BG))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.clear_provider_api_key(cx);
                            }))
                            .child(tr("Sign out")),
                    ),
            );
        } else {
            let command_for_copy = command.clone();
            section = section
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme.TEXT_DIM)
                        .child(tr(
                            "Run this command in a terminal to sign in, then refresh this page.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_4()
                                .py_2()
                                .rounded_full()
                                .bg(theme.TOOL_BG)
                                .text_size(px(10.0))
                                .text_color(theme.TEXT_DIM)
                                .truncate()
                                .child(command),
                        )
                        .child(
                            div()
                                .id("provider-oauth-copy")
                                .debug_selector(|| "provider-oauth-copy".into())
                                .flex_none()
                                .px_4()
                                .py_2()
                                .rounded_full()
                                .cursor_pointer()
                                .bg(theme.TOOL_BG)
                                .text_size(px(11.0))
                                .text_color(theme.TEXT)
                                .hover(|el| el.bg(theme.HEADER_BG))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.write_to_clipboard(
                                        gpui::ClipboardItem::new_string(
                                            command_for_copy.clone(),
                                        ),
                                    );
                                }))
                                .child(tr("Copy")),
                        ),
                );
        }
        section.into_any_element()
    }

    fn render_provider_models(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let all_models = self.filtered_models(provider);
        let total = all_models.len();
        let capped = !state.show_all_models && total > MODEL_LIST_LIMIT;
        let models: Vec<ProviderModelView> = if capped {
            all_models[..MODEL_LIST_LIMIT].to_vec()
        } else {
            all_models
        };
        let mut section = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(tr("Models")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.TEXT_FAINT)
                                    .child(tr_fmt(
                                        "{} models",
                                        &[&provider.models.len().to_string()],
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .gap_3()
                            .child(
                                div()
                                    .id("provider-models-test")
                                    .debug_selector(|| "provider-models-test".into())
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(if state.testing {
                                        theme.TEXT_FAINT
                                    } else {
                                        theme.TEXT
                                    })
                                    .when(!state.testing, |el| {
                                        el.hover(|el| el.bg(theme.HEADER_BG)).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.providers_ui.test_saved_provider(cx);
                                            }),
                                        )
                                    })
                                    .child(if state.testing {
                                        tr("Testing…")
                                    } else {
                                        tr("Test")
                                    }),
                            )
                            .child(
                                div()
                                    .id("provider-models-fetch")
                                    .debug_selector(|| "provider-models-fetch".into())
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(if state.fetching {
                                        theme.TEXT_FAINT
                                    } else {
                                        theme.TEXT
                                    })
                                    .when(!state.fetching, |el| {
                                        el.hover(|el| el.bg(theme.HEADER_BG)).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.providers_ui.fetch_models(cx);
                                            }),
                                        )
                                    })
                                    .child(if state.fetching {
                                        tr("Fetching…")
                                    } else {
                                        tr("Fetch")
                                    }),
                            )
                            .child(
                                div()
                                    .id("provider-model-add")
                                    .debug_selector(|| "provider-model-add".into())
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.open_add_model(None, cx);
                                    }))
                                    .child(tr("Add model")),
                            ),
                    ),
            );

        section = section.child(self.pill_text_input(
            "provider-model-search",
            state.inputs.model_search.clone(),
            cx,
        ));

        if !models.is_empty() {
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_FAINT)
                            .child(if capped {
                                tr_fmt(
                                    "Showing first {} of {} models",
                                    &[
                                        &MODEL_LIST_LIMIT.to_string(),
                                        &total.to_string(),
                                    ],
                                )
                            } else {
                                tr_fmt("Showing {} models", &[&total.to_string()])
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .gap_3()
                            .when(total > MODEL_LIST_LIMIT, |el| {
                                el.child(
                                    div()
                                        .id("provider-models-toggle-all")
                                        .debug_selector(|| "provider-models-toggle-all".into())
                                        .px_3()
                                        .py_1p5()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(theme.TOOL_BG)
                                        .text_size(px(10.0))
                                        .text_color(theme.TEXT)
                                        .hover(|el| el.bg(theme.HEADER_BG))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.providers_ui.show_all_models =
                                                !this.providers_ui.show_all_models;
                                            cx.notify();
                                        }))
                                        .child(if state.show_all_models {
                                            tr("Show fewer").to_owned()
                                        } else {
                                            tr_fmt(
                                                "Show all {} models",
                                                &[&total.to_string()],
                                            )
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .id("provider-models-enable-all")
                                    .debug_selector(|| "provider-models-enable-all".into())
                                    .px_3()
                                    .py_1p5()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(10.0))
                                    .text_color(theme.TEXT)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_all_models_enabled(true, cx);
                                    }))
                                    .child(tr("Select all")),
                            )
                            .child(
                                div()
                                    .id("provider-models-disable-all")
                                    .debug_selector(|| "provider-models-disable-all".into())
                                    .px_3()
                                    .py_1p5()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(10.0))
                                    .text_color(theme.TEXT)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_all_models_enabled(false, cx);
                                    }))
                                    .child(tr("Clear all")),
                            ),
                    ),
            );
        }

        if models.is_empty() {
            let message = if provider.models.is_empty() {
                if provider.builtin {
                    tr(
                        "No model overrides yet. Pi's built-in catalog models are still available in the composer; fetch or add a model here to customize its metadata.",
                    )
                    .to_owned()
                } else {
                    tr("No models yet. Fetch them from the provider or add one manually.").to_owned()
                }
            } else {
                tr("No models match this search.").to_owned()
            };
            section = section.child(
                div()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.TEXT.opacity(0.02))
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .child(message),
            );
        }

        let mut rows = div().flex().flex_col().gap_3();
        for model in models {
            rows = rows.child(self.render_model_row(&model, cx));
        }
        section = section.child(rows);
        section.into_any_element()
    }

    fn render_model_row(
        &self,
        model: &ProviderModelView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let model_id = model.id.clone();
        let toggle_id = model.id.clone();
        let enabled = model.enabled;
        let custom = model.custom;
        let modified = model.modified;
        let mut meta = div().flex().flex_wrap().items_center().gap_1p5();
        if let Some(context) = model.context_window {
            meta = meta.child(self.small_pill(&format_context_window(context)));
        }
        if let Some(max_tokens) = model.max_tokens {
            meta = meta.child(self.small_pill(&tr_fmt(
                "{} out",
                &[&format_context_window(max_tokens)],
            )));
        }
        if model.reasoning {
            meta = meta.child(self.small_pill(tr("Reasoning")));
        }
        if model.vision {
            meta = meta.child(self.small_pill(tr("Vision")));
        }
        if custom {
            meta = meta.child(self.small_pill(tr("Custom")));
        }
        if modified {
            meta = meta.child(self.small_pill(tr("Modified")));
        }
        let edit_model = model.clone();
        div()
            .id(format!("provider-model-{}", model_id))
            .debug_selector({
                let model_id = model.id.clone();
                move || format!("provider-model-{}", model_id)
            })
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(if enabled {
                theme.TOOL_BG
            } else {
                theme.TEXT.opacity(0.02)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if enabled {
                                        theme.TEXT
                                    } else {
                                        theme.TEXT_DIM
                                    })
                                    .child(model.name.clone()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(10.0))
                                    .text_color(theme.TEXT_FAINT)
                                    .child(model.id.clone()),
                            ),
                    )
                    .child(meta),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id(format!("provider-model-edit-{}", model.id))
                            .debug_selector({
                                let model_id = model.id.clone();
                                move || format!("provider-model-edit-{}", model_id)
                            })
                            .px_3()
                            .py_1p5()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.TOOL_BG)
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_DIM)
                            .hover(|el| el.bg(theme.HEADER_BG))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_add_model(Some(&edit_model), cx);
                            }))
                            .child(tr("Edit")),
                    )
                    .when(custom || modified, |el| {
                        let model_id = model.id.clone();
                        el.child(
                            div()
                                .id(format!("provider-model-remove-{}", model_id))
                                .debug_selector({
                                    let model_id = model.id.clone();
                                    move || format!("provider-model-remove-{}", model_id)
                                })
                                .px_3()
                                .py_1p5()
                                .rounded_full()
                                .cursor_pointer()
                                .bg(theme.TOOL_BG)
                                .text_size(px(10.0))
                                .text_color(theme.TEXT_DIM)
                                .hover(|el| el.bg(theme.HEADER_BG))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_model(model_id.clone(), cx);
                                }))
                                .child(if modified && !custom {
                                    tr("Restore")
                                } else {
                                    tr("Remove")
                                }),
                        )
                    })
                    .child(self.toggle_switch(
                        format!("provider-model-toggle-{}", model_id),
                        enabled,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_model_enabled(toggle_id.clone(), !enabled, cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_add_model_form(
        &self,
        provider: &ProviderView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let editing = state.add_model.editing_id.is_some();
        let mut form = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER_FOCUS)
            .bg(theme.TEXT.opacity(0.03))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if editing {
                                tr("Edit model")
                            } else {
                                tr("Add model")
                            }),
                    )
                    .child(
                        div()
                            .id("provider-model-form-close")
                            .debug_selector(|| "provider-model-form-close".into())
                            .px_4()
                            .py_1p5()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.TOOL_BG)
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_DIM)
                            .hover(|el| el.bg(theme.HEADER_BG))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_add_model(cx);
                            }))
                            .child(tr("Cancel")),
                    ),
            );
        if let Some(id) = &state.add_model.editing_id {
            form = form.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_FAINT)
                    .child(tr_fmt("Model id: {}", &[id])),
            );
        } else {
            form = form.child(self.labelled_input(
                "provider-model-id-field",
                tr("Model id"),
                state.inputs.add_model_id.clone(),
                cx,
            ));
        }
        form = form
            .child(self.labelled_input(
                "provider-model-name-field",
                tr("Display name"),
                state.inputs.add_model_name.clone(),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div().flex_1().min_w_0().child(self.labelled_input(
                            "provider-model-context-field",
                            tr("Context window"),
                            state.inputs.add_model_context.clone(),
                            cx,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(self.labelled_input(
                            "provider-model-max-field",
                            tr("Max tokens"),
                            state.inputs.add_model_max.clone(),
                            cx,
                        )),
                    ),
            )
            .child(self.labelled_input(
                "provider-model-api-field",
                tr("API type (optional)"),
                state.inputs.add_model_api.clone(),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(self.checkbox(
                        "provider-model-reasoning",
                        tr("Reasoning"),
                        state.add_model.reasoning,
                        cx.listener(|this, _, _, cx| {
                            this.providers_ui.add_model.reasoning =
                                !this.providers_ui.add_model.reasoning;
                            cx.notify();
                        }),
                    ))
                    .child(self.checkbox(
                        "provider-model-vision",
                        tr("Vision"),
                        state.add_model.vision,
                        cx.listener(|this, _, _, cx| {
                            this.providers_ui.add_model.vision =
                                !this.providers_ui.add_model.vision;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_FAINT)
                            .child(tr_fmt("Provider: {}", &[&provider.id])),
                    )
                    .child(
                        div()
                            .id("provider-model-save")
                            .debug_selector(|| "provider-model-save".into())
                            .px_4()
                            .py_2()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.ACCENT)
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.canvas_ink())
                            .hover(|el| el.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.save_model(cx);
                            }))
                            .child(tr("Save")),
                    ),
            );
        form.into_any_element()
    }

    fn render_custom_provider_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::global();
        let state = &self.providers_ui;
        let form = div()
            .id("provider-custom-form")
            .debug_selector(|| "provider-custom-form".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.PANEL_BG)
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.TEXT)
                            .child(tr("Add custom provider")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT_DIM)
                                    .child(tr("Enable provider")),
                            )
                            .child(self.toggle_switch(
                                "provider-custom-enabled-toggle",
                                state.custom.enabled,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.providers_ui.custom.enabled =
                                        !this.providers_ui.custom.enabled;
                                    cx.notify();
                                }),
                            ))
                            .child(
                                div()
                                    .id("provider-custom-cancel")
                                    .debug_selector(|| "provider-custom-cancel".into())
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT_DIM)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.cancel_custom_provider(cx);
                                    }))
                                    .child(tr("Cancel")),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .child(tr(
                        "Custom providers are stored in models.json and appear in Pi after refreshing.",
                    )),
            )
            .child(self.labelled_input(
                "provider-custom-id-field",
                tr("Provider id"),
                state.inputs.custom_id.clone(),
                cx,
            ))
            .child(self.labelled_input(
                "provider-custom-name-field",
                tr("Display name"),
                state.inputs.custom_name.clone(),
                cx,
            ))
            .child(self.labelled_input(
                "provider-custom-base-url-field",
                tr("Base URL"),
                state.inputs.custom_base_url.clone(),
                cx,
            ))
            .child(self.labelled_input(
                "provider-custom-api-field",
                tr("API type"),
                state.inputs.custom_api.clone(),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_FAINT)
                            .child(tr("Presets:")),
                    )
                    .children(
                        [
                            "openai-completions",
                            "openai-responses",
                            "anthropic-messages",
                            "google-generative-ai",
                        ]
                        .into_iter()
                        .map(|api| {
                            let api_value = api.to_owned();
                            div()
                                .id(format!("provider-api-preset-{}", api))
                                .debug_selector(move || format!("provider-api-preset-{}", api))
                                .px_3()
                                .py_1p5()
                                .rounded_full()
                                .cursor_pointer()
                                .bg(theme.TOOL_BG)
                                .text_size(px(10.0))
                                .text_color(theme.TEXT_DIM)
                                .hover(|el| el.bg(theme.HEADER_BG))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.providers_ui.custom.api = api_value.clone();
                                    this.providers_ui.inputs.custom_api.update(
                                        cx,
                                        |input, cx| input.set_content(api_value.clone(), cx),
                                    );
                                    cx.notify();
                                }))
                                .child(api)
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.TEXT_DIM)
                            .child(tr("API key")),
                    )
                    .child(
                        div()
                            .h(px(FIELD_HEIGHT))
                            .px_3()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.PANEL_BORDER)
                            .bg(theme.TEXT.opacity(0.04))
                            .flex()
                            .items_center()
                            .child(state.inputs.custom_api_key.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.TEXT_DIM)
                            .child(tr("Model ids (comma separated)")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .id("provider-custom-models-field")
                                    .debug_selector(|| "provider-custom-models-field".into())
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(FIELD_HEIGHT))
                                    .px_3()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(theme.PANEL_BORDER)
                                    .bg(theme.TEXT.opacity(0.04))
                                    .flex()
                                    .items_center()
                                    .child(state.inputs.custom_model_ids.clone()),
                            )
                            .child(
                                div()
                                    .id("provider-custom-test")
                                    .debug_selector(|| "provider-custom-test".into())
                                    .flex_none()
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(if state.custom_testing {
                                        theme.TEXT_FAINT
                                    } else {
                                        theme.TEXT
                                    })
                                    .when(!state.custom_testing, |el| {
                                        el.hover(|el| el.bg(theme.HEADER_BG)).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.providers_ui.test_custom_provider(cx);
                                            }),
                                        )
                                    })
                                    .child(if state.custom_testing {
                                        tr("Testing…")
                                    } else {
                                        tr("Test")
                                    }),
                            )
                            .child(
                                div()
                                    .id("provider-custom-fetch")
                                    .debug_selector(|| "provider-custom-fetch".into())
                                    .flex_none()
                                    .px_4()
                                    .py_2()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(if state.custom_fetching {
                                        theme.TEXT_FAINT
                                    } else {
                                        theme.TEXT
                                    })
                                    .when(!state.custom_fetching, |el| {
                                        el.hover(|el| el.bg(theme.HEADER_BG)).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.providers_ui.fetch_custom_models(cx);
                                            }),
                                        )
                                    })
                                    .child(if state.custom_fetching {
                                        tr("Fetching…")
                                    } else {
                                        tr("Fetch")
                                    }),
                            ),
                    ),
            )
            .when_some(state.custom_status.clone(), |el, (message, error)| {
                el.child(
                    div()
                        .px_4()
                        .py_2()
                        .rounded_xl()
                        .bg(if error {
                            theme.ACCENT_DIM
                        } else {
                            theme.TOOL_BG
                        })
                        .text_size(px(11.0))
                        .text_color(if error { theme.ACCENT } else { theme.TEXT })
                        .child(message),
                )
            })
            .when(!state.custom_fetched.is_empty(), |el| {
                let query = state.custom_model_query.trim().to_ascii_lowercase();
                let filtered = state
                    .custom_fetched
                    .iter()
                    .filter(|model| {
                        query.is_empty()
                            || model.id.to_ascii_lowercase().contains(&query)
                            || model.name.to_ascii_lowercase().contains(&query)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let selected_count = state
                    .custom_fetched
                    .iter()
                    .filter(|model| state.custom_selected.contains(&model.id))
                    .count();
                let mut rows = div().flex().flex_col().gap_1p5();
                let shown = &filtered[..filtered.len().min(CUSTOM_MODEL_LIST_LIMIT)];
                for model in shown {
                    let toggle_id = model.id.clone();
                    let checked = state.custom_selected.contains(&model.id);
                    rows = rows.child(
                        div()
                            .id(format!("provider-custom-model-{}", model.id))
                            .debug_selector({
                                let id = model.id.clone();
                                move || format!("provider-custom-model-{}", id)
                            })
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .py_2()
                            .rounded_full()
                            .bg(if checked {
                                theme.TOOL_BG
                            } else {
                                theme.TEXT.opacity(0.02)
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(if checked {
                                                theme.TEXT
                                            } else {
                                                theme.TEXT_DIM
                                            })
                                            .child(model.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.0))
                                            .text_color(theme.TEXT_FAINT)
                                            .child(model.id.clone()),
                                    ),
                            )
                            .child(self.toggle_switch(
                                format!("provider-custom-model-toggle-{}", model.id),
                                checked,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.providers_ui.toggle_custom_model(toggle_id.clone(), cx);
                                }),
                            )),
                    );
                }
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(theme.PANEL_BORDER)
                        .bg(theme.TEXT.opacity(0.02))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.TEXT_DIM)
                                        .child(tr_fmt(
                                            "Selected {} of {}",
                                            &[
                                                &selected_count.to_string(),
                                                &state.custom_fetched.len().to_string(),
                                            ],
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div()
                                                .id("provider-custom-models-select-all")
                                                .debug_selector(|| {
                                                    "provider-custom-models-select-all".into()
                                                })
                                                .px_3()
                                                .py_1p5()
                                                .rounded_full()
                                                .cursor_pointer()
                                                .bg(theme.TOOL_BG)
                                                .text_size(px(10.0))
                                                .text_color(theme.TEXT)
                                                .hover(|el| el.bg(theme.HEADER_BG))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.providers_ui.select_all_custom_models(cx);
                                                }))
                                                .child(tr("Select all")),
                                        )
                                        .child(
                                            div()
                                                .id("provider-custom-models-invert")
                                                .debug_selector(|| {
                                                    "provider-custom-models-invert".into()
                                                })
                                                .px_3()
                                                .py_1p5()
                                                .rounded_full()
                                                .cursor_pointer()
                                                .bg(theme.TOOL_BG)
                                                .text_size(px(10.0))
                                                .text_color(theme.TEXT)
                                                .hover(|el| el.bg(theme.HEADER_BG))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.providers_ui.invert_custom_selection(cx);
                                                }))
                                                .child(tr("Invert selection")),
                                        ),
                                ),
                        )
                        .child(self.pill_text_input(
                            "provider-custom-model-search",
                            state.inputs.custom_model_search.clone(),
                            cx,
                        ))
                        .when(filtered.len() > CUSTOM_MODEL_LIST_LIMIT, |el| {
                            el.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.TEXT_FAINT)
                                    .child(tr_fmt(
                                        "Showing first {} of {} models; search to narrow the list.",
                                        &[
                                            &CUSTOM_MODEL_LIST_LIMIT.to_string(),
                                            &filtered.len().to_string(),
                                        ],
                                    )),
                            )
                        })
                        .child(
                            div()
                                .id("provider-custom-model-list")
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .max_h(px(300.0))
                                .overflow_y_scroll()
                                .child(rows),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .id("provider-custom-save")
                            .debug_selector(|| "provider-custom-save".into())
                            .px_4()
                            .py_2()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.ACCENT)
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.canvas_ink())
                            .hover(|el| el.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.add_custom_provider(cx);
                            }))
                            .child(tr("Add provider")),
                    ),
            );
        form.into_any_element()
    }

    fn pill_text_input(
        &self,
        id: &'static str,
        input: Entity<PromptInput>,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        div()
            .id(id)
            .debug_selector(move || format!("{id}-field"))
            .flex_none()
            .h(px(FIELD_HEIGHT))
            .px_3()
            .rounded_full()
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .bg(theme.TEXT.opacity(0.04))
            .flex()
            .items_center()
            .child(input)
            .into_any_element()
    }

    fn labelled_input(
        &self,
        id: &'static str,
        label: &str,
        input: Entity<PromptInput>,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .min_w_0()
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .id(id)
                    .debug_selector(move || format!("{id}-field"))
                    .h(px(FIELD_HEIGHT))
                    .px_3()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.TEXT.opacity(0.04))
                    .flex()
                    .items_center()
                    .child(input),
            )
            .into_any_element()
    }

    fn small_pill(&self, label: &str) -> AnyElement {
        let theme = Theme::global();
        div()
            .flex_none()
            .px_3()
            .py_1()
            .rounded_full()
            .bg(theme.TEXT.opacity(0.06))
            .text_size(px(10.0))
            .text_color(theme.TEXT_DIM)
            .child(label.to_owned())
            .into_any_element()
    }

    fn status_pill(&self, label: &str, active: bool) -> AnyElement {
        let theme = Theme::global();
        div()
            .flex_none()
            .px_3()
            .py_1()
            .rounded_full()
            .bg(if active {
                theme.ACCENT_DIM
            } else {
                theme.TEXT.opacity(0.06)
            })
            .text_size(px(10.0))
            .text_color(if active { theme.ACCENT } else { theme.TEXT_DIM })
            .child(label.to_owned())
            .into_any_element()
    }

    fn toggle_switch(
        &self,
        id: impl Into<gpui::ElementId>,
        on: bool,
        listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let theme = Theme::global();
        div()
            .id(id)
            .debug_selector(|| "provider-toggle".into())
            .flex_none()
            .w(px(40.0))
            .h(px(22.0))
            .p(px(2.0))
            .rounded_full()
            .flex()
            .items_center()
            .when(on, |el| el.justify_end())
            .when(!on, |el| el.justify_start())
            .bg(if on { theme.ACCENT } else { theme.TEXT.opacity(0.14) })
            .cursor_pointer()
            .hover(|el| el.opacity(0.85))
            .on_click(listener)
            .child(
                div()
                    .size(px(18.0))
                    .rounded_full()
                    .bg(theme.PANEL_BG),
            )
            .into_any_element()
    }

    fn checkbox(
        &self,
        id: &'static str,
        label: &str,
        checked: bool,
        listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let theme = Theme::global();
        div()
            .id(id)
            .debug_selector(move || format!("{id}-checkbox"))
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .rounded_full()
            .cursor_pointer()
            .bg(if checked {
                theme.ACCENT_DIM
            } else {
                theme.TOOL_BG
            })
            .text_size(px(11.0))
            .text_color(if checked { theme.ACCENT } else { theme.TEXT_DIM })
            .hover(|el| el.bg(theme.HEADER_BG))
            .on_click(listener)
            .child(if checked { "✓" } else { "·" })
            .child(label.to_owned())
            .into_any_element()
    }
}

fn provider_logo(provider: &ProviderView) -> AnyElement {
    let theme = Theme::global();
    match crate::accounts::logo(&provider.id) {
        Some(bytes) => gpui::svg()
            .data(bytes)
            .size(px(20.0))
            .flex_none()
            .text_color(theme.TEXT)
            .into_any_element(),
        None => div()
            .size(px(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.TEXT.opacity(0.08))
            .text_size(px(10.0))
            .text_color(theme.TEXT_DIM)
            .child(crate::accounts::lettermark(&provider.name))
            .into_any_element(),
    }
}

fn parse_optional_u64(text: &str) -> Option<u64> {
    parse_optional_u64_checked(text).ok().flatten()
}

fn parse_optional_u64_checked(text: &str) -> Result<Option<u64>, ()> {
    let text = text.trim().replace([',', '_'], "");
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u64>() {
        Ok(value) if value > 0 => Ok(Some(value)),
        _ => Err(()),
    }
}

fn format_context_window(value: u64) -> String {
    if value >= 1_000_000 {
        if value % 1_000_000 == 0 {
            format!("{}M", value / 1_000_000)
        } else {
            format!("{:.1}M", value as f64 / 1_000_000.0)
        }
    } else if value >= 1_000 {
        if value % 1_000 == 0 {
            format!("{}K", value / 1_000)
        } else {
            format!("{:.1}K", value as f64 / 1_000.0)
        }
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_window_labels_are_compact() {
        assert_eq!(format_context_window(400_000), "400K");
        assert_eq!(format_context_window(1_000_000), "1M");
        assert_eq!(format_context_window(1_048_576), "1.0M");
        assert_eq!(format_context_window(512), "512");
    }

    #[test]
    fn optional_token_counts_accept_commas_and_ignore_empty() {
        assert_eq!(parse_optional_u64(" 128,000 "), Some(128_000));
        assert_eq!(parse_optional_u64(""), None);
        assert_eq!(parse_optional_u64("0"), None);
    }

    fn open_providers(cx: &mut gpui::TestAppContext) -> (Entity<Workspace>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            crate::i18n::set_language(crate::i18n::Language::En);
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("provider-settings-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let providers = vcx.debug_bounds("settings-section-providers").unwrap();
        vcx.simulate_click(providers.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        (workspace, vcx)
    }

    #[gpui::test]
    fn custom_provider_form_exposes_test_fetch_and_enable_controls(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = open_providers(cx);
        let add = vcx.debug_bounds("provider-add-custom").unwrap();
        vcx.simulate_click(add.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        for id in ["provider-custom-test", "provider-custom-fetch"] {
            assert!(vcx.debug_bounds(id).is_some(), "{id} is missing from the form");
        }
        assert!(
            workspace.read_with(vcx, |workspace, _| workspace.providers_ui.custom.enabled),
            "new providers start enabled"
        );
        // Every switch shares the "provider-toggle" debug selector; the custom
        // form has exactly one (the provider enable switch).
        let toggle = vcx.debug_bounds("provider-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            !workspace.read_with(vcx, |workspace, _| workspace.providers_ui.custom.enabled),
            "the enable toggle turns the provider off"
        );
    }

    #[gpui::test]
    fn custom_provider_test_reports_missing_model_and_fetched_list_selects_models(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = open_providers(cx);
        let add = vcx.debug_bounds("provider-add-custom").unwrap();
        vcx.simulate_click(add.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        // The form scrolls inside the dialog, so the model-ids row sits below
        // the fold in this small test window; drive the same actions directly.
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.test_custom_provider(cx);
        });
        vcx.run_until_parked();
        let (message, error) = workspace
            .read_with(vcx, |workspace, _| workspace.providers_ui.custom_status.clone())
            .expect("a status message after testing without a model");
        assert!(error, "missing model is an error: {message}");
        assert!(message.contains("model id"), "{message}");

        // Fetched models render as a list of switchable rows.
        workspace.update(vcx, |workspace, cx| {
            let model = |id: &str| FetchedModel {
                id: id.into(),
                name: id.into(),
                context_window: None,
                max_tokens: None,
                reasoning: false,
                vision: false,
            };
            workspace.providers_ui.custom_fetched = vec![model("a6-pro"), model("a6-mini")];
            workspace.providers_ui
                .custom_selected
                .insert("a6-pro".into());
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("provider-custom-model-a6-pro").is_some());
        assert!(vcx.debug_bounds("provider-custom-model-a6-mini").is_some());
        assert!(vcx.debug_bounds("provider-custom-model-search-field").is_some());
        assert!(
            workspace.read_with(vcx, |workspace, _| {
                workspace.providers_ui.custom_selected.contains("a6-pro")
            })
        );

        // Invert selection flips every fetched model.
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.invert_custom_selection(cx);
        });
        vcx.run_until_parked();
        assert!(workspace.read_with(vcx, |workspace, _| {
            !workspace.providers_ui.custom_selected.contains("a6-pro")
                && workspace.providers_ui.custom_selected.contains("a6-mini")
        }));

        // Select all ticks everything back.
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.select_all_custom_models(cx);
        });
        vcx.run_until_parked();
        assert!(workspace.read_with(vcx, |workspace, _| {
            workspace.providers_ui.custom_selected.len() == 2
        }));

        // A per-model switch toggles one entry only.
        workspace.update(vcx, |workspace, cx| {
            workspace
                .providers_ui
                .toggle_custom_model("a6-pro".into(), cx);
        });
        vcx.run_until_parked();
        assert!(workspace.read_with(vcx, |workspace, _| {
            !workspace.providers_ui.custom_selected.contains("a6-pro")
                && workspace.providers_ui.custom_selected.contains("a6-mini")
        }));
    }

    #[gpui::test]
    fn saving_a_provider_name_updates_panel_and_composer_identity(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = open_providers(cx);
        let dir = tempfile::tempdir().unwrap();
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.dir = dir.path().to_path_buf();
            workspace.reload_provider_settings(cx);
        });
        providers::save_provider_at(
            dir.path(),
            "deepseek",
            ProviderUpdate {
                name: Some("My DeepSeek".into()),
                ..Default::default()
            },
        )
        .unwrap();
        workspace.update(vcx, |workspace, cx| {
            workspace.reload_provider_settings(cx);
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.provider_display_name("deepseek")),
            "My DeepSeek"
        );

        providers::save_provider_at(
            dir.path(),
            "deepseek",
            ProviderUpdate {
                name: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        workspace.update(vcx, |workspace, cx| {
            workspace.reload_provider_settings(cx);
        });
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.provider_display_name("deepseek")),
            "DeepSeek"
        );
    }

    #[gpui::test]
    fn editing_provider_and_model_names_through_the_settings_ui_updates_composer_and_picker(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = open_providers(cx);
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(1400.), px(1000.)));
        vcx.run_until_parked();
        let dir = tempfile::tempdir().unwrap();
        providers::add_model_at(
            dir.path(),
            "deepseek",
            NewModel {
                id: "deepseek-chat".into(),
                name: "DeepSeek Chat".into(),
                context_window: None,
                max_tokens: None,
                reasoning: false,
                vision: false,
                api: None,
            },
        )
        .unwrap();
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.dir = dir.path().to_path_buf();
            workspace.reload_provider_settings(cx);
        });
        vcx.run_until_parked();

        let search = vcx.debug_bounds("provider-search-field").unwrap();
        vcx.simulate_click(search.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_input("deepseek");
        vcx.run_until_parked();
        let item = vcx.debug_bounds("provider-item-deepseek").unwrap();
        vcx.simulate_click(item.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        let toggle = vcx.debug_bounds("provider-advanced-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let name = vcx.debug_bounds("provider-name-field-field").unwrap();
        vcx.simulate_click(name.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("My DeepSeek");
        vcx.run_until_parked();
        let save = vcx.debug_bounds("provider-advanced-save").unwrap();
        vcx.simulate_click(save.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        let settings = providers::load_at(dir.path());
        let provider = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert_eq!(provider.name, "My DeepSeek");
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.provider_display_name("deepseek")),
            "My DeepSeek"
        );

        // Collapse the endpoint editor so the model list is inside the viewport,
        // then rename the model from its own edit form and verify the persisted
        // name and the panel's configured model map both update.
        let toggle = vcx.debug_bounds("provider-advanced-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let edit = vcx.debug_bounds("provider-model-edit-deepseek-chat").unwrap();
        vcx.simulate_click(edit.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            workspace.read_with(vcx, |workspace, _| workspace.providers_ui.add_model_open),
            "clicking Edit must open the model form"
        );
        let detail = vcx.debug_bounds("provider-detail").unwrap();
        vcx.simulate_event(gpui::ScrollWheelEvent {
            position: detail.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-400.))),
            modifiers: gpui::Modifiers::default(),
            touch_phase: gpui::TouchPhase::Started,
        });
        vcx.run_until_parked();
        let model_name = vcx.debug_bounds("provider-model-name-field-field").unwrap();
        vcx.simulate_click(model_name.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("DeepSeek Chat Renamed");
        vcx.run_until_parked();
        let save_model = vcx.debug_bounds("provider-model-save").unwrap();
        vcx.simulate_click(save_model.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let settings = providers::load_at(dir.path());
        let provider = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        let model = provider
            .models
            .iter()
            .find(|model| model.id == "deepseek-chat")
            .unwrap();
        assert_eq!(model.name, "DeepSeek Chat Renamed");
        assert_eq!(
            panel.read_with(vcx, |panel, _| {
                panel.model_display_name("deepseek/deepseek-chat").map(str::to_owned)
            }),
            Some("DeepSeek Chat Renamed".to_owned())
        );

        // Clearing the provider name restores the catalog default.
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.inputs.provider_name.update(cx, |input, cx| {
                input.set_content(String::new(), cx);
            });
            workspace.save_provider_advanced(cx);
        });
        vcx.run_until_parked();
        let settings = providers::load_at(dir.path());
        let provider = settings
            .providers
            .iter()
            .find(|provider| provider.id == "deepseek")
            .unwrap();
        assert_eq!(provider.name, "DeepSeek");
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.provider_display_name("deepseek")),
            "DeepSeek"
        );
    }

    #[gpui::test]
    fn provider_page_starts_without_preset_models(cx: &mut gpui::TestAppContext) {
        let (_workspace, vcx) = open_providers(cx);
        assert!(vcx.debug_bounds("provider-settings").is_some());
        // Nothing is fetched or added in the test agent dir, so no model row
        // from the built-in catalog may appear.
        for id in [
            "provider-model-gpt-4o",
            "provider-model-claude-sonnet-4-5",
            "provider-model-deepseek-chat",
        ] {
            assert!(
                vcx.debug_bounds(id).is_none(),
                "{id} is a preset model and must not be listed"
            );
        }
    }

    #[gpui::test]
    fn provider_list_and_detail_stay_inside_the_settings_dialog(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_workspace, vcx) = open_providers(cx);
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(1440.), px(900.)));
        vcx.run_until_parked();
        let dialog = vcx.debug_bounds("workspace-settings").unwrap();
        let content = vcx.debug_bounds("settings-content").unwrap();
        let column = vcx.debug_bounds("provider-list-column").unwrap();
        let list = vcx.debug_bounds("provider-list").unwrap();
        let detail = vcx.debug_bounds("provider-detail").unwrap();
        println!("dialog={dialog:?} content={content:?} column={column:?} list={list:?} detail={detail:?}");
        assert!(
            dialog.right() - dialog.left() >= px(1100.),
            "settings dialog should use the wider layout: {dialog:?}"
        );
        assert!(
            dialog.bottom() - dialog.top() >= px(740.),
            "settings dialog should use the taller layout: {dialog:?}"
        );
        assert!(
            column.right() - column.left() >= px(260.),
            "provider list should stay readable: {column:?}"
        );
        assert!(
            detail.right() - detail.left() >= px(560.),
            "provider detail should not be cramped: {detail:?}"
        );
        assert!(column.top() >= content.top(), "column above the content area");
        assert!(column.bottom() <= content.bottom(), "column overflows the content area");
        assert!(detail.bottom() <= content.bottom(), "detail overflows the content area");
        assert!(list.bottom() <= column.bottom(), "list overflows its column");
        assert!(column.bottom() <= dialog.bottom(), "column overflows the dialog");
    }

    #[gpui::test]
    fn custom_provider_delete_controls_use_a_clear_wide_card(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = open_providers(cx);
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(1440.), px(900.)));
        vcx.run_until_parked();
        let dir = tempfile::tempdir().unwrap();
        providers::add_custom_provider_at(
            dir.path(),
            NewProvider {
                id: "acme".into(),
                name: "Acme Local".into(),
                base_url: "http://127.0.0.1:11434/v1".into(),
                api: "openai-completions".into(),
                api_key: None,
                models: vec![FetchedModel {
                    id: "acme-chat".into(),
                    name: "Acme Chat".into(),
                    context_window: None,
                    max_tokens: None,
                    reasoning: false,
                    vision: false,
                }],
                enabled: true,
            },
        )
        .unwrap();
        workspace.update(vcx, |workspace, cx| {
            workspace.providers_ui.dir = dir.path().to_path_buf();
            workspace.reload_provider_settings(cx);
        });
        vcx.run_until_parked();
        let item = vcx.debug_bounds("provider-item-acme").unwrap();
        vcx.simulate_click(item.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |workspace, _| workspace.providers_ui.selected.clone()),
            Some("acme".to_owned())
        );
        let detail = vcx.debug_bounds("provider-detail").unwrap();
        let scroll_to_bottom = |vcx: &mut gpui::VisualTestContext| {
            let detail = vcx.debug_bounds("provider-detail").unwrap();
            vcx.simulate_event(gpui::ScrollWheelEvent {
                position: detail.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-700.))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Started,
            });
            vcx.run_until_parked();
        };
        scroll_to_bottom(vcx);
        let delete = vcx.debug_bounds("provider-delete").unwrap();
        assert!(delete.left() >= detail.left() && delete.right() <= detail.right());
        vcx.simulate_click(delete.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        scroll_to_bottom(vcx);
        let cancel = vcx.debug_bounds("provider-delete-cancel").unwrap();
        let confirm = vcx.debug_bounds("provider-delete-confirm").unwrap();
        assert!(cancel.left() >= detail.left() && cancel.right() <= confirm.left());
        assert!(confirm.right() <= detail.right(), "confirm button overflows detail");
    }

    #[gpui::test]
    fn custom_provider_form_uses_the_wide_detail_column(cx: &mut gpui::TestAppContext) {
        let (_workspace, vcx) = open_providers(cx);
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(1440.), px(900.)));
        vcx.run_until_parked();
        let add = vcx.debug_bounds("provider-add-custom").unwrap();
        vcx.simulate_click(add.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let form = vcx.debug_bounds("provider-custom-form").unwrap();
        let content = vcx.debug_bounds("settings-content").unwrap();
        assert!(
            form.right() - form.left() >= px(560.),
            "custom provider form should use the wide detail column: {form:?}"
        );
        assert!(form.right() <= content.right(), "form overflows settings content");
        assert!(form.bottom() <= content.bottom(), "form overflows settings content");
    }
}
