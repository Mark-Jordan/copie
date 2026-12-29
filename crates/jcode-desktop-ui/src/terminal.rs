//! Embedded terminal: the host owns the PTY, Handterm owns emulation, and GPUI owns presentation.

use crate::{image_cache::ImageIds, theme::Theme};
use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    Focusable, KeyBinding, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PinchEvent, Pixels, Point, Render, RenderImage, ScrollWheelEvent, SharedString,
    TouchPhase, UTF16Selection, Window, actions, canvas, div, prelude::*, px,
};
use handterm_common::{
    control_strings::OscEvent,
    grid::Selection,
    terminal::{MouseMode, Terminal},
};
use jcode_desktop_api::HostHandle;
use std::{
    collections::HashMap,
    ops::Range,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "terminal_keys.rs"]
mod keys;
#[path = "terminal_paint.rs"]
mod paint;
#[path = "terminal_chrome.rs"]
mod chrome;
#[path = "terminal_completion.rs"]
mod completion;
#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;

const ROWS: u16 = 40;
const COLS: u16 = 120;
const FONT_SIZE: f32 = 13.0;
const LINE_HEIGHT: f32 = 19.0;
/// Pinch scale change that produces one Ctrl+wheel notch (Jcode zooms 10%).
const PINCH_STEP: f32 = 0.1;
const PADDING: f32 = 12.0;
const GLASS_INSET: f32 = 6.0;
const HEADER_HEIGHT: f32 = 30.0;
const CANVAS_TOP: f32 = 8.0;
const COMPLETION_WIDTH: f32 = 280.0;
const COMPLETION_ROWS: usize = 8;
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);
const TERMINAL_FONT_CANDIDATES: &[&str] = &[
    "JetBrainsMono Nerd Font",
    "JetBrains Mono",
    "Cascadia Mono",
    "Cascadia Code",
    "Fira Code",
    "SF Mono",
    "Menlo",
    "Consolas",
    "DejaVu Sans Mono",
    "Liberation Mono",
];
// Keep one busy PTY from starving the UI thread. A later tick drains the rest.
const POLL_BUDGET: usize = 256 * 1024;

struct CompletionState {
    prefix: String,
    candidates: Vec<completion::Candidate>,
    index: usize,
    /// Text currently written to the shell for this completion cycle.
    inserted: String,
}

fn color_channels(color: gpui::Rgba) -> [u8; 3] {
    [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8)
}

/// Pick an installed, legible coding font once. Users who chose a monospace
/// font in Settings keep that explicit choice.
fn pick_terminal_font(window: &Window, theme: &Theme) -> SharedString {
    if crate::config::get().appearance.mono_font.is_some() {
        return theme.FONT_MONO.into();
    }
    let names = window.text_system().all_font_names();
    for preferred in TERMINAL_FONT_CANDIDATES {
        if let Some(found) = names
            .iter()
            .find(|name| name.eq_ignore_ascii_case(preferred))
        {
            return found.clone().into();
        }
    }
    theme.FONT_MONO.into()
}

fn sync_terminal_colors(terminal: &mut Terminal, theme: &Theme, focused: bool) {
    // OSC 10/11 must describe the colors we actually paint, not Handterm's
    // standalone white-on-black defaults. Apps such as Jcode query these to
    // choose a readable palette.
    terminal.set_default_colors(
        color_channels(theme.TEXT),
        color_channels(theme.panel_background(focused)),
    );
}

actions!(terminal, [Copy, Paste]);

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", Copy, Some("Terminal")),
        KeyBinding::new("ctrl-shift-v", Paste, Some("Terminal")),
        KeyBinding::new("shift-insert", Paste, Some("Terminal")),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, Some("Terminal")),
        KeyBinding::new("cmd-v", Paste, Some("Terminal")),
    ]);
}

struct CachedImage {
    fingerprint: u64,
    image: Arc<RenderImage>,
}

pub struct TerminalPanel {
    focus: FocusHandle,
    surface_focused: bool,
    terminal: Terminal,
    host: HostHandle,
    resource_id: Option<u64>,
    engine_replies: bool,
    output_cursor: u64,
    ime_key_text: Option<(String, std::time::Instant)>,
    status: String,
    exited: bool,
    bounds: Bounds<Pixels>,
    cell_width: Pixels,
    selecting: bool,
    pointer_down: bool,
    wheel_remainder: f32,
    pinch_remainder: f32,
    pinch_active: bool,
    image_ids: ImageIds,
    images: HashMap<u32, CachedImage>,
    image_generation: Option<u64>,
    cwd: Option<PathBuf>,
    git: Option<chrome::GitInfo>,
    last_git_probe: Option<Instant>,
    line_input: String,
    completion: Option<CompletionState>,
    terminal_font: Option<SharedString>,
    cursor_blink_visible: bool,
    blink_run: u64,
    blink_task: Option<gpui::Task<()>>,
    _poll: gpui::Task<()>,
    _focus_subscriptions: Vec<gpui::Subscription>,
}

impl TerminalPanel {
    pub fn new(
        working_dir: Option<String>,
        requested_id: Option<u64>,
        replay_until: Option<u64>,
        host: HostHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        // Probe before spawning: protocol replies belong to exactly one layer.
        let engine_replies = host.terminal_engine_replies();
        let resource_id = host.terminal_create(requested_id, working_dir.as_deref());
        let status = match (resource_id, requested_id) {
            (Some(_), _) => String::new(),
            (None, Some(_)) => {
                crate::i18n::tr("terminal session is no longer available").into()
            }
            _ => crate::i18n::tr("terminal unavailable").into(),
        };
        let cwd = working_dir
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok());
        let git = cwd.as_deref().and_then(chrome::probe_git);
        let poll = cx.spawn(async move |this, cx| {
            let Some(id) = resource_id else { return };
            let mut cursor = 0;
            let mut replaying = requested_id.is_some();
            let mut buffer = vec![0; 32 * 1024];
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let mut output = Vec::new();
                let mut closed = false;
                let mut gap = false;
                let mut output_start = cursor;
                let mut drained = false;
                while output.len() < POLL_BUDGET {
                    let read = host.terminal_read(id, cursor, &mut buffer);
                    if output.is_empty() {
                        output_start = cursor.max(read.available_from);
                    }
                    gap |= cursor < read.available_from;
                    cursor = read.next_cursor;
                    closed |= read.closed != 0;
                    output.extend_from_slice(&buffer[..read.copied]);
                    if read.copied < buffer.len() {
                        drained = true;
                        break;
                    }
                }
                if output.is_empty() && !closed {
                    replaying = false;
                    continue;
                }
                if this
                    .update(cx, |this, cx| {
                        if gap {
                            this.terminal = Terminal::new_with_scrollback(
                                this.terminal.cols,
                                this.terminal.rows,
                                crate::config::get().terminal.scrollback_lines,
                            );
                            this.image_generation = None;
                        }
                        if let Some(replay_until) = replay_until {
                            let historical = replay_until
                                .saturating_sub(output_start)
                                .min(output.len() as u64)
                                as usize;
                            this.process_output(&output[..historical], false);
                            this.process_output(&output[historical..], true);
                        } else {
                            // Older snapshots have no consumed cursor. Conservatively
                            // suppress the initial replay, then reply to new output.
                            this.process_output(&output, !replaying);
                        }
                        this.output_cursor = cursor;
                        this.exited |= closed && drained;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                if drained {
                    replaying = false;
                }
                if closed && drained {
                    break;
                }
            }
        });
        cx.on_release(|this, cx| {
            let images = std::mem::take(&mut this.images);
            cx.defer(move |cx| {
                for cached in images.into_values() {
                    cx.drop_image(cached.image, None);
                }
            });
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            surface_focused: false,
            terminal: Terminal::new_with_scrollback(
                COLS,
                ROWS,
                crate::config::get().terminal.scrollback_lines,
            ),
            host,
            resource_id,
            engine_replies,
            output_cursor: 0,
            ime_key_text: None,
            status,
            exited: false,
            bounds: Bounds::default(),
            cell_width: px(8.0),
            selecting: false,
            pointer_down: false,
            wheel_remainder: 0.0,
            pinch_remainder: 0.0,
            pinch_active: false,
            image_ids: ImageIds::get(cx),
            images: HashMap::new(),
            image_generation: None,
            cwd,
            git,
            last_git_probe: Some(Instant::now()),
            line_input: String::new(),
            completion: None,
            terminal_font: None,
            cursor_blink_visible: true,
            blink_run: 0,
            blink_task: None,
            _poll: poll,
            _focus_subscriptions: Vec::new(),
        }
    }

    fn process_output(&mut self, output: &[u8], reply: bool) {
        // Sync before parsing queries, including the first output after creation,
        // replay/reset, and a Desktop theme change.
        sync_terminal_colors(&mut self.terminal, Theme::global(), self.surface_focused);
        self.terminal.process(output);
        if let Some(responses) = self.terminal.drain_responses() {
            if reply {
                if self.engine_replies {
                    self.send(&responses);
                } else {
                    // ABI-compatible live upgrade from the old host, which still
                    // answers a small set of Fish probes. Keep DSR and image ACKs.
                    self.send(&keys::without_legacy_host_replies(&responses));
                }
            }
        }
        // These are notifications, not another history buffer. Images are already
        // decoded by the engine. Do not retain raw APC uploads or honor remote
        // clipboard writes without an explicit user gesture.
        self.terminal.drain_control_strings();
        for event in self.terminal.drain_osc() {
            if let OscEvent::Raw(raw) = event
                && let Some(directory) = chrome::parse_osc7(&raw)
            {
                self.set_working_directory(directory);
            }
        }
        self.terminal.drain_dcs();
        self.terminal.drain_sixel();
        self.terminal.drain_apc();
        self.terminal.take_osc52_clipboard();
        self.terminal.take_title();
        self.terminal.take_bell();
        if self
            .last_git_probe
            .is_none_or(|probe| probe.elapsed() >= Duration::from_millis(700))
        {
            self.refresh_git();
        }
    }

    fn set_working_directory(&mut self, directory: PathBuf) {
        let directory = if cfg!(windows) {
            directory
        } else {
            std::fs::canonicalize(&directory).unwrap_or(directory)
        };
        if self.cwd.as_deref() == Some(directory.as_path()) {
            return;
        }
        self.cwd = Some(directory);
        self.completion = None;
        self.refresh_git();
    }

    fn refresh_git(&mut self) {
        self.last_git_probe = Some(Instant::now());
        self.git = self.cwd.as_deref().and_then(chrome::probe_git);
    }

    pub fn resource_id(&self) -> Option<u64> {
        self.resource_id
    }

    pub(crate) fn output_cursor(&self) -> u64 {
        self.output_cursor
    }

    fn send(&self, bytes: &[u8]) {
        if !bytes.is_empty() && !self.exited {
            if let Some(id) = self.resource_id {
                let _ = self.host.terminal_write(id, bytes);
            }
        }
    }

    fn send_text(&mut self, text: &str) {
        if let Some((sent, at)) = self.ime_key_text.take() {
            if sent == text && at.elapsed() < Duration::from_millis(100) {
                return;
            }
        }
        self.terminal.grid.scroll_offset = 0;
        self.terminal.grid.selection = None;
        self.send(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.terminal.grid.get_selection_text();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.terminal.grid.scroll_offset = 0;
            self.terminal.grid.selection = None;
            self.completion = None;
            self.track_line_text(&text);
            self.reset_cursor_blink(cx);
            self.send(&keys::paste_bytes(
                &text,
                self.terminal.bracketed_paste_mode(),
            ));
            cx.notify();
        }
    }

    fn track_line_text(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\r' || ch == '\n' {
                self.line_input.clear();
            } else if !ch.is_control() {
                self.line_input.push(ch);
            }
        }
    }

    fn track_line_key(&mut self, event: &KeyDownEvent) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        match key {
            "enter" => {
                let line = std::mem::take(&mut self.line_input);
                self.completion = None;
                self.apply_cd_command(&line);
            }
            "backspace" => {
                if modifiers.control || modifiers.alt {
                    self.line_input.clear();
                } else {
                    self.line_input.pop();
                }
                self.completion = None;
            }
            "escape" => {
                self.line_input.clear();
                self.completion = None;
            }
            "up" | "down" => {
                self.line_input.clear();
                self.completion = None;
            }
            "c" if modifiers.control => {
                self.line_input.clear();
                self.completion = None;
            }
            "u" if modifiers.control => self.line_input.clear(),
            "w" if modifiers.control => {
                let trimmed_len = self.line_input.trim_end().len();
                let trimmed = &self.line_input[..trimmed_len];
                if let Some(index) = trimmed.rfind(char::is_whitespace) {
                    self.line_input.truncate(index);
                } else {
                    self.line_input.clear();
                }
            }
            "left" | "right" | "home" | "end" => self.completion = None,
            _ => {}
        }
    }

    fn apply_cd_command(&mut self, line: &str) {
        let trimmed = line.trim();
        let (command, rest) = trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, ""));
        if !matches!(
            command.to_ascii_lowercase().as_str(),
            "cd" | "pushd" | "chdir" | "set-location" | "sl"
        ) {
            return;
        }
        let mut target = rest.trim();
        if target.is_empty() {
            let Some(home) = crate::platform_dirs::home_dir() else {
                return;
            };
            self.set_working_directory(home);
            return;
        }
        if target == "-" {
            return;
        }
        if let Some(stripped) = target.strip_prefix("/d ") {
            target = stripped.trim();
        }
        let target = target
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                target
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            })
            .unwrap_or(target);
        let path = if let Some(home) = crate::platform_dirs::home_dir()
            && (target == "~" || target.starts_with("~/") || target.starts_with("~\\"))
        {
            let rest = target.trim_start_matches('~').trim_start_matches(['/', '\\']);
            if rest.is_empty() { home } else { home.join(rest) }
        } else {
            let path = PathBuf::from(target);
            if path.is_absolute() {
                path
            } else {
                let Some(cwd) = self.cwd.clone() else {
                    return;
                };
                cwd.join(path)
            }
        };
        if path.is_dir() {
            self.set_working_directory(path);
        }
    }

    fn completion_available(&self) -> bool {
        !self.exited
            && !self.terminal.in_alt_screen()
            && self.terminal.mouse_mode == MouseMode::Off
            && self.terminal.grid.scroll_offset == 0
    }

    /// Intercept keys while the completion popup is active. Returns `true` when
    /// the key was consumed.
    fn handle_completion_key(&mut self, event: &KeyDownEvent) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "tab" && !modifiers.control && !modifiers.alt && !modifiers.platform {
            if !self.completion_available() {
                return false;
            }
            if self.completion.is_some() {
                self.cycle_completion(if modifiers.shift { -1 } else { 1 });
                return true;
            }
            return self.start_completion();
        }
        if self.completion.is_none() {
            return false;
        }
        match key {
            "up" => {
                self.cycle_completion(-1);
                true
            }
            "down" => {
                self.cycle_completion(1);
                true
            }
            "escape" => {
                self.completion = None;
                true
            }
            "enter" | "backspace" | "c" => {
                self.completion = None;
                false
            }
            _ => {
                self.completion = None;
                false
            }
        }
    }

    fn start_completion(&mut self) -> bool {
        let Some(suggestions) =
            completion::suggest(&self.line_input, self.cwd.as_deref())
        else {
            return false;
        };
        self.completion = Some(CompletionState {
            prefix: suggestions.prefix,
            candidates: suggestions.candidates,
            index: 0,
            inserted: suggestions.token,
        });
        self.apply_completion();
        true
    }

    fn cycle_completion(&mut self, step: i32) {
        let Some(state) = self.completion.as_mut() else {
            return;
        };
        let len = state.candidates.len() as i32;
        if len == 0 {
            return;
        }
        state.index = (state.index as i32 + step).rem_euclid(len) as usize;
        self.apply_completion();
    }

    fn apply_completion(&mut self) {
        let Some(state) = self.completion.as_ref() else {
            return;
        };
        let Some(candidate) = state.candidates.get(state.index) else {
            return;
        };
        let erase = state.inserted.chars().count();
        let prefix = state.prefix.clone();
        let inserted = candidate.insert.clone();
        if let Some(state) = self.completion.as_mut() {
            state.inserted = inserted.clone();
        }
        self.line_input = format!("{prefix}{inserted}");
        let mut bytes = Vec::with_capacity(erase + inserted.len());
        bytes.extend(std::iter::repeat_n(0x7f, erase));
        bytes.extend_from_slice(inserted.as_bytes());
        self.send(&bytes);
    }

    fn accept_completion_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.completion.as_mut() else {
            return;
        };
        if index >= state.candidates.len() {
            return;
        }
        state.index = index;
        self.apply_completion();
        self.completion = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_blink_visible = true;
        self.blink_run = self.blink_run.wrapping_add(1);
        self.blink_task = None;
        cx.notify();
    }

    fn sync_cursor_blink(&mut self, focused: bool, cx: &mut Context<Self>) {
        if focused && self.blink_task.is_none() {
            self.blink_run = self.blink_run.wrapping_add(1);
            let run = self.blink_run;
            self.cursor_blink_visible = true;
            self.blink_task = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(CURSOR_BLINK_INTERVAL)
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.blink_run != run {
                            return false;
                        }
                        this.cursor_blink_visible = !this.cursor_blink_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }));
        } else if !focused && self.blink_task.is_some() {
            self.blink_task = None;
            self.blink_run = self.blink_run.wrapping_add(1);
            self.cursor_blink_visible = true;
        }
    }

    fn resize(&mut self, bounds: Bounds<Pixels>, cell_width: Pixels, cx: &mut Context<Self>) {
        self.bounds = bounds;
        self.cell_width = cell_width.max(px(1.));
        let cols = ((bounds.size.width / self.cell_width).floor() as u16).clamp(1, 1000);
        let rows = ((bounds.size.height / px(LINE_HEIGHT)).floor() as u16).clamp(1, 1000);
        if (cols, rows) != (self.terminal.cols, self.terminal.rows) {
            self.terminal.resize(cols, rows);
            self.terminal.grid.selection = None;
            if let Some(id) = self.resource_id {
                let _ = self.host.terminal_resize(id, rows, cols);
            }
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_key_text = None;
        self.reset_cursor_blink(cx);
        if self.handle_completion_key(event) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        self.track_line_key(event);
        if let Some(bytes) = keys::key_bytes(&event.keystroke, &self.terminal, false, event.is_held)
        {
            self.terminal.grid.scroll_offset = 0;
            self.terminal.grid.selection = None;
            self.ime_key_text = event
                .keystroke
                .key_char
                .clone()
                .map(|text| (text, std::time::Instant::now()));
            self.send(&bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(bytes) = keys::key_bytes(&event.keystroke, &self.terminal, true, false) {
            self.send(&bytes);
        }
    }

    fn cell_at_point(&self, position: Point<Pixels>) -> (usize, usize) {
        let col = ((position.x - self.bounds.origin.x) / self.cell_width)
            .floor()
            .max(0.) as usize;
        let row = ((position.y - self.bounds.origin.y) / px(LINE_HEIGHT))
            .floor()
            .max(0.) as usize;
        (
            col.min(self.terminal.cols as usize - 1),
            row.min(self.terminal.rows as usize - 1),
        )
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        self.pointer_down = true;
        let (col, row) = self.cell_at_point(event.position);
        if !event.modifiers.shift && self.terminal.mouse_mode != MouseMode::Off {
            if let Some(bytes) = self.terminal.encode_mouse(
                keys::mouse_button(event.button, event.modifiers),
                col,
                row,
                true,
            ) {
                self.send(&bytes);
            }
        } else if event.button == MouseButton::Left {
            self.selecting = true;
            self.terminal.grid.selection = Some(Selection {
                start_col: col,
                start_row: row,
                end_col: col,
                end_row: row,
            });
            cx.notify();
        }
        // Stop propagation so the workspace's surface mouse-down handler does
        // not overwrite keyboard focus with the workspace handle. Pane
        // activation already happens during the workspace's capture phase.
        cx.stop_propagation();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_mouse_up(event, true, cx);
    }

    /// Mouse-up outside the terminal arrives in the capture phase for every
    /// click in the window. Only finish a press that started in the terminal,
    /// and never stop propagation: unrelated controls, such as the tab close
    /// pill, must still receive their click.
    fn mouse_up_out(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.pointer_down {
            return;
        }
        self.finish_mouse_up(event, false, cx);
    }

    fn finish_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        stop_propagation: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting && !event.modifiers.shift && self.terminal.mouse_mode != MouseMode::Off {
            let (col, row) = self.cell_at_point(event.position);
            if let Some(bytes) = self.terminal.encode_mouse(
                keys::mouse_button(event.button, event.modifiers),
                col,
                row,
                false,
            ) {
                self.send(&bytes);
            }
        }
        self.pointer_down = false;
        self.selecting = false;
        if stop_propagation {
            cx.stop_propagation();
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (col, row) = self.cell_at_point(event.position);
        if self.selecting {
            if !event.dragging() {
                self.selecting = false;
                return;
            }
            if let Some(sel) = &mut self.terminal.grid.selection {
                sel.end_col = col;
                sel.end_row = row;
            }
            cx.notify();
        } else if !event.modifiers.shift
            && (self.terminal.mouse_mode == MouseMode::AnyEvent
                || (self.terminal.mouse_mode == MouseMode::ButtonEvent
                    && event.pressed_button.is_some()))
        {
            let button = event
                .pressed_button
                .map(|b| keys::mouse_button(b, event.modifiers))
                .unwrap_or(3 | keys::mouse_modifiers(event.modifiers))
                | 32;
            if let Some(bytes) = self.terminal.encode_mouse(button, col, row, true) {
                self.send(&bytes);
            }
        }
    }

    /// Terminal protocols have no pinch event, so a trackpad pinch is reported
    /// as Ctrl+wheel, the de facto zoom gesture TUIs such as Jcode already
    /// handle. Each `PINCH_STEP` of scale change emits one wheel notch.
    fn pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.phase {
            TouchPhase::Started => {
                self.pinch_active = true;
                self.pinch_remainder = 0.0;
            }
            TouchPhase::Ended | TouchPhase::Cancelled => self.pinch_active = false,
            TouchPhase::Moved => {}
        }
        if !event.delta.is_finite() {
            return;
        }
        let bytes = self.pinch_reports(event.delta, event.position);
        if self.terminal.mouse_mode == MouseMode::Off {
            return;
        }
        self.send(&bytes);
        window.prevent_default();
        cx.stop_propagation();
    }

    fn pinch_reports(&mut self, delta: f32, position: Point<Pixels>) -> Vec<u8> {
        if self.terminal.mouse_mode == MouseMode::Off {
            return Vec::new();
        }
        self.pinch_remainder += delta / PINCH_STEP;
        let notches = self.pinch_remainder.trunc() as i32;
        self.pinch_remainder -= notches as f32;
        let (col, row) = self.cell_at_point(position);
        let mut bytes = Vec::new();
        for _ in 0..notches.unsigned_abs().min(20) {
            // Wheel up (64) zooms in, wheel down (65) zooms out. 16 is Ctrl.
            let button = if notches > 0 { 64 } else { 65 } | 16;
            if let Some(report) = self.terminal.encode_mouse(button, col, row, true) {
                bytes.extend_from_slice(&report);
            }
        }
        bytes
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.pinch_active {
            // Linux forwards a pinch's translation as precise scroll. Do not
            // let it scroll the app underneath the zoom gesture.
            cx.stop_propagation();
            return;
        }
        let delta = event.delta.pixel_delta(px(LINE_HEIGHT)).y / px(LINE_HEIGHT);
        self.wheel_remainder += delta;
        let lines = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= lines as f32;
        let (col, row) = self.cell_at_point(event.position);
        if !event.modifiers.shift && self.terminal.mouse_mode != MouseMode::Off {
            for _ in 0..lines.unsigned_abs().min(100) {
                if let Some(bytes) = self.terminal.encode_mouse(
                    (if lines > 0 { 64 } else { 65 }) | keys::mouse_modifiers(event.modifiers),
                    col,
                    row,
                    true,
                ) {
                    self.send(&bytes);
                }
            }
        } else if self.terminal.in_alt_screen() {
            if self.terminal.alternate_scroll_mode() {
                for _ in 0..lines.unsigned_abs().min(100) {
                    let prefix = if self.terminal.application_cursor_keys {
                        "\x1bO"
                    } else {
                        "\x1b["
                    };
                    self.send(format!("{prefix}{}", if lines > 0 { 'A' } else { 'B' }).as_bytes());
                }
            }
        } else {
            let grid = &mut self.terminal.grid;
            grid.scroll_offset = (grid.scroll_offset as i64 + i64::from(lines))
                .clamp(0, grid.scrollback_len() as i64) as usize;
            grid.selection = None;
            cx.notify();
        }
        cx.stop_propagation();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.focus, cx);
    }

    pub(crate) fn surface_focused(&self) -> bool {
        self.surface_focused
    }

    pub(crate) fn set_surface_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.surface_focused != focused {
            self.surface_focused = focused;
            sync_terminal_colors(&mut self.terminal, Theme::global(), focused);
            cx.notify();
        }
    }

    pub(crate) fn debug_snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "resource_id": self.resource_id, "rows": self.terminal.rows, "cols": self.terminal.cols,
            "contents": self.terminal.grid.get_text(0, self.terminal.rows as usize),
            "cursor": self.terminal.grid.cursor_pos(), "image_count": self.terminal.kitty_images().len(),
            "placements": self.terminal.kitty_placements().len(),
            "scrollback_offset": self.terminal.grid.scroll_offset,
            "scrollback_lines": self.terminal.grid.scrollback_len(),
            "selection": self.terminal.grid.get_selection_text(), "exited": self.exited,
        })
    }

    #[cfg(test)]
    pub fn screen_contents(&self) -> String {
        self.terminal.grid.get_text(0, self.terminal.rows as usize)
    }

    fn render_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::global();
        let path = self
            .cwd
            .as_deref()
            .map(chrome::display_path)
            .unwrap_or_default();
        let branch = self.git.as_ref().map(|git| git.branch.clone());
        div()
            .debug_selector(|| "terminal-header".into())
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme.TEXT.opacity(0.06))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus(window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                gpui::svg()
                    .data(
                        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3 7V5a1 1 0 0 1 1-1h5l2 3h9a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V7Zm0 3h18" fill="none" stroke="black" stroke-width="1.6" stroke-linejoin="round"/></svg>"#
                    )
                    .size(px(11.0))
                    .flex_none()
                    .text_color(theme.TEXT_DIM),
            )
            .child(
                div()
                    .debug_selector(|| "terminal-cwd".into())
                    .min_w_0()
                    .flex_shrink(1.0)
                    .truncate()
                    .text_size(px(11.0))
                    .font_family(theme.FONT_MONO)
                    .text_color(theme.TEXT_DIM)
                    .child(path),
            )
            .children(branch.map(|branch| {
                div()
                    .debug_selector(|| "terminal-git-branch".into())
                    .flex_none()
                    .h(px(20.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_full()
                    .bg(theme.ACCENT.opacity(0.12))
                    .text_color(theme.ACCENT)
                    .text_size(px(10.0))
                    .font_family(theme.FONT_MONO)
                    .child(
                        gpui::svg()
                            .data(
                                br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="black" stroke-width="1.8"><circle cx="6" cy="5" r="2.5"/><circle cx="18" cy="5" r="2.5"/><circle cx="6" cy="19" r="2.5"/><path d="M6 7.5v9M18 7.5c0 6-12 2-12 8"/></g></svg>"#
                            )
                            .size(px(10.0))
                            .flex_none()
                            .text_color(theme.ACCENT),
                    )
                    .child(div().min_w_0().truncate().child(branch))
            }))
            .child(div().flex_1())
            .into_any_element()
    }

    fn render_completion(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.completion.as_ref()?;
        if state.candidates.is_empty() {
            return None;
        }
        let theme = Theme::global();
        let total = state.candidates.len();
        let start = state
            .index
            .saturating_sub(COMPLETION_ROWS / 2)
            .min(total.saturating_sub(COMPLETION_ROWS));
        let end = (start + COMPLETION_ROWS).min(total);
        let cursor = self.terminal.grid.cursor_pos();
        let wrapper_width = self.bounds.size.width + px(PADDING * 2.0);
        let wrapper_height = self.bounds.size.height + px(CANVAS_TOP + PADDING);
        let max_left = (wrapper_width - px(COMPLETION_WIDTH) - px(PADDING)).max(px(PADDING));
        let left = (px(PADDING) + self.cell_width * cursor.0).min(max_left);
        let popup_height = px((end - start) as f32 * 26.0 + 10.0);
        let max_top = (wrapper_height - popup_height - px(6.0)).max(px(CANVAS_TOP));
        let top = (px(CANVAS_TOP)
            + px(LINE_HEIGHT) * (cursor.1 as f32 + 1.0)
            + px(5.0))
            .min(max_top);
        Some(
            div()
                .id("terminal-completion")
                .debug_selector(|| "terminal-completion".into())
                .absolute()
                .left(left)
                .top(top)
                .w(px(COMPLETION_WIDTH))
                .p_1()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.TEXT.opacity(0.14))
                .bg(gpui::linear_gradient(
                    160.,
                    gpui::linear_color_stop(theme.PANEL_BG, 0.0),
                    gpui::linear_color_stop(theme.BG.blend(theme.ACCENT.opacity(0.04)), 1.0),
                ))
                .shadow_lg()
                .overflow_hidden()
                .children((start..end).map(|index| {
                    let candidate = &state.candidates[index];
                    let selected = index == state.index;
                    div()
                        .id(("terminal-completion-row", index))
                        .debug_selector(move || format!("terminal-completion-{index}"))
                        .h(px(25.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_full()
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .font_family(theme.FONT_MONO)
                        .text_color(if selected { theme.TEXT } else { theme.TEXT_DIM })
                        .when(selected, |el| el.bg(theme.ACCENT.opacity(0.16)))
                        .hover(|el| el.bg(theme.TEXT.opacity(0.06)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                this.accept_completion_at(index, window, cx);
                            }),
                        )
                        .child(
                            div()
                                .w(px(12.0))
                                .flex_none()
                                .text_size(px(9.0))
                                .text_color(if candidate.is_directory {
                                    theme.ACCENT
                                } else {
                                    theme.TEXT_FAINT
                                })
                                .child(if candidate.is_directory { "▸" } else { "·" }),
                        )
                        .child(div().min_w_0().flex_1().truncate().child(candidate.label.clone()))
                }))
                .into_any_element(),
        )
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("TerminalPanel");
        if self._focus_subscriptions.is_empty() {
            self._focus_subscriptions
                .push(cx.on_focus(&self.focus, window, |this, _, cx| {
                    if this.terminal.focus_events_mode() {
                        this.send(b"\x1b[I");
                    }
                    cx.notify();
                }));
            self._focus_subscriptions
                .push(cx.on_blur(&self.focus, window, |this, _, cx| {
                    if this.terminal.focus_events_mode() {
                        this.send(b"\x1b[O");
                    }
                    cx.notify();
                }));
        }
        let focused = self.focus.is_focused(window);
        self.sync_cursor_blink(focused, cx);
        let theme = Theme::global();
        let glass = chrome::glass_colors(theme, self.surface_focused);
        let header = self.render_header(cx);
        let completion = self.render_completion(cx);
        let prepare = cx.entity();
        let input = cx.entity();
        div()
            .id("plain-terminal")
            .debug_selector(|| "plain-terminal".into())
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .inset(px(GLASS_INSET))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .rounded(px(12.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(glass.border)
                            .bg(gpui::linear_gradient(
                                160.,
                                gpui::linear_color_stop(glass.top, 0.0),
                                gpui::linear_color_stop(glass.bottom, 1.0),
                            ))
                            .shadow_lg()
                            .child(
                                div().absolute().inset_0().bg(gpui::linear_gradient(
                                    135.,
                                    gpui::linear_color_stop(glass.sheen, 0.0),
                                    gpui::linear_color_stop(
                                        gpui::Rgba {
                                            a: 0.0,
                                            ..glass.sheen
                                        },
                                        0.42,
                                    ),
                                )),
                            )
                            .child(
                                div()
                                    .relative()
                                    .size_full()
                                    .flex()
                                    .flex_col()
                                    .child(header)
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_h_0()
                                            .child(
                                                canvas(
                                                    move |bounds, window, cx| {
                                                        prepare.update(cx, |terminal, cx| {
                                                            terminal.prepare(bounds, window, cx)
                                                        })
                                                    },
                                                    move |bounds, scene, window, cx| {
                                                        let focus = input.read(cx).focus.clone();
                                                        window.handle_input(
                                                            &focus,
                                                            ElementInputHandler::new(
                                                                bounds,
                                                                input.clone(),
                                                            ),
                                                            cx,
                                                        );
                                                        scene.paint(bounds, window, cx);
                                                    },
                                                )
                                                .absolute()
                                                .left(px(PADDING))
                                                .right(px(PADDING))
                                                .top(px(CANVAS_TOP))
                                                .bottom(px(PADDING)),
                                            )
                                            .children(completion),
                                    ),
                            ),
                    ),
            )
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up_out))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up_out))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up_out))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll_wheel(cx.listener(Self::scroll))
            .capture_pinch(cx.listener(|this, event: &PinchEvent, _, _| {
                // Release pinch ownership even if the pointer left the panel.
                if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    this.pinch_active = false;
                }
            }))
            .on_pinch(cx.listener(Self::pinch))
    }
}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
// Printable text on Wayland/macOS is delivered through GPUI's text-input/IME
// path, not reliably through KeyDownEvent. Registering this handler is what
// makes normal typing reach the PTY. Workspace shortcuts remain actions and
// continue bubbling through the terminal to Workspace.
impl EntityInputHandler for TerminalPanel {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        actual_range.replace(0..0);
        Some(String::new())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.completion = None;
        self.track_line_text(new_text);
        self.reset_cursor_blink(cx);
        self.send_text(new_text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        _new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        // Preedit text is mutable IME composition. It must not reach the PTY
        // until GPUI commits it through `replace_text_in_range`.
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (col, row) = self.terminal.grid.cursor_pos();
        Some(Bounds::new(
            bounds.origin + gpui::point(self.cell_width * col, px(LINE_HEIGHT) * row),
            gpui::size(self.cell_width, px(LINE_HEIGHT)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}

impl Drop for TerminalPanel {
    fn drop(&mut self) {
        if let Some(resource_id) = self.resource_id {
            self.host.terminal_release(resource_id);
        }
    }
}
