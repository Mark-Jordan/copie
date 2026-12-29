//! Accounts panel entry points that still exist in pi-gui: the sidebar, utility
//! menu and panel-window `OpenAccounts` action, never a composer slash command.
use super::*;

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
    session: &str,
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
        workspace.push_test_panel(session, cx);
        workspace
    });
    workspace.update_in(vcx, |workspace, window, cx| {
        workspace.focus_active(window, cx)
    });
    vcx.run_until_parked();
    (workspace, vcx, commands)
}

fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(bounds.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn single_panel_footer_accounts_preserves_draft_conversation_and_bounds(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx, commands) = setup(cx, "single-login-source");
    let source = workspace.read_with(vcx, |w, _| w.slots[0].panel.clone());
    workspace.update(vcx, |w, cx| {
        w.single_panel = true;
        source.update(cx, |panel, cx| {
            *panel.items = vec![
                crate::panel::Item::User("Keep this conversation".into()),
                crate::panel::Item::Assistant("And its response".into()),
            ];
            panel.input.update(cx, |input, cx| {
                input.set_content("Unsent draft survives Accounts".into(), cx);
            });
        });
        cx.notify();
    });
    vcx.run_until_parked();
    let before = source.read_with(vcx, |panel, cx| {
        (panel.items.to_vec(), panel.input.read(cx).content.clone())
    });
    let layout = workspace.read_with(vcx, |w, _| {
        (w.active, w.active_row, w.slots[0].width_fraction)
    });
    let bounds = vcx.debug_bounds("single-panel-root").unwrap();
    let input_bounds = vcx.debug_bounds("prompt-input").unwrap();
    let request = crate::workspace::OpenAccounts {
        source: source.entity_id(),
        login_command: None,
    };
    workspace.update_in(vcx, |w, window, cx| w.open_accounts(&request, window, cx));
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("single-panel-root"), Some(bounds));
    assert_eq!(vcx.debug_bounds("prompt-input"), Some(input_bounds));
    assert!(vcx.debug_bounds("login-dialog").is_none());
    workspace.read_with(vcx, |w, cx| {
        assert_eq!(w.slots.len(), 1);
        assert_eq!(w.slots[0].panel, source);
        assert_eq!((w.active, w.active_row, w.slots[0].width_fraction), layout);
        let panel = source.read(cx);
        assert_eq!(
            (panel.items.to_vec(), panel.input.read(cx).content.clone()),
            before
        );
    });
    let child = accounts_child(vcx);
    let mut child_cx = gpui::VisualTestContext::from_window(child, vcx);
    child_cx.run_until_parked();
    assert!(child_cx.debug_bounds("accounts-panel").is_some());
    click(&mut child_cx, "login-close");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        assert_eq!(cx.windows().len(), 1);
        assert!(source.read(cx).input_focus_handle(cx).is_focused(window));
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::RefreshRuntime { session_id }) if session_id == "single-login-source")
    );
    assert!(commands.try_recv().is_err());
}

fn accounts_child(vcx: &mut gpui::VisualTestContext) -> gpui::AnyWindowHandle {
    vcx.update(|_, cx| {
        cx.windows()
            .into_iter()
            .find(|handle| handle.downcast::<panel_window::PanelWindow>().is_some())
            .expect("Accounts opens a separate native window")
    })
}

#[gpui::test]
fn single_panel_accounts_choose_model_closes_accounts_and_opens_shared_picker(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx, commands) = setup(cx, "single-login-model");
    workspace.update(vcx, |w, cx| {
        w.single_panel = true;
        cx.notify();
    });
    vcx.run_until_parked();
    let source = workspace.read_with(vcx, |w, _| w.slots[0].panel.clone());
    let request = crate::workspace::OpenAccounts {
        source: source.entity_id(),
        login_command: None,
    };
    workspace.update_in(vcx, |w, window, cx| w.open_accounts(&request, window, cx));
    vcx.run_until_parked();
    let child = accounts_child(vcx);
    child
        .downcast::<panel_window::PanelWindow>()
        .unwrap()
        .update(vcx, |root, _, cx| {
            root.panel
                .update(cx, |_, cx| cx.emit(crate::panel::AccountsPanelChooseModel));
        })
        .unwrap();
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        assert!(!cx.windows().contains(&child));
        assert_eq!(cx.windows().len(), 1);
    });
    // No routes yet: the shared entry point offers a runtime refresh in place.
    assert!(vcx.debug_bounds("recovery-connect-account").is_none());
    assert!(vcx.debug_bounds("recovery-refresh-models").is_some());
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.slots.len(), 1);
        assert_eq!(w.slots[w.active].panel, source);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::RefreshRuntime { session_id }) if session_id == "single-login-model")
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn footer_and_account_model_actions_share_slash_menu_without_new_windows(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx, commands) = setup(cx, "unified-model-picker");
    let source = workspace.read_with(vcx, |w, _| w.slots[0].panel.clone());
    source.update(vcx, |panel, cx| {
        panel.apply(
            &jcode_sdk::ApiEvent::RuntimeInfo {
                session_id: "unified-model-picker".into(),
                provider: Some("openai".into()),
                model: Some("test".into()),
                reasoning_effort: None,
                auth_method: None,
                account_label: None,
                routes: vec![jcode_sdk::ModelRouteInfo {
                    model: "test".into(),
                    provider: "openai".into(),
                    api_method: "openai-api-key".into(),
                    available: true,
                    detail: String::new(),
                    usage: None,
                }],
            },
            cx,
        );
        panel.input.update(cx, |input, cx| {
            input.set_content("keep this draft".into(), cx)
        });
    });
    for single in [false, true] {
        workspace.update(vcx, |w, cx| {
            w.single_panel = single;
            source.update(cx, |_, cx| cx.notify());
            cx.notify();
        });
        vcx.run_until_parked();
        click(vcx, "panel-model");
        assert!(vcx.debug_bounds("slash-command-overlay").is_some());
        assert!(vcx.debug_bounds("recovery-model-picker").is_none());
        vcx.update(|_, cx| assert_eq!(cx.windows().len(), 1));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        source.read_with(vcx, |panel, cx| {
            assert_eq!(panel.input.read(cx).content.as_ref(), "keep this draft")
        });
        source.update(vcx, |panel, cx| panel.choose_account_model(cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("slash-command-overlay").is_some());
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(
            matches!(commands.try_recv(), Ok(Command::SetModel { model, .. }) if model == "openai-api:test")
        );
        source.read_with(vcx, |panel, cx| {
            assert_eq!(panel.input.read(cx).content.as_ref(), "keep this draft")
        });
    }
    assert!(commands.try_recv().is_err());
}
