//! End-to-end sidebar font sizing: the settings row, Ctrl+wheel over the
//! sidebar, and the sidebar text that actually paints. One test drives the
//! whole flow because the size is process-wide state shared with other tests.
use super::*;

/// Restores the shared sidebar font size when the test ends.
struct RestoreSidebarFont(f32);

impl Drop for RestoreSidebarFont {
    fn drop(&mut self) {
        let _ = crate::config::set_sidebar_font_size(self.0);
    }
}

#[gpui::test]
fn sidebar_font_size_setting_and_ctrl_wheel_resize_the_rendered_sidebar(
    cx: &mut gpui::TestAppContext,
) {
    let _restore = RestoreSidebarFont(crate::config::sidebar_font_size());
    let default = crate::config::SIDEBAR_FONT_SIZE_DEFAULT;
    let step = crate::config::SIDEBAR_FONT_SIZE_STEP;
    crate::config::set_sidebar_font_size(default).unwrap();
    let project = tempfile::tempdir().unwrap();
    let directory = project.path().to_string_lossy().into_owned();
    let mut first = crate::workspace::tests::session_info("sidebar-font-a", Some("A"));
    first.working_dir = Some(directory.clone());
    let mut second = crate::workspace::tests::session_info("sidebar-font-b", Some("B"));
    second.working_dir = Some(directory);
    cx.update(|cx| {
        crate::bind_workspace_keys(cx);
        crate::input::bind_keys(cx);
    });
    let (workspace, vcx) = cx.add_window_view(move |_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.set_test_bridge(harness::spawn_recording().0);
        workspace
            .sidebar_closed_sessions
            .extend("sidebar-font-a sidebar-font-b".split(' ').map(str::to_owned));
        workspace.sessions = vec![first, second];
        workspace
    });
    vcx.run_until_parked();

    let title = |vcx: &mut gpui::VisualTestContext| {
        vcx.debug_bounds("sidebar-session-title-0")
            .expect("session title paints")
            .size
            .height
    };
    let label = |vcx: &mut gpui::VisualTestContext| {
        vcx.debug_bounds("sidebar-project-label-0")
            .expect("project label paints")
            .size
            .height
    };
    assert_eq!(
        crate::config::sidebar_project_title_font_size() - crate::config::sidebar_font_size(),
        crate::config::SIDEBAR_PROJECT_TITLE_OFFSET,
        "project titles render two points above the session names"
    );
    let title_at_default = title(vcx);
    let label_at_default = label(vcx);
    assert!(title_at_default > px(0.0) && label_at_default > px(0.0));

    // Settings → Appearance: the row paints, + steps the size, the sidebar grows.
    crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
    vcx.run_until_parked();
    let appearance = vcx.debug_bounds("settings-section-appearance").unwrap();
    vcx.simulate_click(appearance.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let row = vcx
        .debug_bounds("settings-sidebar-font-size")
        .expect("sidebar font size row paints");
    assert!(row.size.width > px(0.0));
    assert!(vcx.debug_bounds("settings-sidebar-font-value").is_some());
    for _ in 0..2 {
        let increase = vcx
            .debug_bounds("settings-sidebar-font-increase")
            .unwrap();
        vcx.simulate_click(increase.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
    }
    assert_eq!(crate::config::sidebar_font_size(), default + 2.0 * step);
    let close = vcx.debug_bounds("settings-close").unwrap();
    vcx.simulate_click(close.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let title_at_larger = title(vcx);
    assert!(title_at_larger > title_at_default, "session names grew");
    assert!(label(vcx) > label_at_default, "project titles grew");

    // Restore default puts the rendered text back.
    crate::workspace::tests::click_sidebar_navigation(&workspace, vcx, "sidebar-settings-tab");
    vcx.run_until_parked();
    let appearance = vcx.debug_bounds("settings-section-appearance").unwrap();
    vcx.simulate_click(appearance.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let reset = vcx.debug_bounds("settings-sidebar-font-reset").unwrap();
    vcx.simulate_click(reset.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(crate::config::sidebar_font_size(), default);
    let close = vcx.debug_bounds("settings-close").unwrap();
    vcx.simulate_click(close.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(title(vcx), title_at_default);

    // Ctrl+wheel over the sidebar steps the size; a plain wheel does not.
    let target = vcx.debug_bounds("sidebar-session-0").unwrap().center();
    vcx.simulate_event(gpui::ScrollWheelEvent {
        position: target,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., -1.)),
        modifiers: gpui::Modifiers {
            control: true,
            ..gpui::Modifiers::default()
        },
        touch_phase: gpui::TouchPhase::Started,
    });
    vcx.run_until_parked();
    assert_eq!(crate::config::sidebar_font_size(), default - step);
    assert!(title(vcx) < title_at_default, "sidebar text shrank");
    assert!(workspace.read_with(vcx, |w, _| w.show_sidebar));

    vcx.simulate_event(gpui::ScrollWheelEvent {
        position: target,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
        modifiers: gpui::Modifiers::default(),
        touch_phase: gpui::TouchPhase::Started,
    });
    vcx.run_until_parked();
    assert_eq!(crate::config::sidebar_font_size(), default - step);
}
