//! Sidebar-only hiding for sessions and projects.
//!
//! Removing a row never deletes a transcript, a session file, or a project
//! folder. It records the choice in config (and the workspace snapshot) so the
//! sidebar stays tidy across restarts. Opening a session or importing the same
//! folder again clears the matching entry.
use super::*;

impl Workspace {
    /// True when this session must stay out of the sidebar. Open panels are
    /// revealed before rendering, so this only affects history rows and the
    /// cold-start seed.
    pub(super) fn sidebar_session_hidden(&mut self, session: &jcode_sdk::SessionInfo) -> bool {
        if self.hidden_sessions.contains(&session.session_id) {
            return true;
        }
        if self.hidden_projects.is_empty() {
            return false;
        }
        let key = self.sidebar_projects.project(session).0.key;
        self.hidden_projects.contains(&key)
    }

    pub(super) fn persist_sidebar_hidden(&self) {
        let mut sessions = self.hidden_sessions.iter().cloned().collect::<Vec<_>>();
        sessions.sort();
        let mut projects = self.hidden_projects.iter().cloned().collect::<Vec<_>>();
        projects.sort();
        let hidden = crate::config::HiddenSidebarConfig { sessions, projects };
        if let Err(error) = crate::config::persist_sidebar_hidden(&hidden) {
            eprintln!("could not save hidden sidebar state: {error}");
        }
    }

    /// Opening a session (from the resume picker, a CLI launch, or a fresh
    /// draft in the same folder) brings its row and project back.
    pub(super) fn reveal_sidebar_session(&mut self, session: &jcode_sdk::SessionInfo) {
        let mut changed = self.hidden_sessions.remove(&session.session_id);
        if !self.hidden_projects.is_empty() {
            let key = self.sidebar_projects.project(session).0.key;
            changed |= self.unhide_sidebar_project(&key);
        }
        if changed {
            self.persist_sidebar_hidden();
        }
    }

    /// A live panel must always be reachable from the sidebar, even when a
    /// restored snapshot or a draft created in the default directory belongs
    /// to a project that was hidden earlier.
    pub(super) fn reveal_open_sidebar_sessions(&mut self, cx: &mut Context<Self>) {
        if self.hidden_sessions.is_empty() && self.hidden_projects.is_empty() {
            return;
        }
        let panels = self
            .slots
            .iter()
            .filter(|slot| !slot.closing)
            .map(|slot| {
                let panel = slot.panel.read(cx);
                (panel.session_id.clone(), panel.working_dir.clone())
            })
            .collect::<Vec<_>>();
        let mut changed = false;
        for (session_id, working_dir) in panels {
            changed |= self.hidden_sessions.remove(&session_id);
            if !self.hidden_projects.is_empty() {
                let key = self
                    .sidebar_projects
                    .key_for(&session_id, working_dir.as_deref());
                changed |= self.unhide_sidebar_project(&key);
            }
        }
        if changed {
            self.persist_sidebar_hidden();
        }
    }

    /// Remove one or more sessions from the sidebar. Panels close and the
    /// durable catalog stays untouched.
    pub(super) fn delete_sidebar_sessions(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let mut changed = false;
        for id in &ids {
            changed |= self.hidden_sessions.insert(id.clone());
        }
        if self
            .sidebar_hovered_session
            .as_ref()
            .is_some_and(|hovered| ids.contains(hovered))
        {
            self.sidebar_hovered_session = None;
        }
        self.close_sidebar_sessions(ids.clone(), window, cx);
        // Closing a panel normally records it as Past so it stays reachable.
        // A deleted session must not come back through that path.
        for id in &ids {
            self.sidebar_closed_sessions.remove(id);
        }
        if changed {
            self.persist_sidebar_hidden();
        }
        cx.notify();
    }

    /// Remove a project and all of its sessions from the sidebar. Nothing on
    /// disk is touched; importing the folder again restores the project.
    pub(super) fn delete_sidebar_project(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key.is_empty() || key == sidebar_projects::OTHER {
            return;
        }
        let sessions = self.sessions.clone();
        let mut ids = Vec::new();
        for session in &sessions {
            if self.sidebar_projects.project(session).0.key == key {
                ids.push(session.session_id.clone());
            }
        }
        let panels = self
            .slots
            .iter()
            .filter(|slot| !slot.closing)
            .map(|slot| {
                let panel = slot.panel.read(cx);
                (panel.session_id.clone(), panel.working_dir.clone())
            })
            .collect::<Vec<_>>();
        for (session_id, working_dir) in panels {
            if self
                .sidebar_projects
                .key_for(&session_id, working_dir.as_deref())
                == key
                && !ids.contains(&session_id)
            {
                ids.push(session_id);
            }
        }
        // Hide the project before closing so no refresh can redraw its rows.
        let changed = self.hidden_projects.insert(key.clone());
        self.sidebar_projects.collapsed.remove(&key);
        self.sidebar_hovered_session = None;
        self.close_sidebar_sessions(ids, window, cx);
        if changed {
            self.persist_sidebar_hidden();
        }
        cx.notify();
    }

    /// Clear a hidden project and seed its recent history back into the
    /// sidebar. Returns whether the project was actually hidden.
    fn unhide_sidebar_project(&mut self, key: &str) -> bool {
        if !self.hidden_projects.remove(key) {
            return false;
        }
        let sessions = self.sessions.clone();
        let mut matching = Vec::new();
        for session in &sessions {
            if self.hidden_sessions.contains(&session.session_id) {
                continue;
            }
            if self.sidebar_projects.project(session).0.key == key {
                matching.push(session.clone());
            }
        }
        self.sidebar_closed_sessions
            .extend(sidebar_past_seed(&matching, &HashSet::new()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::session_info;

    fn session(id: &str, dir: &str, updated_at_ms: i64) -> jcode_sdk::SessionInfo {
        let mut info = session_info(id, Some(id));
        info.working_dir = Some(dir.into());
        info.updated_at_ms = Some(updated_at_ms);
        info
    }

    fn setup<'a>(
        cx: &'a mut gpui::TestAppContext,
        sessions: Vec<jcode_sdk::SessionInfo>,
        closed: &[&str],
        open: Option<&str>,
    ) -> (
        Entity<Workspace>,
        &'a mut gpui::VisualTestContext,
        std::sync::mpsc::Receiver<Command>,
    ) {
        cx.update(|cx| {
            crate::bind_workspace_keys(cx);
            crate::input::bind_keys(cx);
        });
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace
                .sidebar_closed_sessions
                .extend(closed.iter().map(|id| id.to_string()));
            workspace.sessions = sessions;
            if let Some(id) = open {
                let session = workspace
                    .sessions
                    .iter()
                    .find(|session| session.session_id == id)
                    .expect("open session must exist in the catalog")
                    .clone();
                let inserted = workspace.open_session(session, cx);
                workspace.set_active(inserted, cx);
            }
            workspace
        });
        vcx.run_until_parked();
        (workspace, vcx, commands)
    }

    fn layout_ids(workspace: &Entity<Workspace>, vcx: &mut gpui::VisualTestContext) -> Vec<String> {
        workspace.read_with(vcx, |workspace, _| {
            workspace
                .sidebar_session_layout
                .iter()
                .map(|row| row.session_id.clone())
                .collect()
        })
    }

    fn hover_and_click_delete(
        workspace: &Entity<Workspace>,
        vcx: &mut gpui::VisualTestContext,
        session_id: &str,
    ) {
        let index = workspace
            .read_with(vcx, |workspace, _| {
                workspace
                    .sidebar_session_layout
                    .iter()
                    .position(|row| row.session_id == session_id)
            })
            .unwrap_or_else(|| panic!("missing sidebar row for {session_id}"));
        let row = vcx
            .debug_bounds(format!("sidebar-session-{index}").leak())
            .expect("sidebar row bounds");
        vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
        vcx.run_until_parked();
        let delete = vcx
            .debug_bounds(format!("sidebar-delete-{index}").leak())
            .expect("delete button bounds");
        vcx.simulate_click(delete.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn deleting_sessions_hides_rows_without_touching_the_catalog(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let alpha = temp.path().join("alpha");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::write(alpha.join("keep.txt"), "keep").unwrap();
        let alpha = alpha.to_string_lossy().into_owned();
        let open = session("open-a", &alpha, 300);
        let past = session("past-a", &alpha, 100);
        let (workspace, vcx, _commands) = setup(
            cx,
            vec![open.clone(), past.clone()],
            &["past-a"],
            Some("open-a"),
        );
        assert_eq!(
            layout_ids(&workspace, vcx),
            vec!["open-a".to_string(), "past-a".to_string()]
        );

        hover_and_click_delete(&workspace, vcx, "open-a");
        workspace.read_with(vcx, |workspace, _| {
            assert!(workspace.hidden_sessions.contains("open-a"));
            assert!(!workspace.sidebar_closed_sessions.contains("open-a"));
            assert_eq!(workspace.sessions.len(), 2, "catalog must stay intact");
            assert!(workspace.slots[0].closing);
        });
        assert_eq!(layout_ids(&workspace, vcx), vec!["past-a".to_string()]);

        hover_and_click_delete(&workspace, vcx, "past-a");
        assert!(layout_ids(&workspace, vcx).is_empty());
        workspace.read_with(vcx, |workspace, _| {
            assert!(workspace.hidden_sessions.contains("past-a"));
            assert_eq!(workspace.sessions.len(), 2, "catalog must stay intact");
        });
        assert!(
            Path::new(&alpha).join("keep.txt").exists(),
            "deleting a sidebar row must not touch project files"
        );

        // Reopening from the resume picker brings the row back.
        workspace.update_in(vcx, |workspace, _window, cx| {
            let inserted = workspace.open_session(past.clone(), cx);
            workspace.set_active(inserted, cx);
            cx.notify();
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |workspace, _| {
            assert!(!workspace.hidden_sessions.contains("past-a"));
            assert!(workspace.sessions.iter().any(|s| s.session_id == "past-a"));
        });
        assert!(layout_ids(&workspace, vcx).contains(&"past-a".to_string()));
    }

    #[gpui::test]
    fn deleting_a_project_hides_all_its_rows_and_reimport_restores_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let alpha = temp.path().join("alpha");
        let beta = temp.path().join("beta");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::create_dir_all(&beta).unwrap();
        std::fs::write(alpha.join("keep.txt"), "keep").unwrap();
        let alpha = alpha.to_string_lossy().into_owned();
        let beta = beta.to_string_lossy().into_owned();
        let alpha_open = session("alpha-open", &alpha, 300);
        let alpha_past = session("alpha-past", &alpha, 200);
        let beta_past = session("beta-past", &beta, 100);
        let mut probe = sidebar_projects::State::default();
        let alpha_key = probe.project(&alpha_open).0.key;
        let (workspace, vcx, commands) = setup(
            cx,
            vec![alpha_open, alpha_past, beta_past],
            &["alpha-past", "beta-past"],
            Some("alpha-open"),
        );
        assert_eq!(
            layout_ids(&workspace, vcx),
            vec![
                "alpha-open".to_string(),
                "alpha-past".to_string(),
                "beta-past".to_string()
            ]
        );

        let delete = vcx
            .debug_bounds("sidebar-project-delete-0")
            .expect("project delete button");
        vcx.simulate_click(delete.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        workspace.read_with(vcx, |workspace, _| {
            assert!(workspace.hidden_projects.contains(&alpha_key));
            assert_eq!(workspace.sessions.len(), 3, "catalog must stay intact");
            assert!(workspace.slots[0].closing, "open panel must close");
        });
        assert_eq!(layout_ids(&workspace, vcx), vec!["beta-past".to_string()]);
        assert!(Path::new(&alpha).join("keep.txt").exists());
        assert!(Path::new(&beta).exists());

        // Re-importing the folder clears the hidden project and restores its
        // recent history alongside the fresh draft.
        workspace.update_in(vcx, |workspace, _window, cx| {
            workspace.open_local_draft(Some(alpha.clone()), cx);
            cx.notify();
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |workspace, _| {
            assert!(!workspace.hidden_projects.contains(&alpha_key));
            assert!(workspace.sidebar_closed_sessions.contains("alpha-past"));
        });
        let ids = layout_ids(&workspace, vcx);
        assert!(ids.contains(&"alpha-past".to_string()), "{ids:?}");
        let mut created = None;
        while let Ok(command) = commands.try_recv() {
            if let Command::CreateSession { working_dir, .. } = command {
                created = working_dir;
            }
        }
        assert_eq!(created.as_deref(), Some(alpha.as_str()));
    }

    #[gpui::test]
    fn resuming_a_session_reveals_its_hidden_project_and_row(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let alpha = temp.path().join("alpha");
        let beta = temp.path().join("beta");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::create_dir_all(&beta).unwrap();
        let alpha = alpha.to_string_lossy().into_owned();
        let beta = beta.to_string_lossy().into_owned();
        let alpha_session = session("alpha-a", &alpha, 300);
        let beta_session = session("beta-a", &beta, 100);
        let mut probe = sidebar_projects::State::default();
        let alpha_key = probe.project(&alpha_session).0.key;
        let (workspace, vcx, _commands) = setup(
            cx,
            vec![alpha_session.clone(), beta_session],
            &["alpha-a", "beta-a"],
            None,
        );
        workspace.update_in(vcx, |workspace, _window, cx| {
            workspace.hidden_projects.insert(alpha_key.clone());
            cx.notify();
        });
        vcx.run_until_parked();
        assert_eq!(layout_ids(&workspace, vcx), vec!["beta-a".to_string()]);

        workspace.update_in(vcx, |workspace, _window, cx| {
            workspace.sidebar_closed_sessions.remove("alpha-a");
            let inserted = workspace.open_session(alpha_session.clone(), cx);
            workspace.set_active(inserted, cx);
            cx.notify();
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |workspace, _| {
            assert!(!workspace.hidden_projects.contains(&alpha_key));
            assert!(workspace.sidebar_closed_sessions.contains("alpha-a"));
        });
        assert!(layout_ids(&workspace, vcx).contains(&"alpha-a".to_string()));
    }
}
