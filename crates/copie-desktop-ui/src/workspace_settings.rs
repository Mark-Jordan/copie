//! Floating settings window: category navigation on the left, the selected
//! section on the right. Every existing preference stays reachable here.
use super::*;

const BACKGROUND_OPACITY_SLIDER_WIDTH: f32 = 160.0;
const BACKGROUND_OPACITY_SLIDER_HEIGHT: f32 = 18.0;
const BACKGROUND_OPACITY_SLIDER_THUMB: f32 = 12.0;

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
        self.skills_ui.error = None;
        self.skills_ui.notice = None;
        self.skills_ui.loaded = false;
        self.refresh_skills(cx);
        self.reload_provider_settings(cx);
        if self.settings_section == SettingsSection::Agents {
            self.refresh_memory_health(cx);
        }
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
        self.agent_model_picker = None;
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
            .w(px(200.0))
            .h_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_4()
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
                            if item == SettingsSection::Skills {
                                this.refresh_skills(cx);
                            }
                            if item == SettingsSection::Providers {
                                this.reload_provider_settings(cx);
                            }
                            if item == SettingsSection::Agents {
                                this.refresh_memory_health(cx);
                            }
                            cx.notify();
                        }),
                    )
                    .child(crate::i18n::tr(item.label())),
            );
        }

        // A full-strength scrim would saturate the window back to opaque and
        // hide the opacity slider's own effect, so it only spends the alpha
        // the app background leaves free.
        let scrim = gpui::rgba(0x000000ff)
            .opacity(0.6 * (1.0 - crate::config::background_opacity()));
        div()
            .id("settings-overlay")
            .debug_selector(|| "settings-overlay".into())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(scrim)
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
                    .w(px(1120.0))
                    .h(px(760.0))
                    .max_w(relative(0.94))
                    .max_h(relative(0.90))
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.PANEL_BORDER_FOCUS)
                    .bg(theme.overlay_background())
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
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(theme.PANEL_BORDER)
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.TEXT)
                                    .child(crate::i18n::tr("Settings")),
                            )
                            .child(
                                div()
                                    .id("settings-close")
                                    .debug_selector(|| "settings-close".into())
                                    .px_4()
                                    .py_1p5()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .text_size(px(12.0))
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
                                    .px_5()
                                    .py_4()
                                    .text_size(px(12.0))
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
            SettingsSection::RemoteAccess => self.render_lan_settings(cx),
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
            SettingsSection::Terminal => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_terminal_settings(cx))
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
            SettingsSection::Skills => self.render_skills_settings_section(cx),
            SettingsSection::Providers => self.render_providers_settings_section(cx),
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
            .child(self.render_transcript_font_size_setting(cx))
            .child(self.render_sidebar_font_size_setting(cx))
            .child(self.render_theme_preset_list(cx))
            .into_any_element()
    }

    fn step_global_transcript_font_size(&mut self, direction: i32, cx: &mut Context<Self>) {
        let current = crate::config::transcript_font_size();
        let next = crate::config::normalize_transcript_font_size(
            current + direction as f32 * crate::config::TRANSCRIPT_FONT_SIZE_STEP,
        );
        if (next - current).abs() < 0.01 {
            return;
        }
        match crate::config::set_transcript_font_size(next) {
            Ok(_) => self.refresh_transcript_font_size(cx),
            Err(error) => eprintln!("failed to persist transcript font size: {error}"),
        }
    }

    fn reset_global_transcript_font_size(&mut self, cx: &mut Context<Self>) {
        let default = crate::config::TRANSCRIPT_FONT_SIZE_DEFAULT;
        if (crate::config::transcript_font_size() - default).abs() < 0.01 {
            return;
        }
        match crate::config::set_transcript_font_size(default) {
            Ok(_) => self.refresh_transcript_font_size(cx),
            Err(error) => eprintln!("failed to persist transcript font size: {error}"),
        }
    }

    fn refresh_transcript_font_size(&mut self, cx: &mut Context<Self>) {
        for slot in &self.slots {
            slot.panel.update(cx, |panel, cx| {
                panel.transcript_font_size_changed(cx);
            });
        }
        cx.notify();
    }

    fn render_transcript_font_size_setting(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let size = crate::config::transcript_font_size();
        let at_min = size <= crate::config::TRANSCRIPT_FONT_SIZE_MIN + 0.01;
        let at_max = size >= crate::config::TRANSCRIPT_FONT_SIZE_MAX - 0.01;
        let at_default =
            (size - crate::config::TRANSCRIPT_FONT_SIZE_DEFAULT).abs() < 0.01;
        let value = crate::config::format_transcript_font_size(size);
        let decrease = div()
            .id("settings-transcript-font-decrease")
            .debug_selector(|| "settings-transcript-font-decrease".into())
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.HEADER_BG)
            .text_color(if at_min { theme.TEXT_FAINT } else { theme.TEXT })
            .when(!at_min, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(theme.ACCENT_DIM))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.step_global_transcript_font_size(-1, cx);
                        }),
                    )
            })
            .child("−");
        let increase = div()
            .id("settings-transcript-font-increase")
            .debug_selector(|| "settings-transcript-font-increase".into())
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.HEADER_BG)
            .text_color(if at_max { theme.TEXT_FAINT } else { theme.TEXT })
            .when(!at_max, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(theme.ACCENT_DIM))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.step_global_transcript_font_size(1, cx);
                        }),
                    )
            })
            .child("+");
        let reset = div()
            .id("settings-transcript-font-reset")
            .debug_selector(|| "settings-transcript-font-reset".into())
            .px_3()
            .py_1()
            .rounded_full()
            .bg(theme.HEADER_BG)
            .text_size(px(10.0))
            .text_color(if at_default {
                theme.TEXT_FAINT
            } else {
                theme.TEXT
            })
            .when(!at_default, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(theme.ACCENT_DIM))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.reset_global_transcript_font_size(cx);
                        }),
                    )
            })
            .child(crate::i18n::tr("Restore default"));
        div()
            .id("settings-transcript-font-size")
            .debug_selector(|| "settings-transcript-font-size".into())
            .flex_none()
            .px_3()
            .py_2()
            .rounded_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .bg(theme.TOOL_BG)
            .child(
                div()
                    .min_w_0()
                    .text_color(theme.TEXT)
                    .child(crate::i18n::tr("Transcript font size")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(decrease)
                    .child(
                        div()
                            .debug_selector(|| "settings-transcript-font-value".into())
                            .min_w(px(34.0))
                            .text_center()
                            .text_color(theme.ACCENT)
                            .child(value),
                    )
                    .child(increase)
                    .child(reset),
            )
            .into_any_element()
    }

    pub(super) fn step_sidebar_font_size(&mut self, direction: i32, cx: &mut Context<Self>) {
        let current = crate::config::sidebar_font_size();
        let next = crate::config::normalize_sidebar_font_size(
            current + direction as f32 * crate::config::SIDEBAR_FONT_SIZE_STEP,
        );
        if (next - current).abs() < 0.01 {
            return;
        }
        match crate::config::set_sidebar_font_size(next) {
            Ok(_) => cx.notify(),
            Err(error) => eprintln!("failed to persist sidebar font size: {error}"),
        }
    }

    fn reset_sidebar_font_size(&mut self, cx: &mut Context<Self>) {
        let default = crate::config::SIDEBAR_FONT_SIZE_DEFAULT;
        if (crate::config::sidebar_font_size() - default).abs() < 0.01 {
            return;
        }
        match crate::config::set_sidebar_font_size(default) {
            Ok(_) => cx.notify(),
            Err(error) => eprintln!("failed to persist sidebar font size: {error}"),
        }
    }

    fn render_sidebar_font_size_setting(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let size = crate::config::sidebar_font_size();
        let at_min = size <= crate::config::SIDEBAR_FONT_SIZE_MIN + 0.01;
        let at_max = size >= crate::config::SIDEBAR_FONT_SIZE_MAX - 0.01;
        let at_default = (size - crate::config::SIDEBAR_FONT_SIZE_DEFAULT).abs() < 0.01;
        let step_button = |id: &'static str, label: &'static str, disabled: bool, direction: i32| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.HEADER_BG)
                .text_color(if disabled { theme.TEXT_FAINT } else { theme.TEXT })
                .when(!disabled, |el| {
                    el.cursor_pointer()
                        .hover(|el| el.bg(theme.ACCENT_DIM))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.step_sidebar_font_size(direction, cx);
                            }),
                        )
                })
                .child(label)
        };
        div()
            .id("settings-sidebar-font-size")
            .debug_selector(|| "settings-sidebar-font-size".into())
            .flex_none()
            .px_3()
            .py_2()
            .rounded_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .bg(theme.TOOL_BG)
            .child(
                div()
                    .min_w_0()
                    .text_color(theme.TEXT)
                    .child(crate::i18n::tr("Sidebar font size")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(step_button(
                        "settings-sidebar-font-decrease",
                        "−",
                        at_min,
                        -1,
                    ))
                    .child(
                        div()
                            .debug_selector(|| "settings-sidebar-font-value".into())
                            .min_w(px(34.0))
                            .text_center()
                            .text_color(theme.ACCENT)
                            .child(crate::config::format_sidebar_font_size(size)),
                    )
                    .child(step_button(
                        "settings-sidebar-font-increase",
                        "+",
                        at_max,
                        1,
                    ))
                    .child(
                        div()
                            .id("settings-sidebar-font-reset")
                            .debug_selector(|| "settings-sidebar-font-reset".into())
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(theme.HEADER_BG)
                            .text_size(px(10.0))
                            .text_color(if at_default {
                                theme.TEXT_FAINT
                            } else {
                                theme.TEXT
                            })
                            .when(!at_default, |el| {
                                el.cursor_pointer()
                                    .hover(|el| el.bg(theme.ACCENT_DIM))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.reset_sidebar_font_size(cx);
                                        }),
                                    )
                            })
                            .child(crate::i18n::tr("Restore default")),
                    ),
            )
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
            .child(self.render_background_opacity_setting(cx))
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
                            let next = !this.show_minimap;
                            if let Err(error) = crate::config::persist_minimap(next) {
                                this.status = crate::i18n::tr_fmt(
                                    "Could not save minimap setting: {}",
                                    &[&error.to_string()],
                                );
                                cx.notify();
                                return;
                            }
                            this.show_minimap = next;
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

    fn set_background_opacity_from_pointer(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.background_opacity_slider_bounds.get() else {
            return;
        };
        let travel = (f32::from(bounds.size.width) - BACKGROUND_OPACITY_SLIDER_THUMB).max(1.0);
        let fraction = ((f32::from(position.x - bounds.left())
            - BACKGROUND_OPACITY_SLIDER_THUMB / 2.0)
            / travel)
            .clamp(0.0, 1.0);
        let opacity = crate::config::BACKGROUND_OPACITY_MIN
            + fraction
                * (crate::config::BACKGROUND_OPACITY_MAX - crate::config::BACKGROUND_OPACITY_MIN);
        let opacity = crate::config::normalize_background_opacity(opacity);
        if (opacity - crate::config::background_opacity()).abs() < 0.0001 {
            return;
        }
        match crate::config::set_background_opacity(opacity) {
            Ok(_) => {
                cx.refresh_windows();
                cx.notify();
            }
            Err(error) => eprintln!("failed to persist background opacity: {error}"),
        }
    }

    fn render_background_opacity_setting(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let opacity = crate::config::background_opacity();
        let fraction = ((opacity - crate::config::BACKGROUND_OPACITY_MIN)
            / (crate::config::BACKGROUND_OPACITY_MAX - crate::config::BACKGROUND_OPACITY_MIN))
            .clamp(0.0, 1.0);
        let value = crate::config::format_background_opacity(opacity);
        let bounds_slot = self.background_opacity_slider_bounds.clone();
        let track = div()
            .id("settings-background-opacity-track")
            .debug_selector(|| "settings-background-opacity-track".into())
            .relative()
            .flex_none()
            .w(px(BACKGROUND_OPACITY_SLIDER_WIDTH))
            .h(px(BACKGROUND_OPACITY_SLIDER_HEIGHT))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_background_opacity_from_pointer(event.position, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if event.dragging() {
                    cx.stop_propagation();
                    this.set_background_opacity_from_pointer(event.position, cx);
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px((BACKGROUND_OPACITY_SLIDER_HEIGHT - 4.0) / 2.0))
                    .w_full()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(theme.PANEL_BORDER),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px((BACKGROUND_OPACITY_SLIDER_HEIGHT - 4.0) / 2.0))
                    .w(px(BACKGROUND_OPACITY_SLIDER_WIDTH * fraction))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(theme.ACCENT),
            )
            .child(
                div()
                    .absolute()
                    .left(px((BACKGROUND_OPACITY_SLIDER_WIDTH - BACKGROUND_OPACITY_SLIDER_THUMB)
                        * fraction))
                    .top(px((BACKGROUND_OPACITY_SLIDER_HEIGHT - BACKGROUND_OPACITY_SLIDER_THUMB)
                        / 2.0))
                    .size(px(BACKGROUND_OPACITY_SLIDER_THUMB))
                    .rounded_full()
                    .bg(theme.TEXT)
                    .border_1()
                    .border_color(theme.PANEL_BG),
            )
            .child(
                gpui::canvas(|_, _, _| (), move |rect, _, _, _| bounds_slot.set(Some(rect)))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            );
        div()
            .id("settings-background-opacity")
            .debug_selector(|| "settings-background-opacity".into())
            .flex_none()
            .px_3()
            .py_2()
            .rounded_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .bg(theme.TOOL_BG)
            .child(
                div()
                    .min_w_0()
                    .text_color(theme.TEXT)
                    .child(crate::i18n::tr("Background opacity")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(track)
                    .child(
                        div()
                            .debug_selector(|| "settings-background-opacity-value".into())
                            .min_w(px(34.0))
                            .text_right()
                            .text_color(theme.ACCENT)
                            .child(value),
                    ),
            )
            .into_any_element()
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
            ("terminal", "settings-terminal-shell"),
            ("terminal", "settings-agent-shell"),
            ("voice", "settings-voice-toggle"),
            ("agents", "settings-personal"),
            ("agents", "settings-subagents"),
            ("agents", "settings-swarm"),
            ("agents", "settings-background-wake"),
            ("agents", "settings-project-workers"),
            ("agents", "settings-task-leads-per-personal"),
            ("agents", "settings-direct-workers"),
            ("agents", "settings-clarify-rounds"),
            ("agents", "settings-clarify-timeout"),
            ("agents", "settings-compact-percent"),
            ("agents", "settings-project-budget"),
            ("agents", "settings-task-budget"),
            ("agents", "settings-compact-strategy"),
            ("agents", "settings-coordination"),
            ("agents", "settings-memory-auto-recall"),
            ("agents", "settings-memory-health"),
            ("agents", "settings-personal-model"),
            ("agents", "settings-project-model"),
            ("agents", "settings-worker-model"),
            ("skills", "settings-skills"),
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

    #[gpui::test]
    fn settings_memory_recall_toggle_and_health_summary(cx: &mut gpui::TestAppContext) {
        struct RestoreAgents(crate::config::AgentsConfig);
        impl Drop for RestoreAgents {
            fn drop(&mut self) {
                let _ = crate::config::set_agents(self.0.clone());
            }
        }
        let _restore = RestoreAgents(crate::config::agents());
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("settings-memory-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let agents = vcx.debug_bounds("settings-section-agents").unwrap();
        vcx.simulate_click(agents.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-memory-auto-recall").is_some());
        assert!(vcx.debug_bounds("settings-memory-health").is_some());
        let before = crate::config::agents().memory_auto_recall;
        let toggle = vcx.debug_bounds("settings-memory-auto-recall").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            crate::config::agents().memory_auto_recall,
            !before,
            "memory auto recall pill toggles the shared agent config"
        );
        let health = vcx.debug_bounds("settings-memory-health").unwrap();
        vcx.simulate_click(health.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        workspace.read_with(vcx, |workspace, _| {
            assert!(
                workspace.memory_health.is_some(),
                "memory health row computes and stores a summary"
            );
        });
    }

    #[gpui::test]
    fn transcript_font_size_controls_change_the_shared_default(cx: &mut gpui::TestAppContext) {
        let original = crate::config::transcript_font_size();
        struct RestoreFont(f32);
        impl Drop for RestoreFont {
            fn drop(&mut self) {
                let _ = crate::config::set_transcript_font_size(self.0);
            }
        }
        let _restore = RestoreFont(original);
        let session_id = "settings-transcript-font-test";
        let _ = crate::config::clear_session_transcript_font_size(session_id);
        crate::config::set_transcript_font_size(crate::config::TRANSCRIPT_FONT_SIZE_DEFAULT)
            .unwrap();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel(session_id, cx);
            workspace
        });
        vcx.run_until_parked();
        let panel = workspace
            .read_with(vcx, |workspace, _| workspace.test_panel(0))
            .expect("panel exists");
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let appearance = vcx.debug_bounds("settings-section-appearance").unwrap();
        vcx.simulate_click(appearance.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        let row = vcx
            .debug_bounds("settings-transcript-font-size")
            .expect("transcript font size setting paints");
        assert!(row.size.width > px(0.0));
        assert!(vcx.debug_bounds("settings-transcript-font-value").is_some());
        let default = crate::config::TRANSCRIPT_FONT_SIZE_DEFAULT;
        let step = crate::config::TRANSCRIPT_FONT_SIZE_STEP;

        let increase = vcx.debug_bounds("settings-transcript-font-increase").unwrap();
        vcx.simulate_click(increase.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(crate::config::transcript_font_size(), default + step);
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.transcript_font_size()),
            default + step,
            "panels without an override follow the shared default"
        );

        let decrease = vcx.debug_bounds("settings-transcript-font-decrease").unwrap();
        vcx.simulate_click(decrease.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(crate::config::transcript_font_size(), default);

        for _ in 0..2 {
            let increase = vcx.debug_bounds("settings-transcript-font-increase").unwrap();
            vcx.simulate_click(increase.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
        }
        assert_eq!(crate::config::transcript_font_size(), default + step * 2.0);
        let reset = vcx.debug_bounds("settings-transcript-font-reset").unwrap();
        vcx.simulate_click(reset.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(crate::config::transcript_font_size(), default);
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.transcript_font_size()),
            default
        );
        let _ = crate::config::clear_session_transcript_font_size(session_id);
    }

    #[gpui::test]
    fn background_opacity_slider_changes_the_whole_app_theme(cx: &mut gpui::TestAppContext) {
        let _theme = crate::theme::test_theme_lock();
        let original_preset = Theme::active_preset();
        Theme::select(ThemePreset::NeutralDark);
        let original = crate::config::background_opacity();
        struct RestoreOpacity(f32);
        impl Drop for RestoreOpacity {
            fn drop(&mut self) {
                let _ = crate::config::set_background_opacity(self.0);
            }
        }
        let _restore = RestoreOpacity(original);
        crate::config::set_background_opacity(1.0).unwrap();
        assert!(!Theme::global().is_translucent());

        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("settings-opacity-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();

        let row = vcx
            .debug_bounds("settings-background-opacity")
            .expect("background opacity setting paints");
        assert!(row.size.width > px(0.0));
        assert!(vcx.debug_bounds("settings-background-opacity-value").is_some());
        let track = vcx
            .debug_bounds("settings-background-opacity-track")
            .expect("background opacity slider track paints");

        // The left end reaches the minimum and turns every window translucent.
        vcx.simulate_click(
            gpui::point(track.left() + px(1.0), track.center().y),
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert_eq!(
            crate::config::background_opacity(),
            crate::config::BACKGROUND_OPACITY_MIN
        );
        assert_eq!(
            crate::config::format_background_opacity(crate::config::background_opacity()),
            "20%"
        );
        assert!(Theme::global().is_translucent());
        // Below full opacity the window drops the acrylic blur so the desktop
        // actually shows through instead of washing the tint out.
        assert_eq!(
            Theme::window_background(),
            gpui::WindowBackgroundAppearance::Transparent
        );
        assert!(
            vcx.debug_bounds("settings-background-opacity")
                .is_some(),
            "the settings dialog stays open while dragging"
        );

        // The right end returns to a fully opaque window.
        let track = vcx
            .debug_bounds("settings-background-opacity-track")
            .expect("background opacity slider track paints");
        vcx.simulate_click(
            gpui::point(track.right() - px(1.0), track.center().y),
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert_eq!(
            crate::config::background_opacity(),
            crate::config::BACKGROUND_OPACITY_MAX
        );
        assert!(!Theme::global().is_translucent());
        assert_eq!(
            Theme::window_background(),
            gpui::WindowBackgroundAppearance::Opaque
        );

        // Pressing and dragging keeps updating the shared opacity.
        let track = vcx
            .debug_bounds("settings-background-opacity-track")
            .expect("background opacity slider track paints");
        vcx.simulate_mouse_down(
            track.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        let middle = crate::config::background_opacity();
        assert!(
            middle > crate::config::BACKGROUND_OPACITY_MIN
                && middle < crate::config::BACKGROUND_OPACITY_MAX
        );
        vcx.simulate_mouse_move(
            gpui::point(track.left() + px(2.0), track.center().y),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert_eq!(
            crate::config::background_opacity(),
            crate::config::BACKGROUND_OPACITY_MIN
        );
        vcx.simulate_mouse_up(
            gpui::point(track.left() + px(2.0), track.center().y),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert_eq!(
            crate::config::background_opacity(),
            crate::config::BACKGROUND_OPACITY_MIN
        );
        Theme::select(original_preset);
    }
}
