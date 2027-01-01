//! Compact, truthful context and credential quota meters for the session footer.
use super::*;
use crate::accounts::{Account, UsageLimit};

#[derive(Default)]
pub(crate) struct StatusAccounts(pub Vec<Account>);
impl gpui::Global for StatusAccounts {}

pub(crate) struct MeterTooltip(pub(crate) String);
impl Render for MeterTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("MeterTooltip");
        let theme = Theme::global();
        div()
            .px_3()
            .py_2()
            .max_w(px(380.))
            .rounded_md()
            .bg(theme.HEADER_BG)
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .text_size(px(11.))
            .text_color(theme.TEXT_DIM)
            .child(self.0.clone())
    }
}

/// Subscription quota shown when hovering the composer's method pill.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LimitsSummary {
    Limits(Vec<UsageLimit>),
    Unavailable(String),
}

/// Hover card for the method pill: the credential name plus one bar per
/// quota window with its reset time.
pub(crate) struct LimitsTooltip {
    pub(crate) method: String,
    pub(crate) summary: LimitsSummary,
}

impl Render for LimitsTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("LimitsTooltip");
        let theme = Theme::global();
        let body: Vec<gpui::AnyElement> = match &self.summary {
            LimitsSummary::Unavailable(reason) => vec![
                div()
                    .max_w(px(320.))
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr_fmt(
                        "Usage limits unavailable because {}.",
                        &[crate::i18n::tr_dyn(reason)],
                    ))
                    .into_any_element(),
            ],
            LimitsSummary::Limits(limits) => limits
                .iter()
                .enumerate()
                .map(|(index, limit)| limit_row(index, limit, &theme))
                .collect(),
        };
        div()
            .debug_selector(|| "panel-limits-tooltip".into())
            .px_3()
            .py_2()
            .min_w(px(220.))
            .rounded_xl()
            .bg(theme.HEADER_BG)
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .text_color(theme.TEXT)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(self.method.clone()),
            )
            .children(body)
    }
}

fn limit_row(index: usize, limit: &UsageLimit, theme: &Theme) -> gpui::AnyElement {
    let used = limit
        .usage_percent
        .is_finite()
        .then(|| limit.usage_percent.clamp(0., 100.));
    let value = used
        .map(|used| format!("{used:.0}%"))
        .unwrap_or_else(|| crate::i18n::tr("not reported").into());
    div()
        .debug_selector(move || format!("panel-limit-{index}"))
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(theme.TEXT_DIM)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(crate::i18n::tr_dyn(&limit.name).to_string()),
                )
                .child(div().flex_none().font_family(theme.FONT_MONO).child(value)),
        )
        .children(used.map(|used| {
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(theme.INLINE_CODE_BG)
                .child(
                    div()
                        .h_full()
                        .w(relative(used / 100.))
                        .rounded_full()
                        .bg(usage_color(used, theme)),
                )
        }))
        .children(limit.reset_in.as_ref().map(|reset| {
            div()
                .text_size(px(10.))
                .text_color(theme.TEXT_FAINT)
                .child(crate::i18n::tr_fmt(
                    "Resets in {}",
                    &[&crate::i18n::tr_duration(reset)],
                ))
        }))
        .into_any_element()
}

fn usage_color(used: f32, theme: &Theme) -> gpui::Rgba {
    if used >= 90. {
        theme.ERROR
    } else if used >= 70. {
        theme.WARN
    } else {
        theme.ACCENT
    }
}

/// Filled annulus segment from 12 o'clock, clockwise, `fraction` of a turn.
fn ring_path(
    center: gpui::Point<gpui::Pixels>,
    outer: f32,
    inner: f32,
    fraction: f32,
) -> Option<gpui::Path<gpui::Pixels>> {
    let fraction = fraction.clamp(0., 1.);
    if fraction <= 0. {
        return None;
    }
    let at = |r: f32, t: f32| {
        let angle = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        center + gpui::point(px(r * angle.cos()), px(r * angle.sin()))
    };
    let mut builder = gpui::PathBuilder::fill();
    if fraction >= 0.999 {
        // Two half arcs per circle: a single full-turn arc is degenerate.
        builder.move_to(at(outer, 0.));
        builder.arc_to(
            gpui::point(px(outer), px(outer)),
            px(0.),
            false,
            true,
            at(outer, 0.5),
        );
        builder.arc_to(
            gpui::point(px(outer), px(outer)),
            px(0.),
            false,
            true,
            at(outer, 0.),
        );
        builder.close();
        builder.move_to(at(inner, 0.));
        builder.arc_to(
            gpui::point(px(inner), px(inner)),
            px(0.),
            false,
            false,
            at(inner, 0.5),
        );
        builder.arc_to(
            gpui::point(px(inner), px(inner)),
            px(0.),
            false,
            false,
            at(inner, 0.),
        );
        builder.close();
    } else {
        let large = fraction > 0.5;
        builder.move_to(at(outer, 0.));
        builder.arc_to(
            gpui::point(px(outer), px(outer)),
            px(0.),
            large,
            true,
            at(outer, fraction),
        );
        builder.line_to(at(inner, fraction));
        builder.arc_to(
            gpui::point(px(inner), px(inner)),
            px(0.),
            large,
            false,
            at(inner, 0.),
        );
        builder.close();
    }
    builder.build().ok()
}

/// Circular context gauge: a faint full track with a colored used arc.
fn context_ring(used: Option<f32>) -> gpui::AnyElement {
    const SIZE: f32 = 13.;
    let theme = Theme::global();
    let used = used.filter(|p| p.is_finite()).map(|p| p.clamp(0., 100.));
    div()
        .debug_selector(|| "panel-context-ring".into())
        .flex_none()
        .size(px(SIZE))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let center = bounds.center();
                    let outer = SIZE / 2.;
                    let inner = outer - 2.6;
                    if let Some(track) = ring_path(center, outer, inner, 1.) {
                        window.paint_path(track, theme.INLINE_CODE_BG);
                    }
                    if let Some(used) = used
                        && let Some(arc) = ring_path(center, outer, inner, used / 100.)
                    {
                        window.paint_path(arc, usage_color(used, &theme));
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// USD with cents above a dollar and more precision for small sessions.
fn format_cost(usd: f64) -> String {
    if usd >= 1. {
        format!("${usd:.2}")
    } else if usd >= 0.01 {
        format!("${usd:.3}")
    } else if usd > 0. {
        "<$0.01".into()
    } else {
        "$0.00".into()
    }
}

/// Activity-ledger source key for a per-token (API key) route, or `None` for
/// subscription routes that show quota limits instead.
fn metered_source_key(provider: Option<&str>, auth: Option<&str>) -> Option<String> {
    let provider = provider?.trim().to_ascii_lowercase();
    let api_key = auth == Some("api key");
    Some(match provider.as_str() {
        "anthropic" | "claude" if api_key => "claude:api-key".into(),
        "anthropic-api" | "claude-api" => "claude:api-key".into(),
        "openai" if api_key => "openai:api-key".into(),
        "openai-api" => "openai:api-key".into(),
        "gemini" if api_key => "gemini".into(),
        "gemini-api" => "gemini".into(),
        "openrouter" | "bedrock" | "azure" | "azure-openai" => provider,
        other => {
            let id = other.strip_prefix("openai-compatible:").unwrap_or(other);
            if !api_key && !other.starts_with("openai-compatible:") {
                return None;
            }
            if jcode_base::model_pricing::models_dev_provider_id(id).is_some() {
                id.to_string()
            } else {
                format!("openai-compatible:{id}")
            }
        }
    })
}

/// Never substitute another credential's limits (e.g. ChatGPT for an API key).
fn active_account<'a>(
    accounts: &'a [Account],
    provider: Option<&str>,
    auth: Option<&str>,
) -> Option<&'a Account> {
    let provider = provider?;
    // Runtime identity arrives asynchronously. Ambiguous auth is not OAuth.
    if auth.is_none()
        && matches!(
            provider.trim().to_ascii_lowercase().as_str(),
            "openai" | "anthropic" | "claude" | "gemini"
        )
    {
        return None;
    }
    let id = crate::accounts::credential_id(provider, auth);
    accounts.iter().find(|account| account.id == id)
}

#[cfg(test)]
fn active_limits<'a>(
    accounts: &'a [Account],
    provider: Option<&str>,
    auth: Option<&str>,
) -> Option<&'a [UsageLimit]> {
    active_account(accounts, provider, auth).and_then(Account::active_limits)
}


const CONTEXT_POPOVER_WIDTH: f32 = 300.;
const CONTEXT_AUTO_COMPACT_PERCENT: u32 = 80;
const CONTEXT_WINDOW_PRESETS: &[u64] = &[200_000, 400_000, 1_000_000];

pub(super) fn load_context_settings_for(
    session_id: &str,
) -> crate::context_settings::SessionContextSettings {
    #[cfg(test)]
    {
        let _ = session_id;
        crate::context_settings::SessionContextSettings::default()
    }
    #[cfg(not(test))]
    {
        crate::context_settings::load_at(&crate::providers::agent_dir(), session_id)
    }
}

fn format_token_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn format_window_short(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens % 1_000_000 == 0 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 && tokens % 1_000 == 0 {
        format!("{}K", tokens / 1_000)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.)
    } else {
        tokens.to_string()
    }
}

fn parse_token_amount(text: &str) -> Option<u64> {
    let cleaned: String = text
        .chars()
        .filter(|ch| !matches!(ch, ',' | '_' | ' ' | '\t'))
        .collect();
    let lower = cleaned.to_ascii_lowercase();
    let (digits, multiplier) = if let Some(rest) = lower.strip_suffix('k') {
        (rest, 1_000u64)
    } else if let Some(rest) = lower.strip_suffix('m') {
        (rest, 1_000_000u64)
    } else {
        (lower.as_str(), 1u64)
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(multiplier)
}

fn context_pill(
    id: &'static str,
    label: String,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .px_2()
        .py_1()
        .rounded_full()
        .text_size(px(11.))
        .cursor_pointer()
        .when(selected, |el| {
            el.bg(theme.TEXT.opacity(0.12))
                .text_color(theme.TEXT)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |el| {
            el.text_color(theme.TEXT_DIM)
                .hover(|el| el.bg(theme.TEXT.opacity(0.06)).text_color(theme.TEXT))
        })
        .child(label)
}

impl Panel {
    pub(super) fn effective_context_window(&self) -> Option<u64> {
        self.context_window_override
            .or(self.context_window_reported)
            .or_else(|| self.model.as_deref().and_then(context_window_for_model))
    }

    fn persist_context_settings(&self) -> Result<(), String> {
        #[cfg(test)]
        {
            let _ = self;
            Ok(())
        }
        #[cfg(not(test))]
        {
            crate::context_settings::save_at(
                &crate::providers::agent_dir(),
                &self.session_id,
                &crate::context_settings::SessionContextSettings {
                    context_window: self.context_window_override,
                    keep_recent_images: self.keep_recent_images,
                },
            )
        }
    }

    pub(super) fn close_context_popover(&mut self, cx: &mut Context<Self>) {
        if !self.context_popover_open
            && !self.context_custom_editing
            && self.context_custom_error.is_none()
        {
            return;
        }
        self.context_popover_open = false;
        self.context_custom_editing = false;
        self.context_custom_error = None;
        cx.notify();
    }

    pub(super) fn toggle_context_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context_popover_open {
            self.close_context_popover(cx);
            return;
        }
        self.recovery_picker_open = false;
        self.model_picker_open = false;
        self.context_popover_open = true;
        self.context_custom_editing = false;
        self.context_custom_error = None;
        self.sync_context_inputs(cx);
        self.focus_input(window, cx);
        cx.notify();
    }

    fn sync_context_inputs(&mut self, cx: &mut Context<Self>) {
        let keep = self
            .keep_recent_images
            .map(|value| value.to_string())
            .unwrap_or_default();
        self.context_keep_input
            .update(cx, |input, cx| input.set_content(keep, cx));
        if self.context_custom_editing {
            let window = self
                .context_window_override
                .map(format_window_short)
                .unwrap_or_default();
            self.context_window_input
                .update(cx, |input, cx| input.set_content(window, cx));
        }
    }

    pub(super) fn select_context_window(
        &mut self,
        value: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let value = value.filter(|window| {
            (1..=crate::context_settings::MAX_CONTEXT_WINDOW).contains(window)
        });
        self.context_window_override = value;
        self.context_custom_editing = false;
        self.context_custom_error = None;
        if let Err(error) = self.persist_context_settings() {
            self.context_custom_error = Some(error);
        }
        if !self.is_side_document() && self.preview_state.is_none() {
            self.bridge.send(Command::SessionOperation {
                session_id: self.session_id.clone(),
                operation: SessionOperation::SetContextWindow(value),
            });
        }
        self.sync_context_inputs(cx);
        cx.notify();
    }

    pub(super) fn toggle_custom_context_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_custom_editing = !self.context_custom_editing;
        self.context_custom_error = None;
        if self.context_custom_editing {
            let text = self
                .context_window_override
                .filter(|value| !CONTEXT_WINDOW_PRESETS.contains(value))
                .map(format_window_short)
                .unwrap_or_default();
            self.context_window_input
                .update(cx, |input, cx| input.set_content(text, cx));
            let focus = self.context_window_input.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_custom_context_window(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(value) = parse_token_amount(text) else {
            self.context_custom_error = Some(
                crate::i18n::tr("Enter a context window such as 360K or 1M.").to_string(),
            );
            cx.notify();
            return;
        };
        if value == 0 || value > crate::context_settings::MAX_CONTEXT_WINDOW {
            self.context_custom_error = Some(
                crate::i18n::tr("Context window must be between 1 and 10,000,000 tokens.")
                    .to_string(),
            );
            cx.notify();
            return;
        }
        self.select_context_window(Some(value), cx);
        self.focus_input(window, cx);
    }

    pub(super) fn apply_keep_recent_images_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let trimmed = text.trim();
        let parsed = if trimmed.is_empty() {
            None
        } else {
            match trimmed.parse::<u32>() {
                Ok(value) if value <= crate::context_settings::MAX_KEEP_RECENT_IMAGES => {
                    Some(value)
                }
                _ => return,
            }
        };
        if self.keep_recent_images == parsed {
            return;
        }
        self.keep_recent_images = parsed;
        if let Err(error) = self.persist_context_settings() {
            self.context_custom_error = Some(error);
        }
        cx.notify();
    }

    pub(super) fn compact_context_now(&mut self, cx: &mut Context<Self>) {
        if self.is_side_document() || self.preview_state.is_some() {
            return;
        }
        self.close_context_popover(cx);
        // Compaction can block the backend for a while before its events
        // arrive. Show the activity immediately so the turn and sidebar carry
        // a loading mark and prompts typed meanwhile queue instead of looking
        // ignored.
        self.status = "compacting".into();
        self.bridge.send(Command::SessionOperation {
            session_id: self.session_id.clone(),
            operation: SessionOperation::Compact,
        });
        cx.notify();
    }

    fn context_image_list(&self) -> Vec<&TranscriptImage> {
        self.items
            .iter()
            .filter_map(|item| match item {
                Item::Image(image) if !image.is_video() => Some(image),
                _ => None,
            })
            .collect()
    }

    /// Estimated session spend on a per-token route, summed from completed
    /// response stats (live and restored). `None` on subscription routes or
    /// when the model cannot be priced.
    pub(super) fn session_api_cost(&self) -> Option<(f64, usize)> {
        let source = metered_source_key(self.provider.as_deref(), self.auth_method.as_deref())?;
        let model = self.model.as_deref()?;
        // Probe once so unpriced routes fall back to limits, not "$0.00".
        jcode_base::provider::pricing::metered_usage_cost_usd(&source, model, 0, 0, 0, 0)?;
        let mut total = 0.;
        let mut turns = 0;
        for item in &self.items {
            let Item::ResponseStats(stats) = item else {
                continue;
            };
            let cost = jcode_base::provider::pricing::metered_usage_cost_usd(
                &source,
                model,
                stats.input_tokens.unwrap_or(0),
                stats.output_tokens.unwrap_or(0),
                stats.cache_read_tokens.unwrap_or(0),
                stats.cache_creation_tokens.unwrap_or(0),
            )?;
            total += cost;
            turns += 1;
        }
        Some((total, turns))
    }

    /// Context window ring plus percentage. Sits in the composer's bottom row
    /// right after the credential method pill.
    pub(super) fn render_context_meter(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.model.is_none() && self.provider.is_none() {
            return None;
        }
        let theme = Theme::global();
        let window = self.effective_context_window();
        let used = self.context_tokens;
        let percent = used
            .zip(window)
            .map(|(used, window)| (used as f64 / window as f64 * 100.) as f32);
        // Unknown usage shows only the empty ring, never a placeholder dash.
        let label = percent.map(|percent| format!("{:.0}%", percent.min(100.)));
        let detail = context_usage_label(window, self.context_tokens)
            .map(|label| {
                crate::i18n::tr_fmt(
                    "Context window: {}. Model capacity is an estimate. Usage reflects the latest reported request.",
                    &[&label],
                )
            })
            .unwrap_or_else(|| {
                crate::i18n::tr("The current model did not report context usage.").into()
            });
        let meter_bounds = self.context_meter_bounds.clone();
        Some(
            div()
                .id("panel-context-meter")
                .debug_selector(|| "panel-context-meter".into())
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .h(px(22.))
                .px_1()
                .rounded_full()
                .cursor_pointer()
                .hover(|el| el.bg(theme.QUOTE_BG))
                .text_size(px(10.5))
                .font_family(theme.FONT_MONO)
                .text_color(theme.TEXT_DIM)
                .tooltip(move |_, cx| cx.new(|_| MeterTooltip(detail.clone())).into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_context_popover(window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, _, _| meter_bounds.set(Some(bounds)),
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .child(context_ring(percent))
                .children(label)
                .into_any_element(),
        )
    }

    /// Click-open context panel anchored above the context meter.
    pub(super) fn render_context_popover(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.context_popover_open {
            return None;
        }
        let theme = Theme::global();
        let viewport = window.viewport_size();
        let meter = self.context_meter_bounds.get();
        let meter_left = meter.map(|bounds| f32::from(bounds.left())).unwrap_or(16.);
        let max_left = (f32::from(viewport.width) - CONTEXT_POPOVER_WIDTH - 8.).max(8.);
        let left = meter_left.clamp(8., max_left);
        let meter_top = meter
            .map(|bounds| f32::from(bounds.top()))
            .unwrap_or(f32::from(viewport.height) - 48.);
        let bottom = (f32::from(viewport.height) - meter_top + 8.).max(8.);
        let max_height = (meter_top - 16.).clamp(120., 520.);

        let window_tokens = self.effective_context_window();
        let used = self.context_tokens;
        let percent = used
            .zip(window_tokens)
            .map(|(used, window)| (used as f64 / window as f64 * 100.) as f32);
        let percent_label = percent
            .map(|percent| format!("{:.0}%", percent.min(100.)))
            .unwrap_or_else(|| "—".into());
        let tokens_label = match (used, window_tokens) {
            (Some(used), Some(window)) => crate::i18n::tr_fmt(
                "{} / {} tokens",
                &[&format_token_count(used), &format_token_count(window)],
            ),
            (Some(used), None) => crate::i18n::tr_fmt(
                "{} tokens",
                &[&format_token_count(used)],
            ),
            (None, Some(window)) => crate::i18n::tr_fmt(
                "— / {} tokens",
                &[&format_token_count(window)],
            ),
            (None, None) => {
                crate::i18n::tr("The current model did not report context usage.").to_string()
            }
        };

        let selected = self.context_window_override;
        let mut window_pills: Vec<gpui::AnyElement> = Vec::new();
        window_pills.push(
            context_pill(
                "panel-context-window-auto",
                crate::i18n::tr("Auto").to_string(),
                selected.is_none(),
                &theme,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.select_context_window(None, cx);
                this.focus_input(window, cx);
                cx.stop_propagation();
            }))
            .into_any_element(),
        );
        for preset in CONTEXT_WINDOW_PRESETS.iter().copied() {
            let id = match preset {
                200_000 => "panel-context-window-200k",
                400_000 => "panel-context-window-400k",
                _ => "panel-context-window-1m",
            };
            window_pills.push(
                context_pill(
                    id,
                    format_window_short(preset),
                    selected == Some(preset),
                    &theme,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_context_window(Some(preset), cx);
                    this.focus_input(window, cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
            );
        }
        if let Some(custom) = selected.filter(|value| !CONTEXT_WINDOW_PRESETS.contains(value)) {
            window_pills.push(
                context_pill(
                    "panel-context-window-custom-value",
                    format_window_short(custom),
                    true,
                    &theme,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.context_custom_editing {
                        this.toggle_custom_context_window(window, cx);
                    }
                    cx.stop_propagation();
                }))
                .into_any_element(),
            );
        }

        let custom_editor = self.context_custom_editing.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("panel-context-custom-input")
                                .debug_selector(|| "panel-context-custom-input".into())
                                .w(px(148.))
                                .h(px(36.))
                                .px_2()
                                .flex()
                                .items_center()
                                .rounded_full()
                                .border_1()
                                .border_color(theme.PANEL_BORDER)
                                .bg(theme.TEXT.opacity(0.04))
                                .child(self.context_window_input.clone()),
                        )
                        .child(
                            context_pill(
                                "panel-context-window-apply",
                                crate::i18n::tr("Apply").to_string(),
                                false,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                let text = this.context_window_input.read(cx).content.to_string();
                                this.apply_custom_context_window(&text, window, cx);
                                cx.stop_propagation();
                            })),
                        ),
                )
                .children(self.context_custom_error.clone().map(|error| {
                    div()
                        .text_size(px(10.))
                        .text_color(theme.ERROR)
                        .child(error)
                }))
        });

        let images = self.context_image_list();
        let total_images = images.len();
        let kept_images = self
            .keep_recent_images
            .map(|keep| total_images.min(keep as usize))
            .unwrap_or(total_images);
        let shown_images = &images[total_images.saturating_sub(kept_images)..];
        let thumbnails = shown_images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                div()
                    .id(("panel-context-image", index))
                    .debug_selector(move || format!("panel-context-image-{index}"))
                    .w(px(58.))
                    .h(px(46.))
                    .flex_none()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.INLINE_CODE_BG)
                    .when_some(image.preview.clone(), |el, preview| {
                        el.child(
                            img(crate::image_cache::source(preview))
                                .size_full()
                                .object_fit(gpui::ObjectFit::Cover),
                        )
                    })
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let compacting = self.status == "compacting";
        let compact_button = div()
            .id("panel-context-compact")
            .debug_selector(|| "panel-context-compact".into())
            .w_full()
            .h(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .rounded_full()
            .bg(theme.TEXT.opacity(0.06))
            .text_size(px(12.))
            .text_color(if compacting {
                theme.TEXT_FAINT
            } else {
                theme.TEXT
            })
            .when(compacting, |el| el.opacity(0.6))
            .when(!compacting, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(theme.ACCENT_DIM))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.compact_context_now(cx);
                        cx.stop_propagation();
                    }))
            })
            .child("✦")
            .child(if compacting {
                crate::i18n::tr("Compacting…")
            } else {
                crate::i18n::tr("Compact now")
            });

        let content = div()
            .id("panel-context-popover")
            .debug_selector(|| "panel-context-popover".into())
            .absolute()
            .left(px(left))
            .bottom(px(bottom))
            .w(px(CONTEXT_POPOVER_WIDTH))
            .max_h(px(max_height))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .occlude()
            .rounded(px(12.))
            .bg(theme.popover_background())
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .shadow_lg()
            .text_color(theme.TEXT)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(crate::i18n::tr("Context usage")),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "panel-context-percent".into())
                                    .flex_none()
                                    .text_size(px(11.))
                                    .font_family(theme.FONT_MONO)
                                    .text_color(theme.TEXT_DIM)
                                    .child(percent_label),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(5.))
                            .rounded_full()
                            .bg(theme.INLINE_CODE_BG)
                            .when_some(percent, |el, percent| {
                                el.child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(usage_color(percent, &theme))
                                        .w(relative((percent / 100.).clamp(0., 1.))),
                                )
                            })
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-2.))
                                    .bottom(px(-2.))
                                    .left(relative(CONTEXT_AUTO_COMPACT_PERCENT as f32 / 100.))
                                    .w(px(1.5))
                                    .bg(theme.TEXT_DIM),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "panel-context-tokens".into())
                            .text_size(px(11.))
                            .font_family(theme.FONT_MONO)
                            .text_color(theme.TEXT_DIM)
                            .child(tokens_label),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(11.))
                            .text_color(theme.TEXT_DIM)
                            .child(crate::i18n::tr("Context window")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(window_pills),
                    )
                    .child(
                        div()
                            .id("panel-context-window-custom")
                            .debug_selector(|| "panel-context-window-custom".into())
                            .self_start()
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .text_size(px(11.))
                            .text_color(if self.context_custom_editing {
                                theme.TEXT
                            } else {
                                theme.TEXT_DIM
                            })
                            .cursor_pointer()
                            .hover(|el| el.bg(theme.TEXT.opacity(0.06)).text_color(theme.TEXT))
                            .child(crate::i18n::tr("Custom"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_custom_context_window(window, cx);
                                cx.stop_propagation();
                            })),
                    )
                    .children(custom_editor)
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.TEXT_DIM)
                            .child(crate::i18n::tr_fmt(
                                "Auto-compacts at {}%",
                                &[&CONTEXT_AUTO_COMPACT_PERCENT.to_string()],
                            )),
                    )
                    .child(div().w_full().h(px(1.)).bg(theme.PANEL_BORDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.TEXT_DIM)
                                    .child(crate::i18n::tr("Images in context")),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .font_family(theme.FONT_MONO)
                                    .text_color(theme.TEXT_DIM)
                                    .child(format!("{kept_images} / {total_images}")),
                            ),
                    )
                    .when(total_images == 0, |el| {
                        el.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.TEXT_FAINT)
                                .child(crate::i18n::tr("No images in this conversation")),
                        )
                    })
                    .when(total_images > 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .children(thumbnails),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(theme.TEXT_DIM)
                                        .child(crate::i18n::tr("Keep recent")),
                                )
                                .child(
                                    div()
                                        .id("panel-context-keep-input")
                                        .debug_selector(|| "panel-context-keep-input".into())
                                        .w(px(76.))
                                        .h(px(36.))
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme.PANEL_BORDER)
                                        .bg(theme.TEXT.opacity(0.04))
                                        .child(self.context_keep_input.clone()),
                                ),
                        )
                    })
                    .child(div().w_full().h(px(1.)).bg(theme.PANEL_BORDER))
                    .child(compact_button),
            );

        let overlay = div()
            .id("panel-context-overlay")
            .debug_selector(|| "panel-context-overlay".into())
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_context_popover(cx);
                    cx.stop_propagation();
                }),
            )
            .child(content);
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(0.), px(0.)))
                    .child(overlay),
            )
            .with_priority(120)
            .into_any_element(),
        )
    }

    pub(super) fn render_usage_meters(&self) -> Option<gpui::Div> {
        if self.model.is_none() && self.provider.is_none() {
            return None;
        }
        let theme = Theme::global();
        let mut row = div()
            .debug_selector(|| "panel-usage".into())
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .flex_nowrap()
            .overflow_hidden();
        // Subscription quota lives in the method pill's hover card. Only
        // per-token spend stays inline.
        if let Some((cost, turns)) = self.session_api_cost() {
            let provider_display = self
                .provider
                .as_deref()
                .map(|provider| self.provider_display_name(provider));
            let detail = crate::i18n::tr_fmt(
                "{}: estimated API spend for this session, priced from {} {} at list rates. Not a bill.",
                &[
                    &serving_account_label_resolved(
                        provider_display.as_deref(),
                        self.auth_method.as_deref(),
                        self.account_label.as_deref(),
                    ),
                    &turns.to_string(),
                    crate::i18n::tr(if turns == 1 {
                        "reported response"
                    } else {
                        "reported responses"
                    }),
                ],
            );
            row = row.child(
                div()
                    .id("panel-api-cost")
                    .debug_selector(|| "panel-api-cost".into())
                    .flex_none()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .text_color(theme.TEXT_DIM)
                    .tooltip(move |_, cx| cx.new(|_| MeterTooltip(detail.clone())).into())
                    .child(format_cost(cost)),
            );
        }
        Some(row)
    }

    /// Quota for the active subscription credential, for the method pill's
    /// hover card. `None` on per-token routes or when nothing is known.
    pub(super) fn limits_summary(&self, cx: &App) -> Option<LimitsSummary> {
        if self.model.is_none() && self.provider.is_none() {
            return None;
        }
        // Per-token routes have no quota.
        if metered_source_key(self.provider.as_deref(), self.auth_method.as_deref()).is_some() {
            return None;
        }
        // Local account snapshots cannot describe credentials on a remote host.
        let account = if crate::harness::remote_host(&self.session_id).is_none() {
            cx.try_global::<StatusAccounts>().and_then(|snapshot| {
                active_account(
                    &snapshot.0,
                    self.provider.as_deref(),
                    self.auth_method.as_deref(),
                )
            })
        } else {
            None
        };
        let limits = account.and_then(Account::active_limits);
        if let Some(limits) = limits.filter(|limits| !limits.is_empty()) {
            return Some(LimitsSummary::Limits(limits.to_vec()));
        }
        // A subscription login whose quota fetch failed says so rather than
        // silently omitting its meters.
        account
            .and_then(Account::active_report)
            .and_then(crate::accounts::UsageReport::usage_error)
            .map(|reason| LimitsSummary::Unavailable(reason.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn context_meter_uses_prompt_occupancy_not_billing_totals(cx: &mut gpui::TestAppContext) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("usage-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                for (provider, input, read, write, expected) in [
                    ("openai", 100_000, Some(28_000), None, 100_000),
                    ("anthropic", 10_000, Some(80_000), Some(5_000), 95_000),
                    ("openai", 5_000, None, None, 5_000),
                ] {
                    panel.provider = Some(provider.into());
                    panel.apply(
                        &ApiEvent::TokenUsage {
                            session_id: "usage-session".into(),
                            input,
                            output: 8_000,
                            cache_read_input: read,
                            cache_creation_input: write,
                            prompt_tokens: None,
                            cache_write_ttls: None,
                            pricing: None,
                            effective_budget: None,
                        },
                        cx,
                    );
                    assert_eq!(panel.context_tokens, Some(expected));
                }
                // Compaction replaces the stale pre-compaction figure at once,
                // without waiting for the next request's usage report. Parsed
                // from the bridge's wire frame to cover the serde tag too.
                let compaction: ApiEvent = serde_json::from_str(
                    r#"{"ev":"compaction","session_id":"usage-session","trigger":"background","pre_tokens":95000,"post_tokens":12000}"#,
                )
                .expect("bridge compaction frame");
                panel.apply(&compaction, cx);
                assert_eq!(panel.context_tokens, Some(12_000));
            });
            workspace
        });
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn context_popover_opens_from_the_ring_and_drives_window_images_and_compaction(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace.push_test_panel("context-panel", cx);
            let panel = workspace.test_panel(0).unwrap();
            panel.update(cx, |panel, _| {
                panel.provider = Some("openai".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("gpt-5.6-sol".into());
                panel.context_tokens = Some(106_767);
                panel.context_window_reported = Some(360_000);
                *panel.items = (0..3)
                    .map(|_| Item::Image(image_preview::fixture_image()))
                    .collect();
            });
            workspace
        });
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").expect("context meter");
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let popover = vcx.debug_bounds("panel-context-popover").expect("context popover");
        assert!(popover.size.width >= px(280.));
        assert!(popover.bottom() <= meter.top());
        assert!(vcx.debug_bounds("panel-context-image-2").is_some());

        let preset = vcx.debug_bounds("panel-context-window-200k").unwrap();
        vcx.simulate_click(preset.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.context_window_override),
            Some(200_000)
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation {
                session_id,
                operation: SessionOperation::SetContextWindow(Some(200_000)),
            }) if session_id == "context-panel"
        ));

        let custom = vcx.debug_bounds("panel-context-window-custom").unwrap();
        vcx.simulate_click(custom.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let custom_input = vcx
            .debug_bounds("panel-context-custom-input")
            .expect("custom window input");
        vcx.simulate_click(custom_input.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_input("360k");
        vcx.run_until_parked();
        assert_eq!(
            panel.update(vcx, |p, cx| p.context_window_input.read(cx).content.to_string()),
            "360k"
        );
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.context_window_override),
            Some(360_000)
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation {
                operation: SessionOperation::SetContextWindow(Some(360_000)),
                ..
            })
        ));
        assert!(vcx.debug_bounds("panel-context-window-custom-value").is_some());

        let custom = vcx.debug_bounds("panel-context-window-custom").unwrap();
        vcx.simulate_click(custom.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_input("nope");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.context_window_override),
            Some(360_000)
        );
        assert!(panel.read_with(vcx, |panel, _| panel.context_custom_error.is_some()));
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("500k");
        vcx.run_until_parked();
        let apply = vcx.debug_bounds("panel-context-window-apply").unwrap();
        vcx.simulate_click(apply.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.context_window_override),
            Some(500_000)
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation {
                operation: SessionOperation::SetContextWindow(Some(500_000)),
                ..
            })
        ));
        assert!(vcx.update(|window, cx| {
            panel.read_with(cx, |panel, cx| panel.input.read(cx).focus_handle.is_focused(window))
        }));

        let keep_input = vcx.debug_bounds("panel-context-keep-input").unwrap();
        vcx.simulate_click(keep_input.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_input("1");
        vcx.run_until_parked();
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.keep_recent_images),
            Some(1)
        );
        assert!(vcx.debug_bounds("panel-context-image-0").is_some());
        assert!(vcx.debug_bounds("panel-context-image-1").is_none());

        let compact = vcx.debug_bounds("panel-context-compact").unwrap();
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-context-popover").is_none());
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation {
                operation: SessionOperation::Compact,
                ..
            })
        ));
    }

    #[gpui::test]
    fn context_popover_closes_on_escape_and_stays_inside_small_windows(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("context-small", cx);
            let panel = workspace.test_panel(0).unwrap();
            panel.update(cx, |panel, _| {
                panel.provider = Some("openai".into());
                panel.model = Some("gpt-5.6-sol".into());
                panel.context_tokens = Some(50_000);
                panel.context_window_reported = Some(360_000);
            });
            workspace
        });
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(420.), px(320.)));
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").expect("context meter");
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let popover = vcx.debug_bounds("panel-context-popover").expect("context popover");
        assert!(popover.left() >= px(0.));
        assert!(popover.right() <= px(420.));
        assert!(popover.top() >= px(0.));
        assert!(popover.bottom() <= px(320.));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        assert!(vcx.debug_bounds("panel-context-popover").is_none());
        assert!(!panel.read_with(vcx, |panel, _| panel.context_popover_open));

        let meter = vcx.debug_bounds("panel-context-meter").expect("context meter");
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-context-popover").is_some());
        let overlay = vcx.debug_bounds("panel-context-overlay").expect("context overlay");
        vcx.simulate_click(
            gpui::point(overlay.left() + px(2.), overlay.top() + px(2.)),
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-context-popover").is_none());
    }

    #[test]
    fn active_limits_match_credentials_not_model_family() {
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"},{"id":"openai-api","status":"available"},{"id":"openrouter","status":"available"}]}"#).unwrap();
        accounts[0].limits.push(UsageLimit {
            name: "5 hour".into(),
            usage_percent: 25.,
            reset_in: Some("2h".into()),
        });
        assert_eq!(
            active_limits(&accounts, Some("openai"), Some("oauth"))
                .unwrap()
                .len(),
            1
        );
        assert!(
            active_limits(&accounts, Some("openai"), Some("api key"))
                .unwrap()
                .is_empty()
        );
        assert!(
            active_limits(&accounts, Some("openrouter"), Some("api key"))
                .unwrap()
                .is_empty()
        );
        assert!(active_limits(&accounts, Some("openai"), None).is_none());
        assert!(active_limits(&accounts, None, None).is_none());
    }

    #[gpui::test]
    fn status_rows_wrap_with_bounded_height_and_visible_controls(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("fixed-status-row", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        let handle = vcx.update(|window, _| window.window_handle());
        for width in [1440., 640., 400., 320.] {
            vcx.simulate_window_resize(handle, gpui::size(px(width), px(600.)));
            for populated in [false, true] {
                for status in [
                    "idle",
                    "running_tools",
                    "disconnected with a long status message",
                ] {
                    panel.update(vcx, |panel, cx| {
                        panel.model = populated.then(|| "a-very-long-model-name".repeat(4));
                        panel.provider = populated.then(|| "openai".into());
                        panel.auth_method = populated.then(|| "oauth".into());
                        panel.working_dir = Some("/a/very/long/working/directory".repeat(4));
                        panel.reasoning_effort = Some("high".into());
                        panel.status = status.into();
                        cx.notify();
                    });
                    vcx.run_until_parked();
                    let row = vcx.debug_bounds("panel-meta").expect("status row");
                    // Three bounded groups may wrap, but long metadata/status
                    // text must never create unbounded footer height.
                    assert!(
                        row.size.height >= px(22.) && row.size.height <= px(90.),
                        "width={width}, status={status}: {row:?}"
                    );
                    for selector in ["panel-build", "panel-status", "panel-usage"] {
                        if let Some(child) = vcx.debug_bounds(selector) {
                            assert!(child.top() >= row.top(), "{selector}: {child:?}");
                            assert!(child.bottom() <= row.bottom(), "{selector}: {child:?}");
                        }
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn footer_meters_paint_and_follow_credential_switches(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"openai","status":"available"},{"id":"openai-api","status":"available"}]}"#).unwrap();
            accounts[0].limits = vec![
                UsageLimit { name: "5 hour".into(), usage_percent: 25., reset_in: Some("2h".into()) },
                UsageLimit { name: "Weekly".into(), usage_percent: 75., reset_in: Some("3d".into()) },
            ];
            cx.set_global(StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("usage-session", cx);
            let panel = workspace.test_panel(0).unwrap();
            panel.update(cx, |panel, _| {
                panel.provider = Some("openai".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("gpt-5.6-sol".into());
                panel.context_tokens = Some(100_000);
            });
            workspace
        });
        vcx.run_until_parked();
        let bounds = vcx.debug_bounds("panel-context-meter").unwrap();
        assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
        // Quota bars live in the method pill's hover card, not the pill row.
        assert!(vcx.debug_bounds("panel-limit-0").is_none());
        let summary = workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
        });
        let Some(LimitsSummary::Limits(limits)) = summary else {
            panic!("expected limits, got {summary:?}");
        };
        assert_eq!(limits.len(), 2);
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(640.), px(480.)));
        vcx.run_until_parked();
        let context = vcx.debug_bounds("panel-context-meter").unwrap();
        let login = vcx.debug_bounds("panel-login").unwrap();
        assert!(vcx.debug_bounds("panel-model").unwrap().size.width > px(20.));
        // The context ring rides in the composer's pill row, after the method.
        assert!(login.right() <= context.left());
        assert!((f32::from(context.center().y - login.center().y)).abs() < 1.);
        workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                panel.auth_method = Some("api key".into());
                // No catalog (static or cached) prices this id.
                panel.model = Some("unpriced-desktop-test-model".into());
                cx.notify();
            });
        });
        vcx.run_until_parked();
        assert_eq!(
            workspace.update(vcx, |workspace, cx| {
                workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
            }),
            None
        );
        // Unpriced API routes stay honest: no fake $0 and no "Limits" label.
        assert!(vcx.debug_bounds("panel-limits-unavailable").is_none());
        assert!(vcx.debug_bounds("panel-api-cost").is_none());
        // Priced API routes show session spend instead of quota limits.
        workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().update(cx, |panel, cx| {
                panel.provider = Some("anthropic".into());
                panel.model = Some("claude-sonnet-4-5".into());
                *panel.items = vec![Item::ResponseStats(response_stats::ResponseStats {
                    input_tokens: Some(1_000_000),
                    output_tokens: Some(100_000),
                    ..Default::default()
                })];
                assert_eq!(panel.session_api_cost(), Some((4.5, 1)));
                cx.notify();
            });
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-api-cost").is_some());
        assert!(vcx.debug_bounds("panel-limits-unavailable").is_none());
        assert!(vcx.debug_bounds("panel-context-ring").is_some());
    }

    #[gpui::test]
    fn claude_oauth_limits_paint_with_daemon_display_name(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"},{"id":"anthropic-api","status":"available","auth_kind":"API key"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude) (j***5@gmail.com)","limits":[{"name":"5-hour window","usage_percent":1.0,"reset_in":"3h 56m"},{"name":"7-day window","usage_percent":15.0,"reset_in":"1d 13h"}],"extra_info":[],"error":null}]}"#,
            );
            cx.set_global(StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("claude-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, _| {
                // The daemon reports `Claude`, not the canonical `claude` id.
                panel.provider = Some("Claude".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("claude-opus-4-5".into());
            });
            workspace
        });
        vcx.run_until_parked();
        let summary = workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
        });
        assert!(matches!(summary, Some(LimitsSummary::Limits(ref limits)) if limits.len() == 2));
    }

    #[gpui::test]
    fn throttled_claude_oauth_quota_says_limits_are_unavailable(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut accounts = crate::accounts::parse(
                r#"{"providers":[{"id":"claude","status":"available","auth_kind":"OAuth"}]}"#,
            )
            .unwrap();
            crate::accounts::merge_usage_for_tests(
                &mut accounts,
                r#"{"providers":[{"provider_name":"Anthropic (Claude) (j***5@gmail.com)","limits":[],"error":"Usage API error (429 Too Many Requests): {}"}]}"#,
            );
            cx.set_global(StatusAccounts(accounts));
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("claude-session", cx);
            workspace.test_panel(0).unwrap().update(cx, |panel, _| {
                panel.provider = Some("anthropic".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("claude-opus-4-5".into());
            });
            workspace
        });
        vcx.run_until_parked();
        let summary = workspace.update(vcx, |workspace, cx| {
            workspace.test_panel(0).unwrap().read(cx).limits_summary(cx)
        });
        assert!(
            matches!(summary, Some(LimitsSummary::Unavailable(_))),
            "{summary:?}"
        );
    }

    #[test]
    fn metered_source_keys_only_for_per_token_routes() {
        assert_eq!(
            metered_source_key(Some("anthropic"), Some("api key")).as_deref(),
            Some("claude:api-key")
        );
        assert_eq!(
            metered_source_key(Some("openai"), Some("api key")).as_deref(),
            Some("openai:api-key")
        );
        assert_eq!(
            metered_source_key(Some("openrouter"), None).as_deref(),
            Some("openrouter")
        );
        assert_eq!(metered_source_key(Some("anthropic"), Some("oauth")), None);
        assert_eq!(metered_source_key(Some("openai"), Some("oauth")), None);
        assert_eq!(metered_source_key(Some("copilot"), None), None);
        assert_eq!(metered_source_key(None, Some("api key")), None);
    }

    #[gpui::test]
    fn manual_compaction_shows_activity_and_flushes_a_queued_prompt(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace.push_test_panel("compaction-ui", cx);
            workspace.set_test_sessions(vec![
                serde_json::from_value(serde_json::json!({
                    "session_id": "compaction-ui",
                    "title": "Compaction UI",
                    "status": "idle"
                }))
                .unwrap(),
            ]);
            let panel = workspace.test_panel(0).unwrap();
            panel.update(cx, |panel, _| {
                panel.provider = Some("openai".into());
                panel.auth_method = Some("oauth".into());
                panel.model = Some("gpt-5.6-sol".into());
                panel.context_tokens = Some(106_767);
                panel.context_window_reported = Some(360_000);
                panel.history_loaded = true;
                *panel.items = vec![
                    Item::User("Earlier prompt".into()),
                    Item::Assistant("Earlier reply".into()),
                ];
            });
            workspace
        });
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").expect("context meter");
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let compact = vcx.debug_bounds("panel-context-compact").expect("compact button");
        vcx.simulate_click(compact.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SessionOperation {
                operation: SessionOperation::Compact,
                ..
            })
        ));

        let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.status, "compacting");
            assert!(panel.activity_active());
            assert_eq!(panel.status_line(), "Compacting context");
            assert!(panel.sidebar_activity().is_some());
        });
        assert!(vcx.debug_bounds("transcript-activity").is_some());
        assert!(vcx.debug_bounds("panel-activity-spinner").is_some());
        assert!(vcx.debug_bounds("panel-activity-label").is_some());
        assert!(
            vcx.debug_bounds("sidebar-session-spinner-0").is_some(),
            "the sidebar session row shows a loading mark while compacting"
        );

        vcx.update(|window, cx| {
            let handle = panel.read(cx).input.read(cx).focus_handle.clone();
            window.focus(&handle, cx);
        });
        vcx.simulate_input("follow up after compaction");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "a prompt typed while compacting must wait instead of vanishing"
        );
        panel.read_with(vcx, |panel, cx| {
            assert!(panel.has_queued_prompts());
            assert!(panel.input.read(cx).content.is_empty());
        });

        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::Compaction {
                    session_id: "compaction-ui".into(),
                    trigger: "manual".into(),
                    pre_tokens: Some(106_767),
                    post_tokens: Some(12_000),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(
            matches!(commands.try_recv(), Ok(Command::Send { content, .. }) if content == "follow up after compaction"),
            "the queued prompt sends once compaction completes"
        );
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.context_tokens, Some(12_000));
            assert!(!panel.activity_active());
            assert_eq!(panel.status_line(), "Ready");
            assert!(panel.sidebar_activity().is_none());
            assert!(!panel.has_queued_prompts());
        });
        assert!(vcx.debug_bounds("transcript-activity").is_none());
        assert!(vcx.debug_bounds("sidebar-session-spinner-0").is_none());
    }

    #[test]
    fn cost_labels_and_ring_paths_are_bounded() {
        assert_eq!(format_cost(0.), "$0.00");
        assert_eq!(format_cost(0.004), "<$0.01");
        assert_eq!(format_cost(0.123), "$0.123");
        assert_eq!(format_cost(12.345), "$12.35");
        let center = gpui::point(px(10.), px(10.));
        assert!(ring_path(center, 6., 3., 0.).is_none());
        for fraction in [0.01, 0.25, 0.5, 0.75, 0.999, 1.0, 2.0] {
            assert!(ring_path(center, 6., 3., fraction).is_some(), "{fraction}");
        }
    }
}
