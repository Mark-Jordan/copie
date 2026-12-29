//! Interface language selector. App-wide and persisted, like sound effects.
use super::*;
use crate::i18n::{self, Language};

impl Workspace {
    pub(super) fn render_language_setting(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let active = i18n::language();
        let theme = Theme::global();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mt_2()
            .child(
                div()
                    .text_color(theme.TEXT_DIM)
                    .child(i18n::tr("Language · all windows")),
            )
            .child(
                div()
                    .id("settings-language")
                    .debug_selector(|| "settings-language".into())
                    .flex()
                    .flex_col()
                    .gap_1()
                    // A narrow sidebar cannot fit the label and both pills on
                    // one line, so the pills sit under their label.
                    .child(i18n::tr("Interface language"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(Language::ALL.into_iter().map(|language| {
                                let selected = language == active;
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("settings-language-{}", language.id()).into(),
                                    ))
                                    .debug_selector(move || {
                                        format!("settings-language-{}", language.id())
                                    })
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(if selected {
                                        theme.ACCENT
                                    } else {
                                        theme.TEXT.opacity(0.06)
                                    })
                                    .text_color(if selected {
                                        theme.canvas_ink()
                                    } else {
                                        theme.TEXT
                                    })
                                    .hover(move |el| {
                                        if selected {
                                            el.opacity(0.9)
                                        } else {
                                            el.bg(theme.ACCENT.opacity(0.08))
                                        }
                                    })
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_language(language, cx);
                                        }),
                                    )
                                    // A language is always named in itself, never
                                    // translated: 中文 stays 中文 in English.
                                    .child(language.label())
                            })),
                    ),
            )
            .into_any_element()
    }

    /// Switch the interface language for every window and remember the choice.
    pub(super) fn select_language(&mut self, language: Language, cx: &mut Context<Self>) {
        if i18n::language() == language {
            return;
        }
        if let Err(error) = crate::config::persist_language(language) {
            self.status = i18n::tr_fmt(
                "Could not save language setting: {}",
                &[&error.to_string()],
            );
            cx.notify();
            return;
        }
        i18n::set_language(language);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn language_pills_switch_the_interface_and_survive_a_rerender(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            i18n::set_language(Language::En);
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("language-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("workspace-settings").is_some());
        let language = vcx.debug_bounds("settings-section-language").unwrap();
        vcx.simulate_click(language.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| i18n::language()),
            Language::En
        );

        let chinese = vcx.debug_bounds("settings-language-zh_hans").unwrap();
        vcx.simulate_click(chinese.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| i18n::language()),
            Language::ZhHans
        );
        assert_eq!(i18n::tr("Settings"), "设置");

        let english = vcx.debug_bounds("settings-language-en").unwrap();
        vcx.simulate_click(english.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| i18n::language()),
            Language::En
        );
        assert_eq!(i18n::tr("Settings"), "Settings");
    }

    #[test]
    fn every_language_has_a_distinct_stable_id() {
        let mut ids: Vec<&str> = Language::ALL.iter().map(|language| language.id()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len());
        for language in Language::ALL {
            assert_eq!(Language::from_id(language.id()), Some(language));
        }
    }
}
