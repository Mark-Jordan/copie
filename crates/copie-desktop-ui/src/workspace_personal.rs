//! Personal Agent workspace glue: opening the fixed Personal session at
//! startup, replacing its panel after a directory change, and the folder
//! picker entry that asks the Bridge to relocate it.
use super::*;

/// Group index for the pinned Personal row. It never indexes the project
/// groups, so every group lookup guards against it.
pub(super) const PERSONAL_GROUP: usize = usize::MAX;

impl Workspace {
    pub(super) fn personal_session(&self) -> Option<&jcode_sdk::SessionInfo> {
        self.sessions
            .iter()
            .find(|session| sidebar_personal::is_personal(session) && !session.archived)
    }

    /// Offline screenshot fixture: the v16 sidebar with the pinned Personal
    /// Agent, an agent-created project with a Project Lead and every worker
    /// function, and the user's own project. No runtime is contacted.
    pub(super) fn init_personal_fixture(&mut self, cx: &mut Context<Self>) {
        let mut base = self.sessions[0].clone();
        base.edit_stats = None;
        base.parent_session_id = None;
        base.agent_label = None;
        base.swarm_status = None;
        base.project_id = None;
        base.project_origin = None;
        base.worker_function = None;
        base.role = None;
        let push = |sessions: &mut Vec<jcode_sdk::SessionInfo>, id: &str, title: &str, dir: &str, role: Option<&str>, project: Option<(&str, &str)>, function: Option<&str>, parent: Option<&str>| {
            let mut session = base.clone();
            session.session_id = id.into();
            session.title = Some(title.into());
            session.working_dir = Some(dir.into());
            session.status = "idle".into();
            session.role = role.map(str::to_owned);
            session.parent_session_id = parent.map(str::to_owned);
            session.worker_function = function.map(str::to_owned);
            if let Some((project_id, origin)) = project {
                session.project_id = Some(project_id.into());
                session.project_origin = Some(origin.into());
            }
            if role == Some("project") {
                session.agent_label = Some(title.into());
            }
            if role == Some("worker") {
                session.agent_label = Some(title.into());
                session.swarm_status = Some("running".into());
            }
            sessions.push(session);
        };
        let personal = {
            let mut session = base.clone();
            session.session_id = "screenshot-personal".into();
            session.title = Some(crate::i18n::tr("Personal Assistant").to_owned());
            session.working_dir = Some("/home/user".into());
            session.status = "idle".into();
            session.role = Some("personal".into());
            session
        };
        let mut sessions = vec![personal.clone(), self.sessions[0].clone()];
        // Agent-created project: one Project Lead and every worker function.
        let agent_project = Some(("shopfront", "agent"));
        push(
            &mut sessions,
            "screenshot-lead-shopfront",
            "Shopfront",
            "/workspace/shopfront",
            Some("project"),
            agent_project,
            None,
            Some("screenshot-personal"),
        );
        for (index, (title, function)) in [
            ("Build checkout form", "dev"),
            ("Run acceptance tests", "verify"),
            ("Compare payment providers", "research"),
            ("Review checkout diff", "review"),
            ("Write release notes", "docs"),
            ("Tidy fixtures", "general"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut session = base.clone();
            session.session_id = format!("screenshot-worker-{index}");
            session.title = Some(title.into());
            session.working_dir = Some("/workspace/shopfront".into());
            session.status = "running".into();
            session.role = Some("worker".into());
            session.parent_session_id = Some("screenshot-lead-shopfront".into());
            session.worker_function = Some(function.into());
            session.agent_label = Some(title.into());
            session.swarm_status = Some("running".into());
            session.project_id = Some("shopfront".into());
            session.project_origin = Some("agent".into());
            sessions.push(session);
        }
        self.connected = true;
        self.sessions = sessions;
        // Keep the user's own project too, so both header treatments show.
        self.sidebar_closed_sessions
            .insert("screenshot-fixture".into());
        self.active = self.open_session(personal, cx);
        self.focus_pending = true;
    }

    /// The current Personal Agent directory, used to seed the folder picker
    /// and to skip a relocate to the same place.
    pub(super) fn personal_working_dir(&self) -> Option<String> {
        self.personal_session()
            .and_then(|session| session.working_dir.clone())
    }

    /// Replace the untouched startup draft with the fixed Personal session
    /// when the agent is enabled and the catalog already lists it.
    pub(super) fn maybe_open_personal_on_startup(&mut self, cx: &mut Context<Self>) -> bool {
        self.open_personal_on_startup(crate::config::agents().personal, cx)
    }

    pub(super) fn open_personal_on_startup(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !enabled {
            return false;
        }
        let Some(draft) = self
            .slots
            .iter()
            .position(|slot| !slot.closing && slot.panel.read(cx).is_startup_draft())
        else {
            return false;
        };
        let Some(session) = self
            .sessions
            .iter()
            .find(|session| sidebar_personal::is_personal(session) && !session.archived)
            .cloned()
        else {
            return false;
        };
        self.reveal_sidebar_session(&session);
        let session_id = session.session_id.clone();
        self.slots[draft]
            .panel
            .update(cx, |panel, cx| panel.attach_startup_session(session, cx));
        self.slots[draft]
            .panel
            .update(cx, |panel, cx| panel.prefetch_persisted_history(cx));
        self.bridge.send(Command::Watch { session_id });
        self.focus_pending = true;
        cx.notify();
        true
    }

    /// Open the folder picker in relocate mode for the Personal Agent.
    pub(super) fn begin_relocate_personal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.folder_picker_sets_default = false;
        self.folder_picker_relocates_personal = true;
        self.folder_picker_computer = false;
        self.folder_picker_source = None;
        self.folder_picker_dir = Some(
            self.personal_working_dir()
                .or_else(|| self.default_working_dir())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
        );
        self.folder_picker_error = None;
        self.folder_search = Some(self.create_folder_search(cx));
        cx.defer_in(window, |this, window, cx| {
            if let Some(search) = &this.folder_search {
                let focus_handle = search.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
            }
        });
        cx.notify();
    }

    /// Ask the Bridge to fork the Personal Agent into `path`. A directory
    /// change replaces the panel only after `Update::PersonalRelocated`.
    pub(super) fn finish_relocate_personal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = match validate_folder_path(&path) {
            Ok(path) => path,
            Err(error) => {
                self.folder_picker_error = Some(error);
                cx.notify();
                return;
            }
        };
        let working_dir = path.to_string_lossy().into_owned();
        self.close_folder_picker(cx);
        if self.personal_working_dir().as_deref() == Some(working_dir.as_str()) {
            // Already there: nothing to fork.
            return;
        }
        self.bridge.send(Command::RelocatePersonal {
            working_dir,
            request_id: None,
        });
        cx.notify();
    }

    /// Swap the Personal panel for its forked session. The previous session
    /// stays in the sidebar as ordinary history.
    pub(super) fn apply_personal_relocated(
        &mut self,
        session: jcode_sdk::SessionInfo,
        previous_session_id: String,
        cx: &mut Context<Self>,
    ) {
        self.reveal_sidebar_session(&session);
        let new_id = session.session_id.clone();
        for known in &mut self.sessions {
            if known.session_id == previous_session_id {
                known.role = None;
            }
        }
        match self
            .sessions
            .iter_mut()
            .find(|known| known.session_id == new_id)
        {
            Some(known) => *known = session.clone(),
            None => self.sessions.push(session.clone()),
        }
        let panel = self
            .slots
            .iter()
            .find(|slot| !slot.closing && slot.panel.read(cx).session_id == previous_session_id)
            .map(|slot| slot.panel.clone());
        if let Some(panel) = panel {
            panel.update(cx, |panel, cx| {
                panel.attach_startup_session(session, cx);
                panel.prefetch_persisted_history(cx);
            });
            // The forked session replaces the old watch on the same panel.
            self.bridge.send(Command::Unwatch {
                session_id: previous_session_id,
            });
            self.bridge.send(Command::Watch { session_id: new_id });
        } else {
            let index = self.open_session(session, cx);
            self.set_active(index, cx);
            self.focus_pending = true;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn personal(id: &str, dir: Option<&str>) -> jcode_sdk::SessionInfo {
        let mut session = super::super::tests::session_info(id, Some("Personal Assistant"));
        session.role = Some("personal".into());
        session.working_dir = dir.map(str::to_owned);
        session
    }

    fn panel_session(workspace: &Entity<Workspace>, cx: &mut gpui::TestAppContext) -> String {
        workspace.read_with(cx, |workspace, cx| {
            workspace.slots[workspace.active]
                .panel
                .read(cx)
                .session_id
                .clone()
        })
    }

    #[gpui::test]
    fn startup_opens_the_personal_session_instead_of_a_draft(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            workspace.open_startup_draft(cx);
            workspace
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}
        let mut other = super::super::tests::session_info("session_owl_other", Some("Other"));
        other.working_dir = Some("/nowhere/other".into());
        workspace.update(vcx, |workspace, cx| {
            workspace.apply(
                Update::Sessions {
                    sessions: vec![other, personal("session_fox_personal", Some("/home/user"))],
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(panel_session(&workspace, vcx), "session_fox_personal");
        workspace.read_with(vcx, |workspace, _| {
            assert_eq!(workspace.slots.len(), 1, "the startup draft is replaced");
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::Watch { session_id }) if session_id == "session_fox_personal"),
            "the opened Personal session is watched"
        );
    }

    #[gpui::test]
    fn startup_keeps_the_draft_when_personal_is_disabled_or_missing(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.open_startup_draft(cx);
            workspace
        });
        vcx.run_until_parked();
        workspace.update(vcx, |workspace, cx| {
            workspace.sessions = vec![personal("session_fox_personal", None)];
            assert!(
                !workspace.open_personal_on_startup(false, cx),
                "a disabled Personal Agent never takes over the startup draft"
            );
            workspace.sessions.clear();
            assert!(
                !workspace.maybe_open_personal_on_startup(cx),
                "without a Personal session the draft stays"
            );
        });
        vcx.run_until_parked();
        assert_eq!(panel_session(&workspace, vcx), Panel::STARTUP_SESSION_ID);
    }

    #[gpui::test]
    fn relocated_personal_session_replaces_the_open_panel_and_keeps_history(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            let old = personal("session_fox_old", Some("/home/old"));
            workspace.sessions = vec![old.clone()];
            workspace.active = workspace.open_session(old, cx);
            workspace
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}
        workspace.update(vcx, |workspace, cx| {
            workspace.apply(
                Update::PersonalRelocated {
                    session: personal("session_owl_new", Some("/home/new")),
                    previous_session_id: "session_fox_old".into(),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(panel_session(&workspace, vcx), "session_owl_new");
        workspace.read_with(vcx, |workspace, _| {
            assert_eq!(workspace.slots.len(), 1, "the panel is replaced in place");
            let old = workspace
                .sessions
                .iter()
                .find(|session| session.session_id == "session_fox_old")
                .expect("the previous session stays in history");
            assert_eq!(old.role, None, "history no longer pins the old session");
            let new = workspace
                .sessions
                .iter()
                .find(|session| session.session_id == "session_owl_new")
                .expect("the forked session joins the catalog");
            assert_eq!(new.role.as_deref(), Some("personal"));
            assert_eq!(new.working_dir.as_deref(), Some("/home/new"));
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::Unwatch { session_id }) if session_id == "session_fox_old")
        );
        assert!(
            matches!(commands.try_recv(), Ok(Command::Watch { session_id }) if session_id == "session_owl_new")
        );
    }

    #[gpui::test]
    fn cleared_personal_session_keeps_its_notice_and_stays_personal(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            let old = personal("session_fox_old", Some("/home/user"));
            workspace.sessions = vec![old.clone()];
            workspace.active = workspace.open_session(old, cx);
            workspace
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}

        let panel = workspace.read_with(vcx, |workspace, _| {
            workspace.slots[workspace.active].panel.clone()
        });
        panel.update(vcx, |panel, cx| {
            panel.items.push(crate::panel::Item::User("old question".into()));
            panel
                .items
                .push(crate::panel::Item::Assistant("old answer".into()));
            panel.clear_conversation();
            cx.notify();
        });
        vcx.run_until_parked();

        // The Bridge moved Personal ownership to the id pi reported.
        workspace.update(vcx, |workspace, cx| {
            workspace.apply(
                Update::PersonalRelocated {
                    session: personal("session_owl_new", Some("/home/user")),
                    previous_session_id: "session_fox_old".into(),
                },
                cx,
            );
            workspace.apply(
                Update::History {
                    session_id: "session_owl_new".into(),
                    messages: Vec::new(),
                    images: Vec::new(),
                },
                cx,
            );
        });
        vcx.run_until_parked();

        assert_eq!(panel_session(&workspace, vcx), "session_owl_new");
        workspace.read_with(vcx, |workspace, cx| {
            let panel = workspace.slots[workspace.active].panel.read(cx);
            assert_eq!(
                panel.items.len(),
                1,
                "the cleared transcript must not come back: {:?}",
                *panel.items
            );
            assert!(matches!(panel.items[0], crate::panel::Item::ContextCleared));
            let current = workspace
                .personal_session()
                .expect("the panel is still the Personal Agent");
            assert_eq!(current.session_id, "session_owl_new");
            assert_eq!(current.role.as_deref(), Some("personal"));
            assert_eq!(current.working_dir.as_deref(), Some("/home/user"));
        });
        let mut created = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if matches!(
                command,
                Command::CreateSession { .. } | Command::CreateRemoteSession { .. }
            ) {
                created.push(command);
            }
        }
        assert!(
            created.is_empty(),
            "a cleared Personal session must never heal into a plain session"
        );
    }

    #[gpui::test]
    fn failed_clear_replaces_the_boundary_with_an_error(cx: &mut gpui::TestAppContext) {
        let (bridge, _commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            let old = personal("session_fox_old", Some("/home/user"));
            workspace.sessions = vec![old.clone()];
            workspace.active = workspace.open_session(old, cx);
            workspace
        });
        vcx.run_until_parked();
        let panel = workspace.read_with(vcx, |workspace, _| {
            workspace.slots[workspace.active].panel.clone()
        });
        panel.update(vcx, |panel, _| {
            panel.items.push(crate::panel::Item::User("old question".into()));
            panel.clear_conversation();
            assert!(matches!(panel.items[0], crate::panel::Item::ContextCleared));
        });

        workspace.update(vcx, |workspace, cx| {
            workspace.apply(
                Update::ClearFailed {
                    session_id: "session_fox_old".into(),
                    reason: "Could not clear the context: pi died".into(),
                },
                cx,
            );
        });
        vcx.run_until_parked();

        panel.read_with(vcx, |panel, _| {
            assert!(
                !panel
                    .items
                    .iter()
                    .any(|item| matches!(item, crate::panel::Item::ContextCleared)),
                "a failed clear must not keep claiming the context was cleared: {:?}",
                *panel.items
            );
            assert!(
                panel.items.iter().any(|item| matches!(
                    item,
                    crate::panel::Item::Error(text) if text.contains("Could not clear the context")
                )),
                "the failure must be visible: {:?}",
                *panel.items
            );
        });
    }

    #[gpui::test]
    fn relocate_folder_picker_sends_relocate_command_only_on_confirm(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = harness::spawn_recording();
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("workspace");
        std::fs::create_dir_all(&target).unwrap();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            let old = personal("session_fox_old", Some("/home/old"));
            workspace.sessions = vec![old.clone()];
            workspace.active = workspace.open_session(old, cx);
            workspace
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}
        workspace.update(vcx, |workspace, cx| {
            workspace.folder_picker_relocates_personal = true;
            workspace.folder_picker_dir = Some(target.clone());
            workspace.confirm_folder_picker(cx);
        });
        vcx.run_until_parked();
        let sent = commands.try_recv();
        match sent {
            Ok(Command::RelocatePersonal { working_dir, .. }) => {
                assert_eq!(PathBuf::from(working_dir), target);
            }
            Ok(_) => panic!("expected RelocatePersonal, got another command"),
            Err(error) => panic!("expected RelocatePersonal, got {error:?}"),
        }
        workspace.read_with(vcx, |workspace, _| {
            assert!(!workspace.folder_picker_relocates_personal);
            assert!(workspace.folder_picker_dir.is_none());
        });
    }

    #[gpui::test]
    fn relocating_to_the_current_directory_sends_nothing(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = harness::spawn_recording();
        let directory = tempfile::tempdir().unwrap();
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.set_test_bridge(bridge);
            let old = personal(
                "session_fox_old",
                Some(&directory.path().to_string_lossy()),
            );
            workspace.sessions = vec![old];
            workspace
        });
        vcx.run_until_parked();
        while commands.try_recv().is_ok() {}
        workspace.update(vcx, |workspace, cx| {
            workspace.folder_picker_relocates_personal = true;
            workspace.finish_relocate_personal(directory.path().to_path_buf(), cx);
        });
        vcx.run_until_parked();
        assert!(commands.try_recv().is_err());
    }

    fn role_session(
        id: &str,
        dir: &str,
        role: Option<&str>,
        parent: Option<&str>,
        function: Option<&str>,
        project_origin: Option<&str>,
    ) -> jcode_sdk::SessionInfo {
        let mut session = super::super::tests::session_info(id, Some(id));
        session.working_dir = Some(dir.into());
        session.role = role.map(str::to_owned);
        session.parent_session_id = parent.map(str::to_owned);
        session.worker_function = function.map(str::to_owned);
        session.project_origin = project_origin.map(str::to_owned);
        session.project_id = project_origin.map(|_| "shopfront".to_owned());
        if role == Some("worker") {
            session.agent_label = Some(format!("{id} task"));
        }
        session
    }

    #[gpui::test]
    fn sidebar_pins_personal_and_gives_the_project_lead_its_own_group(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.sessions = vec![
                role_session(
                    "session_owl_user",
                    "/nowhere/userproj",
                    None,
                    None,
                    None,
                    None,
                ),
                role_session(
                    "session_fox_personal",
                    "/home/user",
                    Some("personal"),
                    None,
                    None,
                    None,
                ),
                role_session(
                    "session_hare_lead",
                    "/nowhere/shopfront",
                    Some("project"),
                    Some("session_fox_personal"),
                    None,
                    Some("agent"),
                ),
                role_session(
                    "session_elk_dev",
                    "/nowhere/shopfront",
                    Some("worker"),
                    Some("session_hare_lead"),
                    Some("dev"),
                    Some("agent"),
                ),
                role_session(
                    "session_wren_verify",
                    "/nowhere/shopfront",
                    Some("worker"),
                    Some("session_hare_lead"),
                    Some("verify"),
                    Some("agent"),
                ),
            ];
            workspace.active = 0;
            workspace.sidebar_closed_sessions.extend([
                "session_owl_user".to_string(),
                "session_hare_lead".to_string(),
                "session_elk_dev".to_string(),
                "session_wren_verify".to_string(),
            ]);
            workspace
        });
        vcx.run_until_parked();
        let layout = workspace.read_with(vcx, |workspace, _| {
            workspace
                .sidebar_session_layout
                .iter()
                .map(|row| {
                    (
                        row.session_id.clone(),
                        row.project,
                        row.header,
                        row.depth,
                    )
                })
                .collect::<Vec<_>>()
        });
        // The Personal row leads the list, outside every project group.
        assert_eq!(layout[0].0, "session_fox_personal");
        assert_eq!(layout[0].1, PERSONAL_GROUP);
        assert!(!layout[0].2);
        // Its Project Lead is the root of its own project group, never nested.
        let lead = layout
            .iter()
            .find(|row| row.0 == "session_hare_lead")
            .expect("lead row renders");
        assert_ne!(lead.1, PERSONAL_GROUP);
        assert!(lead.2, "the lead is the project group root row");
        assert_eq!(lead.3, 0);
        // Workers nest under the lead inside that group.
        for worker in ["session_elk_dev", "session_wren_verify"] {
            let row = layout
                .iter()
                .find(|row| row.0 == worker)
                .expect("worker row renders");
            assert_eq!(row.1, lead.1);
            assert_eq!(row.3, 1, "workers nest under the Project Lead");
            assert!(!row.2);
        }
        // The user's own project stays a separate group.
        let user = layout
            .iter()
            .find(|row| row.0 == "session_owl_user")
            .expect("user row renders");
        assert_ne!(user.1, lead.1);
        assert_ne!(user.1, PERSONAL_GROUP);
        // Role pills render for Personal, Project Lead and every worker.
        assert!(vcx.debug_bounds("sidebar-role-pill-0").is_some());
        let personal_pill = vcx.debug_bounds("sidebar-role-pill-0").unwrap();
        let personal_row = vcx.debug_bounds("sidebar-session-0").unwrap();
        assert!(personal_pill.top() >= personal_row.top());
        for (index, row) in layout.iter().enumerate() {
            let selector = format!("sidebar-role-pill-{index}");
            let has_pill = vcx
                .debug_bounds(Box::leak(selector.into_boxed_str()))
                .is_some();
            let expects_pill = row.0 != "session_owl_user";
            assert_eq!(
                has_pill, expects_pill,
                "row {index} ({}) pill expectation",
                row.0
            );
        }
        // Only the agent-created project header carries its own marker.
        let lead_marker = format!("sidebar-project-agent-{}", lead.1);
        let user_marker = format!("sidebar-project-agent-{}", user.1);
        assert!(
            vcx.debug_bounds(Box::leak(lead_marker.into_boxed_str()))
                .is_some()
        );
        assert!(
            vcx.debug_bounds(Box::leak(user_marker.into_boxed_str()))
                .is_none()
        );
    }

    #[gpui::test]
    fn user_projects_keep_the_default_header_without_an_agent_marker(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.sessions = vec![
                role_session(
                    "session_owl_user_a",
                    "/nowhere/userproj",
                    None,
                    None,
                    None,
                    Some(""),
                ),
                role_session(
                    "session_hare_user_b",
                    "/nowhere/userproj",
                    Some("project"),
                    None,
                    None,
                    Some("user"),
                ),
            ];
            workspace
                .sidebar_closed_sessions
                .extend([
                    "session_owl_user_a".to_string(),
                    "session_hare_user_b".to_string(),
                ]);
            workspace
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-project-0").is_some());
        assert!(
            vcx.debug_bounds("sidebar-project-agent-0").is_none(),
            "user projects never wear the agent marker"
        );
        assert!(
            vcx.debug_bounds("sidebar-role-pill-0").is_none(),
            "an ordinary session has no role pill"
        );
        assert!(vcx.debug_bounds("sidebar-role-pill-1").is_some());
    }
}
