//! Ctrl+wheel over the sidebar resizes its text without scrolling the list.
use super::*;

#[gpui::test]
fn ctrl_wheel_over_sidebar_steps_sidebar_font_size(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.push_test_panel("sidebar font", cx);
        workspace
    });
    vcx.run_until_parked();
    let previous = crate::config::sidebar_font_size();
    crate::config::set_sidebar_font_size(crate::config::SIDEBAR_FONT_SIZE_DEFAULT).unwrap();
    workspace.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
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
    assert_eq!(
        crate::config::sidebar_font_size(),
        crate::config::normalize_sidebar_font_size(
            crate::config::SIDEBAR_FONT_SIZE_DEFAULT - crate::config::SIDEBAR_FONT_SIZE_STEP
        )
    );
    crate::config::set_sidebar_font_size(previous).unwrap();
    workspace.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(workspace.read_with(vcx, |w, _| w.show_sidebar));
}
