//! Which shell a terminal panel or agent session starts. The host owns the
//! terminal PTY and the pi extension owns agent commands, so each saved choice
//! applies without restarting the app.
use super::*;
use crate::terminal_shell;

impl Workspace {
    pub(super) fn render_terminal_settings(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let current = crate::config::terminal_shell();
        let resolved = terminal_shell::resolve_configured();
        let agent_current = crate::config::agent_shell();
        let agent_resolved = terminal_shell::resolve_agent(&agent_current);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mt_2()
            .child(
                div()
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr("Terminal · all windows")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .id("settings-terminal-shell")
                    .debug_selector(|| "settings-terminal-shell".into())
                    .child(crate::i18n::tr("Shell for new terminal panels"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(terminal_shell::CHOICES.into_iter().map(|choice| {
                                let selected = terminal_shell::spec_id(&current) == choice;
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("settings-shell-{choice}").into(),
                                    ))
                                    .debug_selector(move || format!("settings-shell-{choice}"))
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
                                            this.select_terminal_shell(choice, cx);
                                        }),
                                    )
                                    .child(shell_choice_label(choice))
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_DIM)
                            .debug_selector(|| "settings-shell-active".into())
                            .child(crate::i18n::tr_fmt(
                                "Next terminal: {}",
                                &[&resolved.label()],
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .id("settings-agent-shell")
                    .debug_selector(|| "settings-agent-shell".into())
                    .child(crate::i18n::tr("Agent shell"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(terminal_shell::AGENT_CHOICES.into_iter().map(|choice| {
                                let selected = terminal_shell::spec_id(&agent_current) == choice;
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("settings-agent-shell-{choice}").into(),
                                    ))
                                    .debug_selector(move || {
                                        format!("settings-agent-shell-{choice}")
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
                                            this.select_agent_shell(choice, cx);
                                        }),
                                    )
                                    .child(agent_shell_choice_label(choice))
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.TEXT_DIM)
                            .debug_selector(|| "settings-agent-shell-active".into())
                            .child(crate::i18n::tr_fmt(
                                "Agent shell: {}",
                                &[&agent_resolved.label()],
                            )),
                    ),
            )
            .child(
                div()
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr(
                        "Auto uses Git Bash when it is installed and PowerShell otherwise. Terminal panels and agent sessions have separate settings. Set a custom executable path with `[terminal] shell` or `[agents] shell` in config.toml.",
                    )),
            )
            .into_any_element()
    }

    pub(super) fn select_terminal_shell(&mut self, choice: &str, cx: &mut Context<Self>) {
        let current = crate::config::terminal_shell();
        if terminal_shell::spec_id(&current) == choice {
            return;
        }
        if let Err(error) = crate::config::set_terminal_shell(choice) {
            self.status = error;
            cx.notify();
            return;
        }
        let label = terminal_shell::resolve_configured().label();
        self.status = crate::i18n::tr_fmt("Terminal shell: {}", &[&label]);
        cx.notify();
    }

    pub(super) fn select_agent_shell(&mut self, choice: &str, cx: &mut Context<Self>) {
        let current = crate::config::agent_shell();
        if terminal_shell::spec_id(&current) == choice {
            return;
        }
        if let Err(error) = crate::config::set_agent_shell(choice) {
            self.status = error;
            cx.notify();
            return;
        }
        let label = terminal_shell::resolve_agent(&crate::config::agent_shell()).label();
        self.status = crate::i18n::tr_fmt("Agent shell: {}", &[&label]);
        cx.notify();
    }
}

fn shell_choice_label(choice: &str) -> String {
    match choice {
        terminal_shell::AUTO => crate::i18n::tr("Auto").to_owned(),
        terminal_shell::POWERSHELL => "PowerShell".to_owned(),
        terminal_shell::GIT_BASH => "Git Bash".to_owned(),
        _ => crate::i18n::tr("Command Prompt").to_owned(),
    }
}

fn agent_shell_choice_label(choice: &str) -> String {
    match choice {
        terminal_shell::AUTO => crate::i18n::tr("Auto").to_owned(),
        terminal_shell::GIT_BASH => "Git Bash".to_owned(),
        terminal_shell::POWERSHELL => "PowerShell".to_owned(),
        _ => choice.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn shell_pills_select_and_persist_the_choice(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            crate::i18n::set_language(crate::i18n::Language::En);
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.push_test_panel("terminal-shell-test", cx);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let terminal = vcx.debug_bounds("settings-section-terminal").unwrap();
        vcx.simulate_click(terminal.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        let bash = vcx.debug_bounds("settings-shell-git_bash").unwrap();
        vcx.simulate_click(bash.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| crate::config::terminal_shell()),
            terminal_shell::GIT_BASH
        );

        let powershell = vcx.debug_bounds("settings-shell-powershell").unwrap();
        vcx.simulate_click(powershell.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| crate::config::terminal_shell()),
            terminal_shell::POWERSHELL
        );

        let agent_bash = vcx
            .debug_bounds("settings-agent-shell-git_bash")
            .unwrap();
        vcx.simulate_click(agent_bash.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| crate::config::agent_shell()),
            terminal_shell::GIT_BASH
        );

        let agent_powershell = vcx
            .debug_bounds("settings-agent-shell-powershell")
            .unwrap();
        vcx.simulate_click(agent_powershell.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            workspace.read_with(vcx, |_, _| crate::config::agent_shell()),
            terminal_shell::POWERSHELL
        );
    }
}
