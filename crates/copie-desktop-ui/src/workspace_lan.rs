//! LAN access: the settings section and the gateway's lifecycle.
//!
//! A paired phone is another normal attachment on the local runtime, so this
//! module only owns three things: the switch and port, the QR a phone scans,
//! and the work the gateway hands back to the UI thread (removing sidebar
//! rows, which must also close any desktop panel showing them).
use super::*;
use copie_desktop_lan as lan;
use std::sync::{Arc, Mutex, OnceLock};

/// One listener serves the whole process: several windows share one machine and
/// would otherwise fight over the same port. Each window renders the shared
/// status and applies the shared work log.
static GATEWAY: Mutex<Option<(u16, lan::Server)>> = Mutex::new(None);
static EVENTS: OnceLock<Arc<Mutex<Vec<lan::UiRequest>>>> = OnceLock::new();

/// Bounded so a long-running session cannot grow the log without limit. A
/// window whose cursor falls behind simply re-applies idempotent work.
const MAX_EVENTS: usize = 256;

fn gateway_events() -> Arc<Mutex<Vec<lan::UiRequest>>> {
    Arc::clone(EVENTS.get_or_init(|| Arc::new(Mutex::new(Vec::new()))))
}

fn gateway() -> std::sync::MutexGuard<'static, Option<(u16, lan::Server)>> {
    GATEWAY.lock().unwrap_or_else(|error| error.into_inner())
}

fn gateway_port() -> Option<u16> {
    gateway().as_ref().map(|(port, _)| *port)
}

/// Release the port before this generation of the UI library is replaced.
///
/// The loader never unloads an old generation, so statics there are never
/// dropped: a listener left running would keep the port and answer phones with
/// a bridge whose work log nobody reads. A reload snapshot is the last moment
/// this generation is guaranteed to still be mapped and callable.
pub(super) fn stop_gateway_for_reload() {
    *gateway() = None;
}

fn gateway_status() -> Option<lan::Status> {
    gateway().as_ref().map(|(_, server)| server.status())
}

/// Run one command against the shared listener, if it is running.
fn with_gateway(work: impl FnOnce(&lan::Server)) {
    if let Some((_, server)) = gateway().as_ref() {
        work(server);
    }
}

/// How the gateway reads desktop state and reports work back.
///
/// Every method here runs on a gateway thread, so none of them touch GPUI:
/// configuration reads and writes are safe from anywhere, and a panel close is
/// queued for the UI thread instead of being attempted in place.
struct DesktopBridge;

impl lan::Desktop for DesktopBridge {
    fn hidden(&self) -> lan::HiddenRows {
        let hidden = crate::config::sidebar_hidden();
        lan::HiddenRows {
            sessions: hidden.sessions,
            projects: hidden.projects,
        }
    }

    fn devices(&self) -> Vec<lan::Device> {
        crate::config::lan().devices
    }

    fn save_devices(&self, devices: Vec<lan::Device>) {
        if let Err(error) = crate::config::set_lan_devices(&devices) {
            eprintln!("copie: could not save paired devices: {error}");
        }
    }

    fn request(&self, request: lan::UiRequest) {
        let events = gateway_events();
        let mut queued = events.lock().unwrap_or_else(|error| error.into_inner());
        if queued.len() >= MAX_EVENTS {
            queued.drain(..MAX_EVENTS / 2);
        }
        queued.push(request);
    }
}

/// One window's mirror of the shared gateway, plus its rendered code.
#[derive(Default)]
pub(super) struct State {
    status: Option<lan::Status>,
    /// Pairing code the cached QR image was drawn for.
    code: Option<String>,
    qr: Option<Arc<gpui::Image>>,
    error: Option<String>,
    port_input: Option<Entity<PromptInput>>,
    /// How many queued gateway events this window has already applied.
    cursor: usize,
    /// Sessions a phone removed that still have a desktop panel to close.
    close_panels: Vec<String>,
}

/// Tests and offline fixtures must never bind a real port, so the gateway is
/// inert there while its persistence and UI paths stay testable.
fn lan_supported() -> bool {
    !cfg!(any(test, feature = "test-support"))
}

impl Workspace {
    /// Start the gateway at launch when the user already turned it on.
    pub(super) fn start_lan(&mut self, cx: &mut Context<Self>) {
        if lan_supported() {
            self.apply_lan_settings(cx);
        }
    }

    /// Bring the shared listener in line with the persisted switch and port.
    pub(super) fn apply_lan_settings(&mut self, cx: &mut Context<Self>) {
        let config = crate::config::lan();
        if !config.enabled {
            // Assigning `None` drops the server, which stops its thread and
            // releases the port before any later bind.
            *gateway() = None;
            self.lan.status = None;
            self.lan.qr = None;
            self.lan.code = None;
            self.lan.error = None;
            cx.notify();
            return;
        }
        if !lan_supported() {
            return;
        }
        if gateway_port() == Some(config.port) {
            // Another window already serves this configuration.
            self.lan.status = gateway_status();
            self.lan.qr = None;
            self.refresh_lan_qr();
            return;
        }
        *gateway() = None;
        self.lan.status = None;
        self.lan.qr = None;
        self.lan.code = None;
        match lan::Server::start(config.port, Arc::new(DesktopBridge)) {
            Ok(server) => {
                self.lan.status = Some(server.status());
                *gateway() = Some((config.port, server));
                self.lan.error = None;
            }
            Err(error) => {
                self.lan.error = Some(crate::i18n::tr_fmt(
                    "Could not listen on port {}: {}",
                    &[&config.port.to_string(), &error.to_string()],
                ));
            }
        }
        self.refresh_lan_qr();
        cx.notify();
    }

    /// Periodic refresh: status, pairing code, and device list.
    pub(super) fn tick_lan(&mut self, cx: &mut Context<Self>) -> bool {
        let enabled = crate::config::lan().enabled;
        if !enabled {
            // Another window may have switched it off after this one rendered.
            if gateway_port().is_some() {
                self.apply_lan_settings(cx);
                return true;
            }
            if self.lan.status.is_none() && self.lan.qr.is_none() && self.lan.error.is_none() {
                return false;
            }
            self.lan.status = None;
            self.lan.qr = None;
            self.lan.code = None;
            self.lan.error = None;
            return true;
        }
        if gateway_port().is_none() && self.lan.error.is_none() {
            self.apply_lan_settings(cx);
            return true;
        }
        let mut changed = false;
        match gateway_status() {
            Some(status) if self.lan.status.as_ref() != Some(&status) => {
                self.lan.status = Some(status);
                changed = true;
            }
            None if self.lan.status.is_some() => {
                self.lan.status = None;
                changed = true;
            }
            _ => {}
        }
        if self.lan.error.is_some() && gateway_port().is_some() {
            self.lan.error = None;
            changed = true;
        }
        if self.refresh_lan_qr() {
            changed = true;
        }
        changed
    }

    /// Apply what the gateway could not do itself.
    ///
    /// Hiding a row needs no window, so it happens here and both surfaces agree
    /// immediately. Closing an open panel is deferred to the next render, which
    /// is the one place a `Window` is available without re-entering this entity.
    pub(super) fn apply_lan_requests(&mut self) -> bool {
        let requests: Vec<lan::UiRequest> = {
            let events = gateway_events();
            let queued = events.lock().unwrap_or_else(|error| error.into_inner());
            // The log is trimmed from the front when it fills, so a cursor past
            // its end re-reads the retained tail instead of skipping work.
            if self.lan.cursor > queued.len() {
                self.lan.cursor = 0;
            }
            if self.lan.cursor == queued.len() {
                return false;
            }
            let fresh = queued[self.lan.cursor..].to_vec();
            self.lan.cursor = queued.len();
            fresh
        };
        let mut changed = false;
        for request in requests {
            match request {
                lan::UiRequest::RemoveSessions(ids) => {
                    let mut hidden_changed = false;
                    for id in ids {
                        hidden_changed |= self.hidden_sessions.insert(id.clone());
                        self.lan.close_panels.push(id);
                    }
                    if hidden_changed {
                        self.persist_sidebar_hidden();
                    }
                    changed = true;
                }
                lan::UiRequest::RestoreSessions(ids) => {
                    let mut hidden_changed = false;
                    for id in &ids {
                        hidden_changed |= self.hidden_sessions.remove(id);
                    }
                    // A restored row must reappear in the sidebar that hid it,
                    // exactly as reopening one there does.
                    let restored: Vec<jcode_sdk::SessionInfo> = self
                        .sessions
                        .iter()
                        .filter(|session| ids.contains(&session.session_id))
                        .cloned()
                        .collect();
                    self.sidebar_closed_sessions
                        .extend(sidebar_past_seed(&restored, &HashSet::new()));
                    if hidden_changed {
                        self.persist_sidebar_hidden();
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    /// Close desktop panels for rows a phone removed.
    pub(super) fn drain_lan_window_actions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lan.close_panels.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.lan.close_panels);
        self.delete_sidebar_sessions(ids, window, cx);
    }

    /// Redraw the QR when the pairing code changed. Returns whether it did.
    fn refresh_lan_qr(&mut self) -> bool {
        let Some(status) = self.lan.status.as_ref() else {
            let changed = self.lan.qr.is_some() || self.lan.code.is_some();
            self.lan.qr = None;
            self.lan.code = None;
            return changed;
        };
        if self.lan.code.as_deref() == Some(status.pairing_code.as_str()) && self.lan.qr.is_some()
        {
            return false;
        }
        let Some(url) = status.pairing_url() else {
            self.lan.qr = None;
            self.lan.code = None;
            return true;
        };
        self.lan.qr = qr_image(&url);
        self.lan.code = Some(status.pairing_code.clone());
        true
    }

    fn set_lan_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let config = crate::config::lan();
        match crate::config::set_lan(enabled, config.port) {
            Ok(_) => {
                self.apply_lan_settings(cx);
                cx.notify();
            }
            Err(error) => {
                self.lan.error = Some(error);
                cx.notify();
            }
        }
    }

    fn set_lan_port(&mut self, port: u16, cx: &mut Context<Self>) {
        if !(lan::MIN_PORT..=lan::MAX_PORT).contains(&port) {
            self.lan.error = Some(
                crate::i18n::tr("Enter a port between 1024 and 65535").to_string(),
            );
            cx.notify();
            return;
        }
        let enabled = crate::config::lan().enabled;
        match crate::config::set_lan(enabled, port) {
            Ok(_) => {
                self.lan.port_input = None;
                self.lan.error = None;
                self.apply_lan_settings(cx);
                cx.notify();
            }
            Err(error) => {
                self.lan.error = Some(error);
                cx.notify();
            }
        }
    }

    fn create_lan_port_input(&self, cx: &mut Context<Self>) -> Entity<PromptInput> {
        let weak = cx.weak_entity();
        cx.new(|cx| {
            PromptInput::new(cx, "26743", move |text, _, _, app| {
                let port = text.trim().parse::<u16>().ok();
                let _ = weak.update(app, |this, cx| match port {
                    Some(port) => this.set_lan_port(port, cx),
                    None => {
                        this.lan.error =
                            Some(crate::i18n::tr("Enter a port between 1024 and 65535").to_string());
                        cx.notify();
                    }
                });
            })
        })
    }

    pub(super) fn render_lan_settings(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let config = crate::config::lan();
        let enabled = config.enabled;
        let mut section = div()
            .id("settings-lan")
            .debug_selector(|| "settings-lan".into())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(crate::i18n::tr("LAN access")),
            )
            .child(
                div().text_color(theme.TEXT_DIM).child(crate::i18n::tr(
                    "Open copie sessions from a phone on the same network. The phone sees the same conversations, and its messages run on this computer.",
                )),
            )
            .child(
                div()
                    .id("settings-lan-toggle")
                    .debug_selector(|| "settings-lan-toggle".into())
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .bg(theme.PANEL_BG)
                    .hover(|el| el.bg(theme.TOOL_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            let enabled = crate::config::lan().enabled;
                            this.set_lan_enabled(!enabled, cx);
                        }),
                    )
                    .child(crate::i18n::tr("Allow phones on this network"))
                    .child(
                        div()
                            .text_color(if enabled { theme.ACCENT } else { theme.TEXT_DIM })
                            .child(if enabled {
                                crate::i18n::tr("On")
                            } else {
                                crate::i18n::tr("Off")
                            }),
                    ),
            )
            .child(
                div().text_color(theme.TEXT_DIM).child(crate::i18n::tr(
                    "Only paired devices on your local network can connect. Every command runs on this computer, so enable this only on a network you trust.",
                )),
            );

        if let Some(error) = &self.lan.error {
            section = section.child(
                div()
                    .id("settings-lan-error")
                    .debug_selector(|| "settings-lan-error".into())
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .bg(theme.TOOL_BG)
                    .text_color(gpui::rgba(0xff8a8aff))
                    .child(error.clone()),
            );
        }

        if !enabled {
            return section.into_any_element();
        }

        let status = self.lan.status.as_ref();
        let address = status
            .and_then(|status| status.endpoints.first())
            .map(|endpoint| endpoint.url.trim_end_matches('/').to_string())
            .unwrap_or_default();
        section = section.child(
            div()
                .id("settings-lan-address")
                .debug_selector(|| "settings-lan-address".into())
                .px_4()
                .py_2()
                .rounded_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .bg(theme.PANEL_BG)
                .child(if address.is_empty() {
                    crate::i18n::tr("Not listening yet").to_owned()
                } else {
                    address.clone()
                })
                .when(!address.is_empty(), |el| {
                    let address = address.clone();
                    el.child(
                        div()
                            .id("settings-lan-copy")
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.ACCENT_DIM)
                            .text_color(theme.ACCENT)
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        address.clone(),
                                    ));
                                }),
                            )
                            .child(crate::i18n::tr("Copy")),
                    )
                }),
        );

        // Pairing: the QR is the primary path, the code is the fallback for a
        // camera that will not focus.
        let mut pairing = div().flex().flex_row().gap_3().items_start();
        if let Some(image) = &self.lan.qr {
            pairing = pairing.child(
                div()
                    .id("settings-lan-qr")
                    .debug_selector(|| "settings-lan-qr".into())
                    .flex_none()
                    .p_2()
                    .rounded_md()
                    .bg(gpui::rgba(0xffffffff))
                    .child(
                        gpui::img(crate::image_cache::source(image.clone()))
                            .w(px(156.0))
                            .h(px(156.0)),
                    ),
            );
        }
        let mut details = div().flex().flex_col().gap_1().flex_1().min_w_0();
        if let Some(status) = status {
            let expired = status.pairing_ttl_secs == 0;
            details = details
                .child(
                    div()
                        .text_size(px(22.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.TEXT)
                        .child(status.pairing_code.clone()),
                )
                .child(div().text_color(theme.TEXT_DIM).child(if expired {
                    crate::i18n::tr("Pairing code expired. Get a new one.").to_owned()
                } else {
                    crate::i18n::tr_fmt(
                        "Scan the code, or type this at {} · expires in {} min",
                        &[
                            &address,
                            &status.pairing_ttl_secs.div_ceil(60).to_string(),
                        ],
                    )
                }))
                .child(div().text_color(theme.TEXT_DIM).child(crate::i18n::tr_fmt(
                    "{} device(s) paired",
                    &[&status.devices.len().to_string()],
                )));
        }
        details = details.child(
            div()
                .id("settings-lan-new-code")
                .debug_selector(|| "settings-lan-new-code".into())
                .px_3()
                .py_1()
                .rounded_full()
                .cursor_pointer()
                .bg(theme.TOOL_BG)
                .hover(|el| el.bg(theme.HEADER_BG))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        with_gateway(lan::Server::refresh_code);
                        this.lan.code = None;
                        this.tick_lan(cx);
                        cx.notify();
                    }),
                )
                .child(crate::i18n::tr("New pairing code")),
        );
        section = section.child(pairing.child(details));

        // Port, with an inline editor instead of a second dialog.
        let mut port_row = div()
            .id("settings-lan-port")
            .debug_selector(|| "settings-lan-port".into())
            .px_4()
            .py_2()
            .rounded_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .bg(theme.PANEL_BG)
            .child(crate::i18n::tr_fmt("Port {}", &[&config.port.to_string()]));
        if self.lan.port_input.is_none() {
            port_row = port_row.child(
                div()
                    .id("settings-lan-port-edit")
                    .debug_selector(|| "settings-lan-port-edit".into())
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme.TOOL_BG)
                    .hover(|el| el.bg(theme.HEADER_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.lan.port_input = Some(this.create_lan_port_input(cx));
                            cx.notify();
                        }),
                    )
                    .child(crate::i18n::tr("Change")),
            );
        }
        section = section.child(port_row);
        if let Some(input) = &self.lan.port_input {
            section = section.child(
                div()
                    .id("settings-lan-port-input")
                    .debug_selector(|| "settings-lan-port-input".into())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(input.clone())
                    .child(div().text_color(theme.TEXT_DIM).child(crate::i18n::tr(
                        "Type a port between 1024 and 65535, then press Enter.",
                    ))),
            );
        }

        let devices = status.map(|status| status.devices.clone()).unwrap_or_default();
        if devices.is_empty() {
            section = section.child(
                div()
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr("No devices paired yet.")),
            );
        }
        for device in devices {
            let id = device.id.clone();
            section = section.child(
                div()
                    .id(gpui::ElementId::Name(format!("settings-lan-device-{id}").into()))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("settings-lan-device-{id}")
                    })
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .bg(theme.PANEL_BG)
                    .child(device.name.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(theme.TEXT_DIM)
                                    .child(paired_label(device.last_seen_ms)),
                            )
                            .child(
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("settings-lan-revoke-{id}").into(),
                                    ))
                                    .debug_selector({
                                        let id = id.clone();
                                        move || format!("settings-lan-revoke-{id}")
                                    })
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.TOOL_BG)
                                    .hover(|el| el.bg(theme.HEADER_BG))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            with_gateway(|server| server.revoke(&id));
                                            this.tick_lan(cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(crate::i18n::tr("Revoke")),
                            ),
                    ),
            );
        }

        section.into_any_element()
    }
}

/// Relative age of a device's last connection.
fn paired_label(last_seen_ms: u64) -> String {
    let now = copie_desktop_lan::now_ms();
    if last_seen_ms == 0 || last_seen_ms > now {
        return crate::i18n::tr("Never connected").to_owned();
    }
    let minutes = now.saturating_sub(last_seen_ms) / 60_000;
    let text = match minutes {
        0 => crate::i18n::tr("Active now").to_owned(),
        1..=59 => crate::i18n::tr_fmt("Last used {} min ago", &[&minutes.to_string()]),
        60..=1439 => {
            crate::i18n::tr_fmt("Last used {} h ago", &[&(minutes / 60).to_string()])
        }
        _ => crate::i18n::tr_fmt("Last used {} d ago", &[&(minutes / 1440).to_string()]),
    };
    text
}

/// Draw a pairing URL as a PNG image GPUI can paint.
///
/// The code is rebuilt only when the pairing code changes, so the settings
/// panel never re-encodes a QR on an ordinary repaint.
fn qr_image(url: &str) -> Option<Arc<gpui::Image>> {
    let matrix = lan::qr_matrix(url)?;
    const SCALE: u32 = 6;
    const QUIET: u32 = 2;
    let width = matrix.width() as u32;
    let side = (width + QUIET * 2) * SCALE;
    let mut pixels = image::RgbaImage::from_pixel(side, side, image::Rgba([255, 255, 255, 255]));
    for y in 0..matrix.width() {
        for x in 0..matrix.width() {
            if !matrix.dark(x, y) {
                continue;
            }
            let left = (x as u32 + QUIET) * SCALE;
            let top = (y as u32 + QUIET) * SCALE;
            for dy in 0..SCALE {
                for dx in 0..SCALE {
                    pixels.put_pixel(left + dx, top + dy, image::Rgba([17, 18, 20, 255]));
                }
            }
        }
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(pixels)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(crate::image_cache::encoded(gpui::ImageFormat::Png, png))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switch lives in one process-wide mirror, so LAN tests must not run
    /// concurrently with each other.
    static LAN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn open_at_lan_settings(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<Workspace>, &mut gpui::VisualTestContext) {
        // The event log is process-wide, so each test starts from empty.
        gateway_events()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        cx.add_window_view(|_, cx| {
            let _ = crate::config::set_lan(false, lan::DEFAULT_PORT);
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            workspace.sidebar_view = SidebarView::Settings;
            workspace.settings_open = true;
            workspace.settings_section = SettingsSection::RemoteAccess;
            workspace
        })
    }

    #[gpui::test]
    fn the_lan_section_shows_a_switch_and_expands_only_when_enabled(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = LAN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (workspace, vcx) = open_at_lan_settings(cx);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-lan-toggle").is_some());
        // Off by default: no address, no pairing code, no port row.
        assert!(vcx.debug_bounds("settings-lan-address").is_none());
        assert!(vcx.debug_bounds("settings-lan-port").is_none());
        assert!(!crate::config::lan().enabled);

        let toggle = vcx.debug_bounds("settings-lan-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(crate::config::lan().enabled, "the switch persists its choice");
        assert!(vcx.debug_bounds("settings-lan-address").is_some());
        assert!(vcx.debug_bounds("settings-lan-port").is_some());
        assert!(vcx.debug_bounds("settings-lan-new-code").is_some());

        let toggle = vcx.debug_bounds("settings-lan-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(!crate::config::lan().enabled);
        assert!(vcx.debug_bounds("settings-lan-address").is_none());
        let _ = workspace;
    }

    /// The enabled layout is deterministic without binding a port: the gateway
    /// state is what the panel renders, and a test can stand it in directly.
    #[gpui::test]
    fn an_enabled_gateway_renders_its_address_qr_and_device_rows(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = LAN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (workspace, vcx) = open_at_lan_settings(cx);
        vcx.run_until_parked();
        workspace.update(vcx, |workspace, cx| {
            let _ = crate::config::set_lan(true, lan::DEFAULT_PORT);
            workspace.lan.status = Some(lan::Status {
                port: lan::DEFAULT_PORT,
                endpoints: vec![lan::Endpoint {
                    host: "192.168.1.23".into(),
                    port: lan::DEFAULT_PORT,
                    url: "http://192.168.1.23:26743/".into(),
                }],
                pairing_code: "K7M2Q9".into(),
                pairing_ttl_secs: 240,
                clients: 1,
                devices: vec![lan::Device {
                    id: "d1".into(),
                    name: "Ada's iPhone".into(),
                    token_hash: "00".repeat(32),
                    created_ms: 1,
                    last_seen_ms: copie_desktop_lan::now_ms(),
                }],
                last_error: None,
            });
            assert!(workspace.refresh_lan_qr());
            cx.notify();
        });
        vcx.run_until_parked();
        for selector in [
            "settings-lan-address",
            "settings-lan-qr",
            "settings-lan-new-code",
            "settings-lan-port",
            "settings-lan-port-edit",
            "settings-lan-device-d1",
            "settings-lan-revoke-d1",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector} must render");
        }
        // The QR is drawn square and large enough for a phone camera.
        let qr = vcx.debug_bounds("settings-lan-qr").unwrap();
        assert!((qr.size.width - qr.size.height).abs() < px(1.0));
        assert!(qr.size.width >= px(140.0), "{}", qr.size.width);
        workspace.update(vcx, |_, _| {
            let _ = crate::config::set_lan(false, lan::DEFAULT_PORT);
        });
    }

    #[gpui::test]
    fn a_phone_removal_hides_the_row_and_queues_its_panel_to_close(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = LAN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (workspace, vcx) = open_at_lan_settings(cx);
        vcx.run_until_parked();
        workspace.update(vcx, |workspace, _| {
            lan::Desktop::request(
                &DesktopBridge,
                lan::UiRequest::RemoveSessions(vec!["phone-removed".into()]),
            );
            assert!(workspace.apply_lan_requests());
            // The sidebar and the phone share one hidden set.
            assert!(workspace.hidden_sessions.contains("phone-removed"));
            // Closing a desktop panel needs a window, which render supplies.
            assert_eq!(workspace.lan.close_panels, vec!["phone-removed".to_string()]);
            // The queue drains once, never twice.
            assert!(!workspace.apply_lan_requests());
        });
        workspace.update(vcx, |workspace, _| {
            lan::Desktop::request(
                &DesktopBridge,
                lan::UiRequest::RestoreSessions(vec!["phone-removed".into()]),
            );
            assert!(workspace.apply_lan_requests());
            assert!(!workspace.hidden_sessions.contains("phone-removed"));
        });
    }

    #[test]
    fn a_pairing_url_draws_to_a_png_the_cache_can_decode() {
        let image = qr_image("http://192.168.1.23:26743/#pair=K7M2Q9").unwrap();
        assert_eq!(image.format, gpui::ImageFormat::Png);
        assert!(image.bytes.starts_with(b"\x89PNG"));
        assert_ne!(image.id, 0);
    }

    #[test]
    fn device_ages_read_as_words() {
        let now = copie_desktop_lan::now_ms();
        assert_eq!(paired_label(0), "Never connected");
        assert_eq!(paired_label(now), "Active now");
        assert!(paired_label(now.saturating_sub(90 * 60_000)).contains("1 h"));
    }
}
