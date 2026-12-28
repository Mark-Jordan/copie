//! The visible local default for Super+Enter, backed by the existing pinned preference.
use super::*;

impl Workspace {
    pub(super) fn open_default_directory_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.default_directory_panel_index(cx) {
            self.set_active(index, cx);
            self.overview = false;
            self.overview_progress.set(0.0, Instant::now());
            self.focus_active(window, cx);
            self.focus_pending = true;
            return;
        }
        self.folder_picker_sets_default = true;
        self.folder_picker_computer = false;
        self.folder_picker_error = None;
        self.folder_search = Some(self.create_folder_search(cx));
        self.folder_picker_dir = Some(
            self.pinned_working_dir
                .clone()
                .or_else(|| self.default_working_dir())
                .map(PathBuf::from)
                .unwrap_or_else(filesystem_root),
        );
        let panel = cx.new(|cx| {
            let mut panel = Panel::new(
                Panel::DEFAULT_DIRECTORY_SESSION_ID.into(),
                Some(crate::i18n::tr("Default directory").to_string()),
                None,
                self.bridge.clone(),
                cx,
            );
            // Use the panel's actual input handle for every existing focus path,
            // including live tabs, overview, navigation diagnostics and reload.
            panel.input = self.folder_search.as_ref().unwrap().clone();
            panel
        });
        let width_fraction = 0.5;
        let insert_at = if self.slots.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.slots.insert(
            insert_at,
            Slot {
                panel,
                row: self.active_row,
                width_fraction,
                animated_width: AnimatedValue::new(
                    width_fraction,
                    transition::policy(Transition::PanelOpen).duration,
                ),
                order_offset: AnimatedValue::new(
                    0.0,
                    transition::policy(Transition::PanelOrder).duration,
                ),
                order_distance_fraction: width_fraction,
                close_progress: AnimatedValue::new(
                    1.0,
                    transition::policy(Transition::PanelClose).duration,
                ),
                closing: false,
                restore_fraction: None,
            },
        );
        self.set_active(insert_at, cx);
        crate::sounds::play(crate::sounds::Cue::PanelOpen, cx);
        self.overview = false;
        self.overview_progress.set(0.0, Instant::now());
        self.focus_pending = true;
        cx.notify();
    }

    pub(super) fn default_directory_panel_index(&self, cx: &App) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.panel.read(cx).is_default_directory())
    }

    /// Remove only the preference panel, preserving the identities and focus of
    /// every conversation, including when saving after moving it to another row.
    pub(super) fn remove_default_directory_panel(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.default_directory_panel_index(cx) else {
            return;
        };
        let active_id = self
            .slots
            .get(self.active)
            .map(|slot| slot.panel.entity_id());
        let removed = self.slots.remove(index);
        crate::sounds::play(crate::sounds::Cue::PanelClose, cx);
        let removed_id = removed.panel.entity_id();
        if self.previous == Some(removed_id) {
            self.previous = None;
        }
        for remembered in &mut self.row_focus {
            if *remembered == Some(removed_id) {
                *remembered = None;
            }
        }
        self.active = active_id
            .filter(|id| *id != removed_id)
            .and_then(|id| {
                self.slots
                    .iter()
                    .position(|slot| slot.panel.entity_id() == id)
            })
            .unwrap_or_else(|| {
                // Conversation surfaces can still be fading when a held close
                // reaches this immediately removed preference panel.
                let remaining: Vec<_> = self
                    .row_indices(self.active_row)
                    .filter(|&index| !self.slots[index].closing)
                    .collect();
                focus_after_close(index, &remaining)
            });
        if let Some(slot) = self
            .slots
            .get(self.active)
            .filter(|slot| slot.row == self.active_row && !slot.closing)
        {
            self.row_focus[self.active_row] = Some(slot.panel.entity_id());
        }
        self.retarget_camera();
    }

    pub(super) fn set_searched_default_directory(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = strip_wrapping_quotes(query);
        if query.is_empty() {
            self.folder_picker_error =
                Some(crate::i18n::tr("Enter an existing directory path.").to_string());
            cx.notify();
            return;
        }
        // Never silently substitute a fuzzy match or a file's parent for a
        // saved preference. Expand the input first, then validate it exactly.
        match self.expand_folder_path(query).map(|path| validate_folder_path(&path)) {
            Ok(Ok(path)) => self.set_default_directory(path, cx),
            Ok(Err(error)) => {
                self.folder_picker_error = Some(error);
                cx.notify();
            }
            Err(error) => {
                self.folder_picker_error = Some(error);
                cx.notify();
            }
        }
    }

    pub(super) fn set_default_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // Never silently substitute a fuzzy match or a file's parent for a preference.
        let result = (|| -> Result<String, String> {
            if !path.is_absolute() || !path.is_dir() {
                return Err(crate::i18n::tr_fmt(
                    "Not an existing directory: {}",
                    &[&path.display().to_string()],
                ));
            }
            std::fs::read_dir(&path)
                .map_err(|error| {
                    crate::i18n::tr_fmt(
                        "Cannot open {}: {}",
                        &[&path.display().to_string(), &error.to_string()],
                    )
                })?;
            let directory = path
                .to_str()
                .ok_or_else(|| {
                    crate::i18n::tr("Directory path is not valid UTF-8.").to_string()
                })?
                .to_owned();
            crate::config::persist_pinned_working_dir(&directory)
                .map_err(|error| {
                    crate::i18n::tr_fmt(
                        "Could not save default directory: {}",
                        &[&error.to_string()],
                    )
                })?;
            Ok(directory)
        })();
        match result {
            Ok(directory) => {
                self.pinned_working_dir = Some(directory);
                self.close_folder_picker(cx);
            }
            Err(error) => {
                self.folder_picker_error = Some(error);
                cx.notify();
            }
        }
    }

    pub(super) fn default_directory_description(&self, browsing: &Path) -> String {
        let current = self
            .pinned_working_dir
            .clone()
            .or_else(|| self.default_working_dir())
            .unwrap_or_else(|| crate::i18n::tr("Not set").to_string());
        let shortcut = spawn_shortcut();
        let scope = match &self.remotes.default_host {
            Some(host) => crate::i18n::tr_fmt(
                "{} currently uses {}:~. This preference applies to This computer.",
                &[&shortcut, host],
            ),
            None => crate::i18n::tr_fmt("{} opens in {}", &[&shortcut, &current]),
        };
        crate::i18n::tr_fmt(
            "{}\nChoose a frequent folder or enter a path. Browsing: {}",
            &[&scope, &browsing.display().to_string()],
        )
    }

    pub(super) fn render_default_directory_button(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let path = self
            .pinned_working_dir
            .clone()
            .or_else(|| self.default_working_dir())
            .unwrap_or_else(|| crate::i18n::tr("Not set").to_string());
        let host = self.remotes.default_host.as_deref();
        let (icon, display, description): (&'static [u8], String, String) = match host {
            None => (
                include_bytes!("../../../assets/icons/computer.svg"),
                compact_path_in(&path, self.default_working_dir()),
                crate::i18n::tr_fmt("Local · {}", &[&path]),
            ),
            Some(host) if remotes::managed_destination(host) => (
                include_bytes!("../../../assets/icons/machine-cloud.svg"),
                crate::i18n::tr("Cloud · ~").to_string(),
                crate::i18n::tr("Cloud · ~ (remote home)").to_string(),
            ),
            Some(host) => (
                include_bytes!("../../../assets/icons/ssh.svg"),
                crate::i18n::tr_fmt("{} · ~", &[host]),
                crate::i18n::tr_fmt("SSH · {} · ~ (remote home)", &[host]),
            ),
        };
        let tooltip = crate::i18n::tr_fmt(
            "New session destination: {}\nClick to choose a machine and directory. {} opens a new session.",
            &[&description, &spawn_shortcut()],
        );
        div()
            .id("machines-picker-button")
            .debug_selector(|| "machines-picker-button".into())
            .flex_1()
            .min_w_0()
            .gap_1()
            .px_2()
            .h(px(28.0))
            .flex()
            .items_center()
            .rounded_full()
            .bg(Theme::global().TOOL_BG)
            .cursor_pointer()
            .occlude()
            .hover(|el| el.bg(Theme::global().ACCENT_DIM))
            .tooltip(move |_, cx| {
                cx.new(|_| remotes::HeaderTooltip(tooltip.clone().into()))
                    .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.open_machines(window, cx);
            }))
            .child(
                gpui::svg()
                    .data(icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(Theme::global().TEXT_DIM),
            )
            .child(
                div()
                    .debug_selector(|| "default-directory-button".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .debug_selector(|| "default-directory-path".into())
                            .flex_1()
                            .min_w_0()
                            // Keep the leaf directory readable when the path overflows.
                            .text_size(px(11.0))
                            .text_color(Theme::global().ACCENT)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .child(display),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(Theme::global().TEXT_DIM)
                    .child("⌄"),
            )
            .into_any_element()
    }
}

pub(super) fn spawn_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+Enter"
    } else {
        "Super+Enter"
    }
}

#[cfg(test)]
pub(super) fn compact_path(path: &str) -> String {
    compact_path_in(path, default_working_dir())
}

pub(super) fn compact_path_in(path: &str, default_dir: Option<String>) -> String {
    if let Some(home) = default_dir {
        if path == home {
            return crate::i18n::tr("~ (home)").to_string();
        }
        if let Ok(relative) = Path::new(path).strip_prefix(&home) {
            return format!("~/{}", relative.display());
        }
    }
    path.into()
}

/// Rank local session history by use count, then recency, with stable path ties.
/// The current directory and its children remain available even with no history.
pub(super) fn ranked_directories(
    sessions: &[jcode_sdk::SessionInfo],
    base: &Path,
    query: &str,
) -> Vec<(PathBuf, String)> {
    let mut usage = HashMap::<PathBuf, (usize, usize)>::new();
    for (recency, session) in sessions.iter().rev().enumerate() {
        if session.session_id.starts_with("ssh://") {
            continue;
        }
        let Some(path) = session.working_dir.as_deref().map(PathBuf::from) else {
            continue;
        };
        if path.is_absolute() && path.is_dir() {
            let entry = usage.entry(path).or_insert((0, recency));
            entry.0 += 1;
        }
    }
    for path in
        std::iter::once(base.to_path_buf()).chain(directory_entries(base).unwrap_or_default())
    {
        if path.is_absolute() && path.is_dir() {
            usage.entry(path).or_insert((0, usize::MAX));
        }
    }
    let mut entries: Vec<_> = usage
        .into_iter()
        .filter(|(path, _)| path.to_string_lossy().to_lowercase().contains(query))
        .collect();
    entries.sort_by(|(a, (ac, ar)), (b, (bc, br))| bc.cmp(ac).then(ar.cmp(br)).then(a.cmp(b)));
    entries
        .into_iter()
        .map(|(path, (count, _))| {
            (
                path,
                match count {
                    0 => crate::i18n::tr("Set as default").to_string(),
                    1 => crate::i18n::tr("1 session · Set as default").to_string(),
                    _ => crate::i18n::tr_fmt(
                        "{} sessions · Set as default",
                        &[&count.to_string()],
                    ),
                },
            )
        })
        .collect()
}
