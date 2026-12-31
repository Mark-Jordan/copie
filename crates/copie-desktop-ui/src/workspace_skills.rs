//! Skills settings: discover Pi skills on disk, enable or disable them through
//! Pi's settings overrides, and delete them after an explicit second click.
use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::skills;

pub(super) struct SkillState {
    pub catalog: skills::SkillCatalog,
    pub roots: Option<skills::SkillRoots>,
    pub loaded: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub pending_delete: Option<PathBuf>,
    #[cfg(test)]
    test_roots: Option<skills::SkillRoots>,
}

impl SkillState {
    pub(super) fn new() -> Self {
        Self {
            catalog: skills::SkillCatalog::default(),
            roots: None,
            loaded: false,
            error: None,
            notice: None,
            pending_delete: None,
            #[cfg(test)]
            test_roots: None,
        }
    }

    #[cfg(test)]
    pub(super) fn new_for_test() -> Self {
        let mut state = Self::new();
        state.test_roots = Some(isolated_test_roots());
        state.loaded = true;
        state
    }
}

#[cfg(test)]
fn isolated_test_roots() -> skills::SkillRoots {
    skills::SkillRoots {
        agent_dir: PathBuf::from("__copie_test_no_skills__"),
        home_dir: None,
        working_dir: None,
    }
}

impl Workspace {
    fn skill_working_dir(&self, cx: &App) -> Option<PathBuf> {
        self.slots
            .get(self.active)
            .filter(|slot| !slot.closing)
            .and_then(|slot| {
                let panel = slot.panel.read(cx);
                if harness::remote_host(&panel.session_id).is_some() {
                    return None;
                }
                panel.working_dir.clone()
            })
            .map(|dir| PathBuf::from(dir.trim()))
            .filter(|path| path.is_absolute() && path.is_dir())
            .or_else(|| {
                self.default_working_dir()
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute() && path.is_dir())
            })
    }

    fn current_skill_roots(&self, cx: &App) -> skills::SkillRoots {
        #[cfg(test)]
        if let Some(roots) = &self.skills_ui.test_roots {
            return roots.clone();
        }
        skills::SkillRoots::current(self.skill_working_dir(cx))
    }

    pub(super) fn refresh_skills(&mut self, cx: &mut Context<Self>) {
        let roots = self.current_skill_roots(cx);
        self.load_skills_with_roots(roots, cx);
    }

    fn load_skills_with_roots(&mut self, roots: skills::SkillRoots, cx: &mut Context<Self>) {
        self.skills_ui.catalog = skills::discover(&roots);
        self.skills_ui.roots = Some(roots);
        self.skills_ui.loaded = true;
        self.skills_ui.pending_delete = None;
        cx.notify();
    }

    fn toggle_skill(&mut self, key: PathBuf, enabled: bool, cx: &mut Context<Self>) {
        let Some(roots) = self.skills_ui.roots.clone() else {
            return;
        };
        let Some(skill) = self
            .skills_ui
            .catalog
            .skills
            .iter()
            .find(|skill| skill.key() == key)
            .cloned()
        else {
            return;
        };
        match skills::set_enabled(&roots, &skill, enabled) {
            Ok(()) => {
                self.skills_ui.error = None;
                self.skills_ui.notice = Some(if enabled {
                    tr("Skill enabled.").to_owned()
                } else {
                    tr("Skill disabled.").to_owned()
                });
                self.skills_ui.pending_delete = None;
                self.load_skills_with_roots(roots, cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.skills_ui.error = Some(error);
                self.skills_ui.notice = None;
                self.skills_ui.pending_delete = None;
                cx.notify();
            }
        }
    }

    fn request_delete_skill(&mut self, key: PathBuf, cx: &mut Context<Self>) {
        self.skills_ui.pending_delete = Some(key);
        self.skills_ui.error = None;
        self.skills_ui.notice = None;
        cx.notify();
    }

    fn cancel_delete_skill(&mut self, cx: &mut Context<Self>) {
        self.skills_ui.pending_delete = None;
        cx.notify();
    }

    fn confirm_delete_skill(&mut self, key: PathBuf, cx: &mut Context<Self>) {
        let Some(roots) = self.skills_ui.roots.clone() else {
            return;
        };
        let Some(skill) = self
            .skills_ui
            .catalog
            .skills
            .iter()
            .find(|skill| skill.key() == key)
            .cloned()
        else {
            self.skills_ui.pending_delete = None;
            cx.notify();
            return;
        };
        match skills::delete_skill(&roots, &skill) {
            Ok(()) => {
                self.skills_ui.error = None;
                self.skills_ui.notice = Some(tr_fmt(
                    "Skill deleted from disk: {}",
                    &[&skill.name],
                ));
                self.load_skills_with_roots(roots, cx);
                self.request_pi_reload(cx);
            }
            Err(error) => {
                self.skills_ui.error = Some(error);
                self.skills_ui.notice = None;
                self.skills_ui.pending_delete = None;
                cx.notify();
            }
        }
    }

    pub(super) fn render_skills_settings_section(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let state = &self.skills_ui;
        let mut root = div()
            .id("settings-skills")
            .debug_selector(|| "settings-skills".into())
            .flex()
            .flex_col()
            .gap_2();

        root = root.child(
            div()
                .flex_none()
                .flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.TEXT)
                                .child(tr("Skills")),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.TEXT_DIM)
                                .child(tr("Enable, disable, or delete skills Pi loads for this agent.")),
                        ),
                )
                .child(
                    div()
                        .id("settings-skills-refresh")
                        .debug_selector(|| "settings-skills-refresh".into())
                        .flex_none()
                        .px_3()
                        .py_1p5()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme.TOOL_BG)
                        .text_size(px(10.0))
                        .text_color(theme.TEXT)
                        .hover(|el| el.bg(theme.ACCENT_DIM))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.skills_ui.error = None;
                                this.skills_ui.notice = None;
                                this.refresh_skills(cx);
                            }),
                        )
                        .child(tr("Refresh")),
                ),
        );

        if let Some(error) = state.error.as_deref().or_else(|| {
            state
                .catalog
                .warnings
                .first()
                .map(String::as_str)
        }) {
            root = root.child(self.skill_banner(error, true));
        }
        if let Some(notice) = &state.notice {
            root = root.child(self.skill_banner(notice, false));
        }

        if state.catalog.skills.is_empty() {
            root = root.child(
                div()
                    .id("settings-skills-empty")
                    .debug_selector(|| "settings-skills-empty".into())
                    .px_3()
                    .py_3()
                    .rounded_full()
                    .bg(theme.TOOL_BG)
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_DIM)
                    .child(tr("No skills found in the global or project skill folders.")),
            );
        } else {
            let groups = skill_groups(&state.catalog.skills);
            let home = state
                .roots
                .as_ref()
                .and_then(|roots| roots.home_dir.as_deref());
            root = self.render_skill_group(
                root,
                "enabled",
                &groups.enabled,
                tr("Enabled"),
                tr("No skills enabled."),
                &state.catalog.skills,
                home,
                cx,
            );
            root = self.render_skill_group(
                root,
                "disabled",
                &groups.disabled,
                tr("Disabled"),
                tr("No skills disabled."),
                &state.catalog.skills,
                home,
                cx,
            );
        }

        root = root.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_size(px(10.0))
                .text_color(theme.TEXT_FAINT)
                .child(tr(
                    "Disabled skills stay on disk and are skipped by this agent. Enabled skills apply to new sessions and to idle sessions right away.",
                ))
                .child(tr(
                    "Project skills load only after the project is trusted, and project toggles are saved in the project's .pi/settings.json.",
                ))
                .child(tr(
                    "Deleting removes the skill's folder or file from disk. Skills bundled in Pi packages are not listed here.",
                )),
        );
        root.into_any_element()
    }

    fn skill_banner(&self, message: &str, error: bool) -> gpui::AnyElement {
        let theme = Theme::global();
        div()
            .flex_none()
            .px_3()
            .py_2()
            .rounded_full()
            .bg(if error {
                theme.ERROR_BG
            } else {
                theme.TOOL_BG
            })
            .text_size(px(10.0))
            .text_color(if error { theme.ERROR } else { theme.TEXT_DIM })
            .child(message.to_owned())
            .into_any_element()
    }

    /// One heading plus its rows: enabled skills and disabled skills render as
    /// separate groups with their own count and empty hint.
    #[allow(clippy::too_many_arguments)]
    fn render_skill_group(
        &self,
        mut root: gpui::Stateful<gpui::Div>,
        group: &'static str,
        slots: &[SkillSlot],
        label: &'static str,
        empty_hint: &'static str,
        all: &[skills::Skill],
        home: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::global();
        let heading = format!("{label} · {}", slots.len());
        root = root.child(
            div()
                .id(group)
                .debug_selector(move || format!("settings-skills-group-{group}"))
                .flex_none()
                .mt_1()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.TEXT_DIM)
                        .child(heading),
                ),
        );
        if slots.is_empty() {
            return root.child(
                div()
                    .debug_selector(move || format!("settings-skills-{group}-empty"))
                    .px_3()
                    .py_2()
                    .rounded_full()
                    .bg(theme.TOOL_BG)
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_DIM)
                    .child(empty_hint),
            );
        }
        let mut current_scope = None;
        for slot in slots {
            let skill = &all[slot.catalog];
            if current_scope != Some(skill.scope) {
                current_scope = Some(skill.scope);
                let heading = match skill.scope {
                    skills::SkillScope::Global => tr("Global").to_owned(),
                    skills::SkillScope::Project => {
                        match self
                            .skills_ui
                            .roots
                            .as_ref()
                            .and_then(|roots| roots.working_dir.as_deref())
                        {
                            Some(dir) => tr_fmt("Project · {}", &[&shorten_home(dir, home)]),
                            None => tr("Project").to_owned(),
                        }
                    }
                };
                root = root.child(
                    div()
                        .flex_none()
                        .mt_1()
                        .text_size(px(10.0))
                        .text_color(theme.TEXT_DIM)
                        .truncate()
                        .child(heading),
                );
            }
            root = root.child(self.render_settings_skill_row(slot.display, skill, home, cx));
        }
        root
    }

    fn render_settings_skill_row(
        &self,
        index: usize,
        skill: &skills::Skill,
        home: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let key = skill.key().to_path_buf();
        let pending = self.skills_ui.pending_delete.as_deref() == Some(skill.key());
        let enabled = skill.enabled;
        let display_path = shorten_home(&skill.target, home);
        let description = one_line(&skill.description);
        let source = tr(skill.source.label());

        let row = div()
            .id(("skill-row", index))
            .debug_selector(move || format!("skill-row-{index}"))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_full()
            .bg(if pending { theme.ERROR_BG } else { theme.TOOL_BG });

        let mut row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.TEXT)
                                .child(skill.name.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(9.0))
                                .text_color(theme.TEXT_FAINT)
                                .child(format!("{source} · {display_path}")),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(10.0))
                        .text_color(if enabled {
                            theme.TEXT_DIM
                        } else {
                            theme.TEXT_FAINT
                        })
                        .child(description),
                ),
        );

        if pending {
            row = row
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.0))
                        .text_color(theme.ERROR)
                        .child(tr("Delete from disk?")),
                )
                .child(
                    div()
                        .id(("skill-cancel-delete", index))
                        .debug_selector(move || format!("skill-cancel-delete-{index}"))
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme.TEXT.opacity(0.06))
                        .text_size(px(10.0))
                        .text_color(theme.TEXT)
                        .hover(|el| el.bg(theme.PANEL_BG))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.cancel_delete_skill(cx);
                            }),
                        )
                        .child(tr("Cancel")),
                )
                .child(
                    div()
                        .id(("skill-confirm-delete", index))
                        .debug_selector(move || format!("skill-confirm-delete-{index}"))
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme.ERROR)
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.canvas_ink())
                        .hover(|el| el.opacity(0.9))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.confirm_delete_skill(key.clone(), cx);
                            }),
                        )
                        .child(tr("Confirm delete")),
                );
        } else {
            let toggle_key = key.clone();
            let delete_key = key;
            row = row
                .child(
                    div()
                        .id(("skill-toggle", index))
                        .debug_selector(move || format!("skill-toggle-{index}"))
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(if enabled {
                            theme.ACCENT
                        } else {
                            theme.TEXT.opacity(0.08)
                        })
                        .text_size(px(10.0))
                        .text_color(if enabled {
                            theme.canvas_ink()
                        } else {
                            theme.TEXT_DIM
                        })
                        .hover(|el| el.opacity(0.9))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_skill(toggle_key.clone(), !enabled, cx);
                            }),
                        )
                        .child(if enabled {
                            tr("Enabled")
                        } else {
                            tr("Disabled")
                        }),
                )
                .child(
                    div()
                        .id(("skill-delete", index))
                        .debug_selector(move || format!("skill-delete-{index}"))
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme.TEXT.opacity(0.06))
                        .text_size(px(10.0))
                        .text_color(theme.ERROR)
                        .hover(|el| el.bg(theme.ERROR_BG))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.request_delete_skill(delete_key.clone(), cx);
                            }),
                        )
                        .child(tr("Delete")),
                );
        }
        row.into_any_element()
    }

    #[cfg(test)]
    pub(super) fn set_skill_test_roots(&mut self, roots: skills::SkillRoots) {
        self.skills_ui.test_roots = Some(roots);
        self.skills_ui.loaded = false;
    }
}

/// Sorted positions of the catalog's skills: global before project, then by
/// name. The position stays the row's stable selector whichever group it is
/// rendered in, so toggling a skill never renames the other rows.
fn ordered_skill_indices(skills: &[skills::Skill]) -> Vec<usize> {
    let mut ordered: Vec<usize> = (0..skills.len()).collect();
    ordered.sort_by(|&left, &right| {
        let left = &skills[left];
        let right = &skills[right];
        let left_scope = u8::from(matches!(left.scope, skills::SkillScope::Project));
        let right_scope = u8::from(matches!(right.scope, skills::SkillScope::Project));
        left_scope
            .cmp(&right_scope)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.file_path.cmp(&right.file_path))
    });
    ordered
}

/// One rendered row: its stable row selector position (the position in the
/// global-then-project order, so toggling a skill never renumbers the other
/// rows) and its position in the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SkillSlot {
    display: usize,
    catalog: usize,
}

/// Skills split into the enabled and the disabled group, each keeping the
/// global-then-project order. Display positions run through the enabled group
/// first and continue into the disabled group, so the first rendered row is
/// always row 0.
struct SkillGroups {
    enabled: Vec<SkillSlot>,
    disabled: Vec<SkillSlot>,
}

fn skill_groups(skills: &[skills::Skill]) -> SkillGroups {
    let mut groups = SkillGroups {
        enabled: Vec::new(),
        disabled: Vec::new(),
    };
    for (display, catalog) in ordered_skill_indices(skills).into_iter().enumerate() {
        let slot = SkillSlot { display, catalog };
        if skills[catalog].enabled {
            groups.enabled.push(slot);
        } else {
            groups.disabled.push(slot);
        }
    }
    groups
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shorten_home(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(relative) = path.strip_prefix(home)
        && !relative.as_os_str().is_empty()
    {
        return format!("~/{}", relative.display().to_string().replace('\\', "/"));
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn write_skill(root: &Path, name: &str, description: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n"),
        )
        .unwrap();
        dir
    }

    fn test_roots(temp: &Path) -> (skills::SkillRoots, PathBuf, PathBuf) {
        let agent = temp.join("agent");
        let home = temp.join("home");
        let work = temp.join("work");
        std::fs::create_dir_all(agent.join("skills")).unwrap();
        std::fs::create_dir_all(home.join(".agents").join("skills")).unwrap();
        std::fs::create_dir_all(work.join(".git")).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        (
            skills::SkillRoots {
                agent_dir: agent,
                home_dir: Some(home),
                working_dir: Some(work),
            },
            temp.join("agent"),
            temp.join("work"),
        )
    }

    fn fake_skill(
        name: &str,
        scope: skills::SkillScope,
        enabled: bool,
    ) -> skills::Skill {
        skills::Skill {
            name: name.into(),
            description: String::new(),
            file_path: PathBuf::from(format!("/skills/{name}/SKILL.md")),
            target: PathBuf::from(format!("/skills/{name}")),
            scope,
            source: skills::SkillSource::AgentSkills,
            root: PathBuf::from("/skills"),
            base_dir: PathBuf::from("/skills"),
            enabled,
        }
    }

    #[test]
    fn skills_group_into_enabled_and_disabled_keeping_scope_and_name_order() {
        let skills = vec![
            fake_skill("zeta", skills::SkillScope::Global, true),
            fake_skill("alpha", skills::SkillScope::Global, false),
            fake_skill("proj-b", skills::SkillScope::Project, true),
            fake_skill("beta", skills::SkillScope::Global, true),
            fake_skill("proj-a", skills::SkillScope::Project, false),
        ];
        let groups = skill_groups(&skills);
        // Global before project, then by name, inside each group.
        let names = |slots: &[SkillSlot]| {
            slots
                .iter()
                .map(|slot| skills[slot.catalog].name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&groups.enabled), ["beta", "zeta", "proj-b"]);
        assert_eq!(names(&groups.disabled), ["alpha", "proj-a"]);
        // Row selectors keep the global-then-project order across both groups,
        // so moving a skill between groups never renumbers another row.
        let displays = |slots: &[SkillSlot]| {
            slots.iter().map(|slot| slot.display).collect::<Vec<_>>()
        };
        // Ordered: alpha(0), beta(1), zeta(2), proj-a(3), proj-b(4).
        assert_eq!(displays(&groups.enabled), vec![1, 2, 4]);
        assert_eq!(displays(&groups.disabled), vec![0, 3]);
        let mixed = vec![
            fake_skill("alpha", skills::SkillScope::Global, false),
            fake_skill("beta", skills::SkillScope::Global, true),
        ];
        let mixed = skill_groups(&mixed);
        assert_eq!(mixed.enabled[0].display, 1);
        assert_eq!(mixed.disabled[0].display, 0);
        // Every skill lands in exactly one group.
        let mut all: Vec<usize> = groups
            .enabled
            .iter()
            .chain(&groups.disabled)
            .map(|slot| slot.catalog)
            .collect();
        all.sort_unstable();
        assert_eq!(all, vec![0, 1, 2, 3, 4]);
        // Only enabled skills: the disabled group is empty.
        let only_enabled = vec![
            fake_skill("a", skills::SkillScope::Global, true),
            fake_skill("b", skills::SkillScope::Global, true),
        ];
        let groups = skill_groups(&only_enabled);
        assert_eq!(displays(&groups.enabled), vec![0, 1]);
        assert!(groups.disabled.is_empty());
        assert!(skill_groups(&[]).enabled.is_empty());
    }

    fn open_skills_settings(
        workspace: &Entity<Workspace>,
        vcx: &mut gpui::VisualTestContext,
    ) {
        crate::workspace::tests::click_sidebar_navigation(workspace, vcx, "sidebar-settings-tab");
        vcx.run_until_parked();
        let nav = vcx.debug_bounds("settings-section-skills").unwrap();
        vcx.simulate_click(nav.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn skills_settings_splits_enabled_and_disabled_groups_and_moves_rows_on_toggle(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let (roots, agent_dir, _work) = test_roots(temp.path());
        let alpha = write_skill(
            &agent_dir.join("skills"),
            "alpha-skill",
            "Enabled skill description",
        );
        let beta = write_skill(
            &agent_dir.join("skills"),
            "beta-skill",
            "Another enabled skill",
        );
        let gamma = write_skill(
            &agent_dir.join("skills"),
            "gamma-skill",
            "Disabled skill description",
        );
        // Pre-disable gamma through Pi's settings override so both groups start
        // with content. Sorted positions: alpha 0, beta 1, gamma 2.
        let override_path = |path: &Path| path.display().to_string().replace('\\', "/");
        std::fs::write(
            agent_dir.join("settings.json"),
            serde_json::json!({ "skills": [format!("-{}", override_path(&gamma))] }).to_string(),
        )
        .unwrap();
        let (bridge, _commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            crate::i18n::set_language(crate::i18n::Language::En);
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace.push_test_panel("skills-groups-test", cx);
            workspace.set_skill_test_roots(roots);
            workspace
        });
        vcx.run_until_parked();
        open_skills_settings(&workspace, vcx);

        let enabled_group = vcx
            .debug_bounds("settings-skills-group-enabled")
            .expect("enabled group heading paints");
        let disabled_group = vcx
            .debug_bounds("settings-skills-group-disabled")
            .expect("disabled group heading paints");
        assert!(
            enabled_group.top() < disabled_group.top(),
            "the enabled group leads: {enabled_group:?} vs {disabled_group:?}"
        );
        assert!(vcx.debug_bounds("settings-skills-enabled-empty").is_none());
        assert!(vcx.debug_bounds("settings-skills-disabled-empty").is_none());
        let alpha_row = vcx.debug_bounds("skill-row-0").unwrap();
        let beta_row = vcx.debug_bounds("skill-row-1").unwrap();
        let gamma_row = vcx.debug_bounds("skill-row-2").unwrap();
        assert!(alpha_row.bottom() <= disabled_group.top() + px(0.5));
        assert!(beta_row.bottom() <= disabled_group.top() + px(0.5));
        assert!(
            gamma_row.top() >= disabled_group.bottom(),
            "the disabled skill sits below the disabled heading"
        );
        // Row selectors stay stable whichever group renders them.
        let alpha_toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        assert!(alpha_toggle.top() >= alpha_row.top() && alpha_toggle.bottom() <= alpha_row.bottom());

        // Disabling an enabled skill moves its row into the disabled group.
        let beta_toggle = vcx.debug_bounds("skill-toggle-1").unwrap();
        vcx.simulate_click(beta_toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let disabled_group = vcx.debug_bounds("settings-skills-group-disabled").unwrap();
        let beta_row = vcx.debug_bounds("skill-row-1").unwrap();
        assert!(
            beta_row.top() >= disabled_group.bottom(),
            "the newly disabled skill moved under the disabled heading: {beta_row:?} {disabled_group:?}"
        );
        assert!(beta.join("SKILL.md").exists());
        assert_eq!(
            workspace.read_with(vcx, |w, _| {
                w.skills_ui
                    .catalog
                    .skills
                    .iter()
                    .filter(|skill| skill.enabled)
                    .count()
            }),
            1
        );

        // Disable the last enabled skill: the enabled group shows its empty hint.
        let alpha_toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        vcx.simulate_click(alpha_toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-skills-enabled-empty").is_some());
        assert!(vcx.debug_bounds("settings-skills-group-enabled").is_some());
        assert!(vcx.debug_bounds("settings-skills-disabled-empty").is_none());
        assert!(alpha.join("SKILL.md").exists());

        // Re-enabling gamma moves it back above the disabled group; the
        // enabled group fills again and the empty hint disappears. Row
        // selectors stay stable across the move.
        let gamma_toggle = vcx.debug_bounds("skill-toggle-2").unwrap();
        vcx.simulate_click(gamma_toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let disabled_group = vcx.debug_bounds("settings-skills-group-disabled").unwrap();
        let gamma_row = vcx.debug_bounds("skill-row-2").unwrap();
        assert!(
            gamma_row.bottom() <= disabled_group.top() + px(0.5),
            "the re-enabled skill returned above the disabled group: {gamma_row:?} {disabled_group:?}"
        );
        assert!(vcx.debug_bounds("settings-skills-enabled-empty").is_none());
        assert!(vcx.debug_bounds("settings-skills-disabled-empty").is_none());

        // Enabling the remaining two skills empties the disabled group.
        let alpha_toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        vcx.simulate_click(alpha_toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let beta_toggle = vcx.debug_bounds("skill-toggle-1").unwrap();
        vcx.simulate_click(beta_toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-skills-enabled-empty").is_none());
        assert!(vcx.debug_bounds("settings-skills-disabled-empty").is_some());
        assert!(vcx.debug_bounds("settings-skills-group-disabled").is_some());
    }

    #[gpui::test]
    fn skills_section_toggles_project_and_global_skills_and_reloads_sessions(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let (roots, agent_dir, work) = test_roots(temp.path());
        let global = write_skill(
            &agent_dir.join("skills"),
            "agent-skill",
            "Agent skill description",
        );
        let project = write_skill(
            &work.join(".pi").join("skills"),
            "project-skill",
            "Project skill description",
        );
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            crate::i18n::set_language(crate::i18n::Language::En);
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace.push_test_panel("skills-test", cx);
            workspace.set_skill_test_roots(roots);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(
            &workspace,
            vcx,
            "sidebar-settings-tab",
        );
        vcx.run_until_parked();
        let skills_nav = vcx.debug_bounds("settings-section-skills").unwrap();
        vcx.simulate_click(skills_nav.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("settings-skills").is_some());
        let row = vcx
            .debug_bounds("skill-row-0")
            .expect("the first skill row paints");
        assert!(vcx.debug_bounds("skill-row-1").is_some());
        assert!(vcx.debug_bounds("settings-skills-empty").is_none());
        let first_toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        let first_delete = vcx.debug_bounds("skill-delete-0").unwrap();
        assert!(
            first_toggle.left() >= row.left()
                && first_toggle.center().x < first_delete.center().x
                && first_delete.right() <= row.right() + px(0.5),
            "skill row controls stay inside the row without overlapping: row={row:?} toggle={first_toggle:?} delete={first_delete:?}"
        );

        let toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(!skills::discover(&workspace.read_with(vcx, |w, _| w.skills_ui.roots.clone().unwrap()))
            .skills
            .iter()
            .find(|skill| skill.name == "agent-skill")
            .unwrap()
            .enabled);
        assert!(global.join("SKILL.md").exists(), "disabling must keep the skill on disk");
        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(agent_dir.join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            saved["skills"],
            serde_json::json!([format!(
                "-{}",
                global.display().to_string().replace('\\', "/")
            )])
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::RefreshRuntime { session_id }) if session_id == "skills-test"
        ));
        assert!(commands.try_recv().is_err());

        // Project skill toggles write into the project's .pi/settings.json.
        let project_toggle = vcx.debug_bounds("skill-toggle-1").unwrap();
        vcx.simulate_click(project_toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let project_saved: Value = serde_json::from_str(
            &std::fs::read_to_string(work.join(".pi").join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            project_saved["skills"],
            serde_json::json!([format!(
                "-{}",
                project.display().to_string().replace('\\', "/")
            )])
        );
        assert!(project.join("SKILL.md").exists());
        let _ = commands.try_recv();

        // Re-enable the global skill.
        let toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(agent_dir.join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["skills"], serde_json::json!([]));
        assert!(global.join("SKILL.md").exists());
        let _ = commands.try_recv();
    }

    #[gpui::test]
    fn deleting_a_skill_needs_a_second_confirmation_and_removes_it_from_disk(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let (roots, agent_dir, work) = test_roots(temp.path());
        let global = write_skill(
            &agent_dir.join("skills"),
            "agent-skill",
            "Agent skill description",
        );
        let project = write_skill(
            &work.join(".pi").join("skills"),
            "project-skill",
            "Project skill description",
        );
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            crate::i18n::set_language(crate::i18n::Language::En);
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace.push_test_panel("skills-delete-test", cx);
            workspace.set_skill_test_roots(roots);
            workspace
        });
        vcx.run_until_parked();
        crate::workspace::tests::click_sidebar_navigation(
            &workspace,
            vcx,
            "sidebar-settings-tab",
        );
        vcx.run_until_parked();
        let skills_nav = vcx.debug_bounds("settings-section-skills").unwrap();
        vcx.simulate_click(skills_nav.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        // First click only asks for confirmation; the folder is untouched.
        let delete = vcx.debug_bounds("skill-delete-0").unwrap();
        vcx.simulate_click(delete.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(global.join("SKILL.md").exists());
        assert!(vcx.debug_bounds("skill-confirm-delete-0").is_some());
        assert!(vcx.debug_bounds("skill-cancel-delete-0").is_some());

        // Cancel keeps the skill and restores the normal row.
        let cancel = vcx.debug_bounds("skill-cancel-delete-0").unwrap();
        vcx.simulate_click(cancel.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(global.join("SKILL.md").exists());
        assert!(vcx.debug_bounds("skill-delete-0").is_some());

        // Second confirmation removes the folder from disk.
        let delete = vcx.debug_bounds("skill-delete-0").unwrap();
        vcx.simulate_click(delete.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let confirm = vcx.debug_bounds("skill-confirm-delete-0").unwrap();
        vcx.simulate_click(confirm.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(!global.exists(), "confirming delete removes the skill folder");
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::RefreshRuntime { session_id }) if session_id == "skills-delete-test"
        ));
        let _ = commands.try_recv();

        // The remaining project skill is row 0 now. Disable it first so its
        // settings override exists, then delete it and check cleanup.
        assert!(vcx.debug_bounds("skill-row-0").is_some());
        assert_eq!(
            workspace.read_with(vcx, |w, _| w.skills_ui.catalog.skills.len()),
            1
        );
        let toggle = vcx.debug_bounds("skill-toggle-0").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let _ = commands.try_recv();
        let delete = vcx.debug_bounds("skill-delete-0").unwrap();
        vcx.simulate_click(delete.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let confirm = vcx.debug_bounds("skill-confirm-delete-0").unwrap();
        vcx.simulate_click(confirm.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(!project.exists());
        assert!(vcx.debug_bounds("settings-skills-empty").is_some());
        let project_settings = std::fs::read_to_string(work.join(".pi").join("settings.json")).unwrap();
        let project_saved: Value = serde_json::from_str(&project_settings).unwrap();
        assert_eq!(project_saved["skills"], serde_json::json!([]));
    }
}
