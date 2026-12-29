//! pi extension dialogs the desktop cannot display yet.
//!
//! pi's extensions ask for confirmations, choices and text through the RPC
//! `extension_ui_request` sub-protocol. The desktop has no dialog surface, so
//! the harness answers every one of them with `cancelled` the moment it
//! arrives: the default deny, never a chosen option. Without a trace in the
//! transcript the agent looks like it gave up for no reason, so the automatic
//! refusal leaves a neutral, copyable note saying what pi asked.
use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtensionDialogNotice {
    /// pi's dialog method: `select`, `confirm`, `input` or `editor`.
    pub(super) method: String,
    /// The dialog's title, empty when pi sent none.
    pub(super) title: String,
    /// The confirm message, select options, input placeholder or editor
    /// prefill, empty when pi sent none.
    pub(super) detail: String,
}

impl ExtensionDialogNotice {
    pub(super) fn new(method: String, title: String, detail: String) -> Self {
        Self {
            method,
            title,
            detail,
        }
    }

    /// Heading naming the dialog pi asked for.
    pub(super) fn heading(&self) -> String {
        crate::i18n::tr_fmt("pi-gui cancelled pi's {} dialog", &[self.method.as_str()])
    }

    /// The dialog's own title, when pi supplied one.
    pub(super) fn title_line(&self) -> Option<String> {
        if self.title.is_empty() {
            return None;
        }
        Some(crate::i18n::tr_fmt("Title: {}", &[self.title.as_str()]))
    }

    /// The rest of what pi asked, labelled by the field pi used.
    pub(super) fn detail_line(&self) -> Option<String> {
        if self.detail.is_empty() {
            return None;
        }
        let template = match self.method.as_str() {
            "select" => "Options: {}",
            "confirm" => "Message: {}",
            "input" => "Placeholder: {}",
            "editor" => "Prefill: {}",
            _ => "Details: {}",
        };
        Some(crate::i18n::tr_fmt(template, &[self.detail.as_str()]))
    }

    /// Why nothing was approved: the desktop cannot render the dialog, so pi
    /// received a cancellation and the step waiting on the answer did not run.
    pub(super) fn explanation(&self) -> String {
        crate::i18n::tr(
            "The desktop cannot show extension dialogs yet, so this request was answered \"cancelled\" — the default answer is no. The extension never received your input, so the step it was waiting on did not run.",
        )
        .to_string()
    }

    /// Complete plain text for the Copy pill.
    pub(super) fn text(&self) -> String {
        let mut lines = vec![self.heading()];
        if let Some(title) = self.title_line() {
            lines.push(title);
        }
        if let Some(detail) = self.detail_line() {
            lines.push(detail);
        }
        lines.push(self.explanation());
        lines.join("\n")
    }
}

impl Panel {
    /// Record that pi asked for a dialog the desktop cannot show, so the
    /// automatic refusal is visible instead of looking like a stalled agent.
    pub(crate) fn note_extension_dialog(
        &mut self,
        method: String,
        title: String,
        detail: String,
        cx: &mut Context<Self>,
    ) {
        self.items
            .push(Item::ExtensionDialog(ExtensionDialogNotice::new(
                method, title, detail,
            )));
        self.transcript_measurements.dirty = true;
        self.stick_to_bottom = true;
        cx.notify();
    }

    pub(super) fn render_extension_dialog_notice(
        &self,
        index: usize,
        notice: &ExtensionDialogNotice,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .debug_selector(|| "extension-dialog-notice".into())
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_xl()
            .bg(Theme::global().HEADER_BG)
            .text_size(markdown::scaled_px(12.))
            .text_color(Theme::global().TEXT_DIM)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Theme::global().TEXT)
                    .child(text_selection::plain(
                        self.transcript_selection.clone(),
                        format!("{index}-extension-dialog-heading"),
                        notice.heading(),
                        window,
                        cx,
                    )),
            )
            .when_some(notice.title_line(), |el, title| {
                el.child(text_selection::plain(
                    self.transcript_selection.clone(),
                    format!("{index}-extension-dialog-title"),
                    title,
                    window,
                    cx,
                ))
            })
            .when_some(notice.detail_line(), |el, detail| {
                el.child(text_selection::plain(
                    self.transcript_selection.clone(),
                    format!("{index}-extension-dialog-detail"),
                    detail,
                    window,
                    cx,
                ))
            })
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(text_selection::plain(
                        self.transcript_selection.clone(),
                        format!("{index}-extension-dialog-explanation"),
                        notice.explanation(),
                        window,
                        cx,
                    )))
                    .child(super::recovery::copy_pill(
                        "extension-dialog-copy",
                        index,
                        notice.text(),
                    )),
            )
            .into_any_element()
    }
}
