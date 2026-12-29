//! Workspace-wide version and updater status in the header chrome.
use super::*;
use crate::updates::{ReleaseStatus, UpdateState};

fn status_label(release: &ReleaseStatus, update: &UpdateState) -> (String, Option<&'static str>) {
    match update {
        UpdateState::Checking => (crate::i18n::tr("Updating…").into(), None),
        UpdateState::Available { version } => (
            crate::i18n::tr_fmt("Downloading {}…", &[&version]),
            None,
        ),
        UpdateState::ReadyToRestart { .. } => (
            crate::i18n::tr("Update ready").into(),
            Some(crate::i18n::tr("Restart")),
        ),
        UpdateState::Finished { .. } => (crate::i18n::tr("Update result").into(), None),
        UpdateState::Failed { .. } => (
            crate::i18n::tr("Update failed").into(),
            Some(crate::i18n::tr("Retry")),
        ),
        UpdateState::Idle => match release {
            ReleaseStatus::Unknown | ReleaseStatus::Checking => (
                crate::i18n::tr("Checking for updates…").into(),
                None,
            ),
            ReleaseStatus::Current { .. } => (
                crate::i18n::tr_fmt(
                    "Up to date · v{}",
                    &[crate::update_entry::RELEASE_VERSION],
                ),
                None,
            ),
            // pi-gui has no in-place installer, so the action always opens the
            // release page, in source checkouts too.
            ReleaseStatus::Newer { version, .. } => (
                crate::i18n::tr_fmt("New version v{} available", &[&version]),
                Some(crate::i18n::tr("Download")),
            ),
            ReleaseStatus::Error { .. } => (crate::i18n::tr("Unable to check").into(), None),
            ReleaseStatus::Source => (crate::i18n::tr("Development build").into(), None),
        },
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
    Busy,
    Good,
    News,
    Bad,
}

/// What a check the user just asked for is doing, shown beside the version.
/// `None` when the Restart or Update action already says it.
fn check_feedback(release: &ReleaseStatus, update: &UpdateState) -> Option<(String, Tone)> {
    Some(match update {
        UpdateState::Checking => (crate::i18n::tr("Checking…").into(), Tone::Busy),
        UpdateState::Available { version } => (
            crate::i18n::tr_fmt("Downloading {}…", &[&version]),
            Tone::Busy,
        ),
        UpdateState::ReadyToRestart { .. } => return None,
        UpdateState::Failed { .. } => (crate::i18n::tr("Update failed").into(), Tone::Bad),
        UpdateState::Finished { .. } | UpdateState::Idle => match release {
            ReleaseStatus::Unknown | ReleaseStatus::Checking => {
                (crate::i18n::tr("Checking…").into(), Tone::Busy)
            }
            ReleaseStatus::Current { .. } => (
                crate::i18n::tr_fmt(
                    "Up to date · v{}",
                    &[crate::update_entry::RELEASE_VERSION],
                ),
                Tone::Good,
            ),
            ReleaseStatus::Newer { version, .. } => {
                (crate::i18n::tr_fmt("New version v{}", &[&version]), Tone::News)
            }
            // The pill stays short; the reason is in the tooltip and /update.
            ReleaseStatus::Error { .. } => {
                (crate::i18n::tr("Couldn't check for updates").into(), Tone::Bad)
            }
            ReleaseStatus::Source => return None,
        },
    })
}

fn visible_feedback() -> Option<(String, Tone)> {
    updates::user_check_visible()
        .then(|| check_feedback(&updates::release_status(), &updates::current()))
        .flatten()
}

const CHAR_WIDTH: f32 = 5.4;

/// Size the pill to its short version string, with room for an optional action
/// and the result of a check the user asked for.
pub(super) fn pill_width() -> f32 {
    let (_, action) = status_label(&updates::release_status(), &updates::current());
    let version =
        ((crate::build_info::VERSION.len() + 1) as f32 * CHAR_WIDTH + 16.0).clamp(64.0, 132.0);
    let feedback = visible_feedback().map_or(0.0, |(text, _)| {
        text.chars().count() as f32 * CHAR_WIDTH + 8.0
    });
    (version + feedback + action.map_or(0.0, |label| label.len() as f32 * CHAR_WIDTH + 12.0)).ceil()
}

impl Workspace {
    /// Clicking the version pill or picking "Check for Updates…": ask for the
    /// latest public pi-gui release. The read happens on a worker thread and
    /// the pill shows its progress and result. Nothing is downloaded or
    /// installed; a newer release offers its download page instead.
    pub(crate) fn check_for_updates() {
        updates::note_user_check();
        updates::check_release_now();
    }

    fn render_version_pill(
        &mut self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let release = updates::release_status();
        let update = updates::current();
        let (label, action) = status_label(&release, &update);
        let feedback = visible_feedback();
        let theme = Theme::global();
        let feedback = feedback.map(|(text, tone)| {
            let color = match tone {
                Tone::Busy => theme.ACCENT,
                Tone::Good => theme.OK,
                Tone::News => theme.ACCENT,
                Tone::Bad => theme.ERROR,
            };
            let content = if tone == Tone::Busy {
                let ticker = self.version_pulse.get(
                    "check",
                    crate::pulse_text::Kind::PulseText {
                        text: text.into(),
                        period: crate::pulse_text::TOOL_PULSE_PERIOD,
                        curve: version_check_pulse,
                    },
                    cx,
                );
                ticker.into_any_element()
            } else {
                div().child(text).into_any_element()
            };
            div()
                .id("workspace-version-check")
                .debug_selector(|| "workspace-version-check".into())
                .flex_none()
                .text_color(color)
                .font_family(theme.FONT_MONO)
                .text_size(px(9.0))
                .child(content)
        });
        if feedback.is_none() {
            self.version_pulse.retain(|_| false);
        }
        let detail = match &update {
            UpdateState::Finished { message } | UpdateState::Failed { message } => message.clone(),
            _ => match &release {
                ReleaseStatus::Error { message } => message.clone(),
                ReleaseStatus::Source => crate::i18n::tr(
                    "Local source build. Release status cannot establish whether this checkout is current. Use Ctrl+R to rebuild local changes.",
                )
                .into(),
                ReleaseStatus::Current { .. } => crate::i18n::tr_fmt(
                    "You are on the latest pi-gui release, v{}.",
                    &[crate::update_entry::RELEASE_VERSION],
                ),
                ReleaseStatus::Newer { version, .. } => crate::i18n::tr_fmt(
                    "New version v{} is available. Open the release page to download it.",
                    &[&version],
                ),
                _ => label.clone(),
            },
        };
        // The action is a link: pi-gui never installs a release in place.
        let download = match &release {
            ReleaseStatus::Newer { url, .. } => Some(url.clone()),
            _ => None,
        };
        div()
            .id("workspace-version")
            .debug_selector(|| "workspace-version".into())
            .w(px(width - 4.0))
            .h(px(18.0))
            .rounded_full()
            .bg(Theme::global().PANEL_BG)
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .occlude()
            .cursor_pointer()
            .hover(|el| el.bg(Theme::global().ACCENT.opacity(0.08)))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
            })
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                Self::check_for_updates();
                cx.notify();
            }))
            .tooltip(move |_, cx| {
                cx.new(|_| {
                    live_tabs::TabTooltip(
                        crate::i18n::tr_fmt(
                            "{}\nClick to check for updates",
                            &[&if detail == label {
                                label.clone()
                            } else {
                                format!("{label}\n{detail}")
                            }],
                        )
                        .into(),
                    )
                })
                .into()
            })
            .child(
                div()
                    .id("workspace-build")
                    .debug_selector(|| "workspace-build".into())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_family(Theme::global().FONT_MONO)
                    .text_size(px(9.0))
                    .text_color(Theme::global().TEXT_DIM)
                    .tooltip(|_, cx| cx.new(|_| crate::build_info::BuildTooltip).into())
                    .child(crate::build_info::version()),
            )
            .children(feedback)
            .when_some(action, |el, action| {
                el.child(
                    div()
                        .id("workspace-update-button")
                        .debug_selector(|| "workspace-update-button".into())
                        .flex_none()
                        .px_1()
                        .h(px(16.0))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(Theme::global().ACCENT.opacity(0.12))
                        .text_color(Theme::global().ACCENT)
                        .font_family(Theme::global().FONT_MONO)
                        .text_size(px(9.0))
                        .cursor_pointer()
                        .hover(|el| el.bg(Theme::global().ACCENT.opacity(0.22)))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            match &download {
                                Some(url) => cx.open_url(url),
                                None => Self::check_for_updates(),
                            }
                            cx.notify();
                        }))
                        .child(action),
                )
            })
    }

    pub(super) fn render_version_header(
        &mut self,
        left: f32,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .absolute()
            .left(px(left))
            .top_0()
            .w(px(width))
            .h(px(height))
            .flex()
            .items_center()
            .child(self.render_version_pill(width, cx))
            .into_any_element()
    }

    pub(super) fn render_version_footer(
        &mut self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.render_version_pill(width, cx)
            .absolute()
            .right(px(8.0))
            .bottom(px(3.0))
            .into_any_element()
    }
}

fn version_check_pulse(phase: f32) -> f32 {
    0.6 + 0.4 * (phase * std::f32::consts::TAU).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_status_never_calls_an_unchecked_build_latest() {
        let running = crate::update_entry::RELEASE_VERSION;
        for release in [
            ReleaseStatus::Unknown,
            ReleaseStatus::Checking,
            ReleaseStatus::Source,
            ReleaseStatus::Error {
                message: "offline".into(),
            },
        ] {
            let (label, action) = status_label(&release, &UpdateState::Idle);
            assert_ne!(label, format!("Up to date · v{running}"));
            assert!(action.is_none());
        }
        assert_eq!(
            status_label(
                &ReleaseStatus::Current {
                    latest: "1.0.0".into()
                },
                &UpdateState::Idle
            ),
            (format!("Up to date · v{running}"), None)
        );
        let newer = ReleaseStatus::Newer {
            version: "1.1.0".into(),
            url: "https://github.com/Mark-Jordan/pi-gui/releases/tag/v1.1.0".into(),
        };
        assert_eq!(
            status_label(&newer, &UpdateState::Idle),
            ("New version v1.1.0 available".into(), Some("Download"))
        );
        assert_eq!(status_label(&newer, &UpdateState::Checking).1, None);
        assert_eq!(
            status_label(
                &newer,
                &UpdateState::ReadyToRestart {
                    version: "1.1.0".into()
                }
            )
            .1,
            Some("Restart")
        );
    }

    #[test]
    fn a_requested_check_reports_progress_then_its_result() {
        let running = crate::update_entry::RELEASE_VERSION;
        let current = ReleaseStatus::Current {
            latest: "1.0.0".into(),
        };
        assert_eq!(
            check_feedback(&ReleaseStatus::Checking, &UpdateState::Idle),
            Some(("Checking…".into(), Tone::Busy))
        );
        assert_eq!(
            check_feedback(&current, &UpdateState::Checking),
            Some(("Checking…".into(), Tone::Busy))
        );
        assert_eq!(
            check_feedback(&current, &UpdateState::Idle),
            Some((format!("Up to date · v{running}"), Tone::Good))
        );
        assert_eq!(
            check_feedback(
                &current,
                &UpdateState::Finished {
                    message: "current".into()
                }
            ),
            Some((format!("Up to date · v{running}"), Tone::Good))
        );
        assert_eq!(
            check_feedback(
                &ReleaseStatus::Newer {
                    version: "1.1.0".into(),
                    url: "https://github.com/Mark-Jordan/pi-gui/releases/tag/v1.1.0".into(),
                },
                &UpdateState::Idle
            ),
            Some(("New version v1.1.0".into(), Tone::News))
        );
        assert_eq!(
            check_feedback(
                &ReleaseStatus::Error {
                    message: "offline".into()
                },
                &UpdateState::Idle
            ),
            Some(("Couldn't check for updates".into(), Tone::Bad))
        );
        assert_eq!(
            check_feedback(
                &current,
                &UpdateState::ReadyToRestart {
                    version: "1.1.0".into()
                }
            ),
            None,
            "Restart already says it"
        );
    }
    #[gpui::test]
    fn workspace_version_lives_in_header_and_update_button_opens_the_release_page(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static REQUESTS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn check() {
            REQUESTS.fetch_add(1, Ordering::SeqCst);
        }
        let _guard = updates::test_lock();
        updates::clear_test_actions();
        updates::set_release_status(ReleaseStatus::Current {
            latest: "1.0.0".into(),
        });
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.push_test_panel("version-header", cx);
            w
        });
        let draw = |vcx: &mut gpui::VisualTestContext| {
            workspace.update(vcx, |_, cx| cx.notify());
            vcx.draw(
                gpui::point(px(0.), px(0.)),
                gpui::size(px(1200.), px(800.)),
                |_, _| div(),
            );
            vcx.run_until_parked();
        };
        draw(vcx);
        let header = vcx
            .debug_bounds("workspace-version")
            .expect("version in header");
        assert!(header.origin.y < px(60.));
        assert_eq!(header.size.height, px(18.0));
        assert!(header.size.width < px(132.0), "idle version stays compact");
        let fps = vcx.debug_bounds("fps-counter").unwrap();
        let build = vcx.debug_bounds("workspace-build").unwrap();
        assert!(header.left() >= fps.right());
        assert!((header.center().y - fps.center().y).abs() < px(1.0));
        assert!(build.size.height <= px(16.0));
        assert!(build.top() >= header.top() && build.bottom() <= header.bottom());
        assert!(vcx.debug_bounds("workspace-version-status").is_none());
        assert!(
            vcx.debug_bounds("panel-build").is_none(),
            "workspace footer must not duplicate version"
        );
        assert!(vcx.debug_bounds("workspace-update-button").is_none());
        // A newer release offers its download page. pi-gui never installs a
        // release in place, so the jcode installer must stay untouched.
        let release_url = "https://github.com/Mark-Jordan/pi-gui/releases/tag/v1.1.0";
        updates::set_release_status(ReleaseStatus::Newer {
            version: "1.1.0".into(),
            url: release_url.into(),
        });
        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe {
            updates::jcode_update_register_actions(check, check);
        }
        draw(vcx);
        let header = vcx.debug_bounds("workspace-version").unwrap();
        let button = vcx
            .debug_bounds("workspace-update-button")
            .expect("new release offers Download");
        let build = vcx.debug_bounds("workspace-build").unwrap();
        assert!(build.right() <= button.left());
        assert!((build.center().y - button.center().y).abs() < px(1.0));
        assert!(button.right() <= header.right());
        assert!(button.origin.y >= header.origin.y);
        assert!(button.bottom() <= header.bottom());
        assert_eq!(vcx.opened_url(), None);
        vcx.simulate_click(button.center(), gpui::Modifiers::default());
        draw(vcx);
        assert_eq!(
            vcx.opened_url().as_deref(),
            Some(release_url),
            "the action opens the release download page"
        );
        assert_eq!(
            REQUESTS.load(Ordering::SeqCst),
            0,
            "checking for updates must never reach the jcode installer"
        );
        assert!(
            vcx.debug_bounds("workspace-update-button").is_some(),
            "the download page stays reachable"
        );
        assert!(
            vcx.debug_bounds("update-chip").is_none(),
            "workspace uses footer pill, not update overlay"
        );
        // Clicking the version text itself starts a release check.
        updates::clear_test_actions();
        updates::set_release_status(ReleaseStatus::Current {
            latest: "1.0.0".into(),
        });
        draw(vcx);
        let build = vcx.debug_bounds("workspace-build").unwrap();
        let compact = vcx.debug_bounds("workspace-version").unwrap().size.width;
        assert!(vcx.debug_bounds("workspace-version-check").is_none());
        vcx.simulate_click(build.center(), gpui::Modifiers::default());
        draw(vcx);
        assert_eq!(updates::current(), UpdateState::Idle);
        assert_eq!(updates::release_status(), ReleaseStatus::Checking);
        assert_eq!(
            REQUESTS.load(Ordering::SeqCst),
            0,
            "checking for updates must never reach the jcode installer"
        );
        // The click is visible: the pill grows to show the running check.
        let check = vcx
            .debug_bounds("workspace-version-check")
            .expect("clicking shows the check in progress");
        let header = vcx.debug_bounds("workspace-version").unwrap();
        assert!(header.size.width > compact);
        assert!(check.right() <= header.right());
        // Its result stays visible once the check settles.
        updates::set(UpdateState::Idle);
        updates::set_release_status(ReleaseStatus::Current {
            latest: "1.0.0".into(),
        });
        draw(vcx);
        assert!(vcx.debug_bounds("workspace-version-check").is_some());
        assert_eq!(
            visible_feedback(),
            Some((
                format!(
                    "Up to date · v{}",
                    crate::update_entry::RELEASE_VERSION
                ),
                Tone::Good
            ))
        );
        updates::clear_test_actions();
        updates::set_release_status(ReleaseStatus::Source);
    }
}
