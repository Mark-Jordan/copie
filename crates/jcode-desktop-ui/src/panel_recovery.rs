//! Native recovery actions. Route changes never pass through the composer.
use super::*;
use gpui::AnyElement;

// Provider errors can embed nested causes and setup instructions. Present a
// short native summary; Copy details retains the complete original. pi owns
// provider authentication, so the desktop never suggests logging in or
// switching models.
pub(super) fn native_error_message(message: &str) -> String {
    crate::i18n::tr_dyn(&crate::friendly_error::summarize(message)).to_owned()
}

/// A compact pill which copies the complete original text.
pub(super) fn copy_pill(id: &'static str, index: usize, text: String) -> gpui::Stateful<gpui::Div> {
    action_pill(id, index, crate::i18n::tr("Copy")).on_click(move |_, _, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        cx.stop_propagation();
    })
}

fn action_pill(id: &'static str, index: usize, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id((id, index))
        .debug_selector(move || id.into())
        .flex_none()
        .px_2p5()
        .py(px(2.))
        .rounded_full()
        .bg(Theme::global().ACCENT_DIM)
        .text_size(crate::markdown::scaled_px(11.))
        .text_color(Theme::global().TEXT)
        .cursor_pointer()
        .hover(|el| el.opacity(0.8))
        .child(crate::i18n::tr(label))
}

impl Panel {
    fn can_resume_error(&self, index: usize, message: &str) -> bool {
        let confirmed_failure = match self.items.get(index) {
            Some(Item::Error(current)) => current == message,
            Some(Item::Stopped(notice)) => {
                notice.shows_error() && !notice.provisional && notice.detail == message
            }
            _ => false,
        };
        let retryable = match jcode_sdk::classify_failure(message, None) {
            jcode_sdk::FailureKind::Transient => true,
            jcode_sdk::FailureKind::RateLimited { retry_after } => {
                retry_after.is_none_or(|wait| wait <= jcode_sdk::turn_retry::MAX_RATE_LIMIT_WAIT)
            }
            jcode_sdk::FailureKind::Permanent => false,
        };
        retryable
            && matches!(self.status.as_str(), "idle" | "connected")
            && !self.activity_active()
            && !self.is_pending_session()
            && self.pending_users.is_empty()
            // Queued user requests take priority over a synthetic continuation.
            && !self.has_queued_prompts()
            && confirmed_failure
            && self.items[index + 1..]
                .iter()
                .all(|item| matches!(item, Item::ResponseStats(_)))
    }

    fn resume_failed_turn(&mut self, index: usize, message: &str, cx: &mut Context<Self>) {
        // Recheck at click time: the runtime may have started retrying since
        // this pill was painted. Never replay the original user payload.
        if self.can_resume_error(index, message) {
            self.submit_or_queue(
                crate::i18n::tr("Continue the task from where you left off. Do not repeat tool calls or edits that already completed.")
                    .into(),
                Vec::new(),
                false,
                cx,
            );
        }
    }

    pub(crate) fn toggle_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recovery_picker_open {
            self.recovery_picker_open = false;
        } else if self.model_picker_open {
            self.close_model_picker(cx);
        } else {
            self.open_recovery_models(cx);
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    pub(super) fn open_recovery_models(&mut self, cx: &mut Context<Self>) {
        self.login = None;
        if self.available_models.is_empty() {
            self.recovery_picker_open = true;
        } else {
            self.open_model_picker(cx);
        }
        self.focus_pending = true;
        cx.notify();
    }

    pub(super) fn render_recovery_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .debug_selector(|| "recovery-model-picker".into())
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .bg(Theme::global().HEADER_BG)
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(crate::i18n::tr("Choose a model"))
                    .child(
                        div()
                            .id("recovery-model-close")
                            .debug_selector(|| "recovery-model-close".into())
                            .cursor_pointer()
                            .child(crate::i18n::tr("Close"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recovery_picker_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.available_models.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .id("recovery-refresh-models")
                                .debug_selector(|| "recovery-refresh-models".into())
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|el| el.bg(Theme::global().ACCENT_DIM))
                                .child(crate::i18n::tr("Refresh choices"))
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.bridge.send(Command::RefreshRuntime {
                                        session_id: this.session_id.clone(),
                                    });
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_recovery_error(
        &self,
        index: usize,
        message: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let details = message.to_string();
        div()
            .debug_selector(|| "recovery-error".into())
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_xl()
            .bg(Theme::global().ERROR_BG)
            .text_size(crate::markdown::scaled_px(12.))
            .text_color(Theme::global().ERROR)
            .child(text_selection::plain(
                self.transcript_selection.clone(),
                format!("{index}-error"),
                native_error_message(message),
                window,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(copy_pill("recovery-copy", index, details))
                    .when(self.can_resume_error(index, message), |el| {
                        let message = message.to_owned();
                        el.child(
                            action_pill("recovery-resume", index, crate::i18n::tr("Resume"))
                                .on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.resume_failed_turn(index, &message, cx);
                                cx.stop_propagation();
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "panel_recovery_tests.rs"]
mod tests;
