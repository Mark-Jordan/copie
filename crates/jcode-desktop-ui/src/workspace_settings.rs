//! Floating settings window: category navigation on the left, the selected
//! section on the right. Every existing preference stays reachable here.
use super::*;

impl Workspace {
    /// Sections shown in the settings window for this kind of window.
    pub(super) fn available_settings_sections(&self) -> Vec<SettingsSection> {
        SettingsSection::ALL.to_vec()
    }

    fn active_settings_section(&self) -> SettingsSection {
        let available = self.available_settings_sections();
        if available.contains(&self.settings_section) {
            self.settings_section
        } else {
            available
                .first()
                .copied()
                .unwrap_or(SettingsSection::Appearance)
        }
    }

    pub(super) fn open_settings_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && self.sidebar_view != SidebarView::Settings {
            self.settings_return_view = Some(self.sidebar_view);
        }
        self.settings_open = true;
        self.sidebar_view = SidebarView::Settings;
        if !self.single_panel {
            self.show_sidebar = true;
            self.compact_sidebar_open =
                responsive::is_compact(f32::from(window.viewport_size().width));
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open && self.sidebar_view != SidebarView::Settings {
            return;
        }
        self.settings_open = false;
        if let Some(view) = self.settings_return_view.take() {
            self.sidebar_view = view;
        } else if self.sidebar_view == SidebarView::Settings {
            self.sidebar_view = SidebarView::Sessions;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Theme presets shared by the sidebar Theme tab and the settings window.
    pub(super) fn render_theme_preset_list(&self, cx: &mut Context<Self>) -> gpui::Div {
        let active = Theme::active_preset();
        let mut list = div().flex().flex_col().gap_2();
        for (index, preset) in ThemePreset::ALL.into_iter().enumerate() {
            list = list.child(
                div()
                    .id(("theme-preset", index))
                    .debug_selector(move || format!("theme-preset-{index}"))
                    .flex_none()
                    .px_3()
                    .py_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_color(if preset == active {
                        Theme::global().ACCENT
                    } else {
                        Theme::global().TEXT
                    })
                    .when(preset == active, |el| el.bg(Theme::global().ACCENT_DIM))
                    .hover(|el| el.bg(Theme::global().TOOL_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.select_theme(preset, cx)),
                    )
                    .child(if preset == active {
                        format!("{}  ✓", crate::i18n::tr(preset.label()))
                    } else {
                        crate::i18n::tr(preset.label()).to_owned()
                    }),
            );
        }
        list
    }

    pub(super) fn render_settings_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let section = self.active_settings_section();
        let sections = self.available_settings_sections();
        let dialog_selector = if self.single_panel {
            "standalone-settings"
        } else {
            "workspace-settings"
        };
        let mut navigation = div()
            .flex_none()
            .w(px(190.0))
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(theme.HEADER_BG)
            .border_r_1()
            .border_color(theme.PANEL_BORDER)
            .text_size(px(12.0));
        for item in sections {
            let selected = item == section;
            navigation = navigation.child(
                div()
                    .id(gpui::ElementId::Name(
                        format!("settings-section-{}", item.id()).into(),
                    ))
                    .debug_selector(move || format!("settings-section-{}", item.id()))
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .bg(if selected {
                        theme.ACCENT_DIM
                    } else {
                        theme.HEADER_BG
                    })
                    .text_color(if selected { theme.ACCENT } else { theme.TEXT })
                    .hover(|el| el.bg(theme.TOOL_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.settings_section = item;
                            cx.notify();
                        }),
                    )
                    .child(crate::i18n::tr(item.label())),
            );
        }

        div()
            .id("settings-overlay")
            .debug_selector(|| "settings-overlay".into())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000099))
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.close_settings(window, cx);
                }),
            )
            .child(
                div()
                    .id("settings-dialog")
                    .debug_selector(move || dialog_selector.into())
                    .w(px(780.0))
                    .h(px(560.0))
                    .max_w(relative(0.92))
                    .max_h(relative(0.88))
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.PANEL_BORDER_FOCUS)
                    .bg(theme.PANEL_BG)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_none()
                            .px_4()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(theme.PANEL_BORDER)
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(crate::i18n::tr("Settings")),
                            )
                            .child(
                                div()
                                    .id("settings-close")
                                    .debug_selector(|| "settings-close".into())
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(11.0))
                                    .text_color(theme.TEXT)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_settings(window, cx);
                                    }))
                                    .child(crate::i18n::tr("Close")),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_row()
                            .child(navigation)
                            .child(
                                div()
                                    .id("settings-content")
                                    .debug_selector(|| "settings-content".into())
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .p_4()
                                    .text_size(px(11.0))
                                    .child(self.render_settings_section(section, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_section(
        &self,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match section {
            SettingsSection::Workspace => self.render_workspace_settings_section(cx),
            SettingsSection::Appearance => self.render_appearance_settings_section(cx),
            SettingsSection::Language => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_language_setting(cx))
                .into_any_element(),
            SettingsSection::Shortcuts => self.render_shortcuts_settings_section(cx),
            SettingsSection::Sound => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_sound_settings(cx))
                .into_any_element(),
            SettingsSection::Voice => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_voice_settings(cx))
                .into_any_element(),
            SettingsSection::Agents => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_agent_settings(cx))
                .into_any_element(),
        }
    }

    fn render_appearance_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(crate::i18n::tr("Appearance")),
            )
            .child(
                div()
                    .text_color(Theme::global().TEXT_DIM)
                    .child(crate::i18n::tr("Choose a palette. Changes save automatically.")),
            )
            .child(self.render_theme_preset_list(cx))
            .into_any_element()
    }

    fn render_workspace_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let mut section = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(crate::i18n::tr("Workspace")),
            );
        section = section
            .child(
                div()
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr("Current window")),
            )
            .child(
                div()
                    .id("settings-minimap")
                    .debug_selector(|| "settings-minimap".into())
                    .flex_none()
                    .px_2()
                    .py_2()
                    .rounded_sm()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .bg(theme.PANEL_BG)
                    .hover(|el| el.bg(theme.TOOL_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.show_minimap = !this.show_minimap;
                            cx.notify();
                        }),
                    )
                    .child(crate::i18n::tr("Workspace minimap"))
                    .child(
                        div()
                            .text_color(if self.show_minimap {
                                theme.ACCENT
                            } else {
                                theme.TEXT_DIM
                            })
                            .child(if self.show_minimap {
                                crate::i18n::tr("On")
                            } else {
                                crate::i18n::tr("Off")
                            }),
                    ),
            );
        let folder_tabs = self.layout_mode == crate::config::LayoutMode::FolderTabs;
        section = section.child(
            div()
                .id("settings-folder-tabs")
                .debug_selector(|| "settings-folder-tabs".into())
                .flex_none()
                .px_2()
                .py_2()
                .rounded_sm()
                .flex()
                .justify_between()
                .gap_2()
                .cursor_pointer()
                .bg(theme.PANEL_BG)
                .hover(|el| el.bg(theme.TOOL_BG))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.layout_mode =
                            if this.layout_mode == crate::config::LayoutMode::FolderTabs {
                                crate::config::LayoutMode::Normal
                            } else {
                                crate::config::LayoutMode::FolderTabs
                            };
                        this.camera_dirty.fill(true);
                        if let Err(error) = crate::config::persist_layout_mode(this.layout_mode) {
                            eprintln!("failed to persist workspace layout mode: {error}");
                        }
                        cx.notify();
                    }),
                )
                .child(crate::i18n::tr("Workspace layout"))
                .child(
                    div()
                        .text_color(if folder_tabs {
                            theme.ACCENT
                        } else {
                            theme.TEXT_DIM
                        })
                        .child(if folder_tabs {
                            crate::i18n::tr("Folder tabs")
                        } else {
                            crate::i18n::tr("Normal")
                        }),
                ),
        );
        section.into_any_element()
    }

    fn render_shortcuts_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let enabled = self.showcase_mode;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(crate::i18n::tr("Shortcuts")),
            )
            .child(
                div()
                    .id("settings-showcase")
                    .debug_selector(|| "settings-showcase".into())
                    .flex_none()
                    .px_2()
                    .py_2()
                    .rounded_sm()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .bg(theme.PANEL_BG)
                    .hover(|el| el.bg(theme.TOOL_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.toggle_showcase(&ToggleShowcase, window, cx);
                        }),
                    )
                    .child(crate::i18n::tr("Show pressed shortcuts"))
                    .child(
                        div()
                            .text_color(if enabled {
                                theme.ACCENT
                            } else {
                                theme.TEXT_DIM
                            })
                            .child(if enabled {
                                crate::i18n::tr("On")
                            } else {
                                crate::i18n::tr("Off")
                            }),
                    ),
            )
            .child(
                div()
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr(
                        "Show the shortcut and action on screen while you use the workspace.",
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn settings_modal_opens_from_the_sidebar_and_closes_with_escape(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("settings-modal-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-overlay").is_some());
        assert!(vcx.debug_bounds("workspace-settings").is_some());
        assert!(vcx.debug_bounds("settings-close").is_some());
        workspace.read_with(vcx, |w, _| assert!(w.settings_open));

        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-overlay").is_none());
        workspace.read_with(vcx, |w, _| assert!(!w.settings_open));
    }

    #[gpui::test]
    fn settings_modal_switches_categories_without_losing_state(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("settings-sections-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let initial_minimap = workspace.read_with(vcx, |w, _| w.show_minimap);
        let minimap = vcx.debug_bounds("settings-minimap").unwrap();
        vcx.simulate_click(minimap.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |w, _| w.show_minimap),
            !initial_minimap
        );

        let language = vcx.debug_bounds("settings-section-language").unwrap();
        vcx.simulate_click(language.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-language").is_some());
        assert!(vcx.debug_bounds("settings-minimap").is_none());
        workspace.read_with(vcx, |w, _| {
            assert_eq!(w.settings_section, SettingsSection::Language)
        });

        let appearance = vcx.debug_bounds("settings-section-appearance").unwrap();
        vcx.simulate_click(appearance.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("theme-preset-0").is_some());

        let workspace_nav = vcx.debug_bounds("settings-section-workspace").unwrap();
        vcx.simulate_click(workspace_nav.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |w, _| w.show_minimap),
            !initial_minimap,
            "category switches preserve earlier setting changes"
        );
    }

    #[gpui::test]
    fn settings_modal_closes_from_backdrop_and_close_button(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("settings-close-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let close = vcx.debug_bounds("settings-close").unwrap();
        vcx.simulate_click(close.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-overlay").is_none());

        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let overlay = vcx.debug_bounds("settings-overlay").unwrap();
        // Click near the overlay edge, outside the centered dialog.
        vcx.simulate_click(
            gpui::point(overlay.left() + px(8.0), overlay.top() + px(8.0)),
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-overlay").is_none());
        workspace.read_with(vcx, |w, _| assert!(!w.settings_open));
    }

    #[gpui::test]
    fn settings_modal_keeps_every_existing_setting_reachable(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("settings-all-sections-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        for (section, selector) in [
            ("workspace", "settings-minimap"),
            ("appearance", "theme-preset-0"),
            ("language", "settings-language"),
            ("shortcuts", "settings-showcase"),
            ("sound", "settings-sounds"),
            ("voice", "settings-voice-toggle"),
            ("agents", "settings-subagents"),
        ] {
            let navigation = vcx
                .debug_bounds(Box::leak(
                    format!("settings-section-{section}").into_boxed_str(),
                ))
                .unwrap_or_else(|| panic!("missing settings section {section}"));
            vcx.simulate_click(navigation.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "missing {selector} in the {section} section"
            );
        }
    }
}
