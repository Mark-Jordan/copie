//! Sidebar sessions are grouped by project: the Git repository a session was
//! spawned in, or its working directory outside Git. Grouping is presentation
//! only. It never closes, moves, or reorders panels.
use super::*;

#[path = "sidebar_project_dock.rs"]
mod dock;

/// Key for sessions without any working directory.
pub(super) const OTHER: &str = "";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Project {
    pub key: String,
    pub label: String,
    /// Full location shown in the header tooltip.
    pub location: Option<String>,
}

/// One Git checkout inside a project: the main working tree or a linked
/// worktree, with the branch it currently has checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Checkout {
    pub path: String,
    pub branch: String,
    pub linked: bool,
}

/// Branches move underneath us (checkout, rebase), so HEAD is re-read after
/// this interval rather than on every hover repaint.
const CHECKOUT_TTL: Duration = Duration::from_secs(3);

/// Half-strength accent wash for the header of the project that owns the
/// focused session. The focused row itself keeps the full `ACCENT_DIM`, so a
/// header reads as the group holding focus instead of competing with it.
pub(super) fn focused_project_fill() -> gpui::Rgba {
    let mut fill = Theme::global().ACCENT_DIM;
    fill.a *= 0.5;
    fill
}

#[derive(Default)]
pub(super) struct State {
    /// Explicit disclosure choices. Unset projects use their default.
    pub(super) collapsed: HashMap<String, bool>,
    focused: Option<String>,
    /// Working directory to repository root. Filesystem probes run once per
    /// directory, never on every hover repaint.
    roots: HashMap<String, Option<PathBuf>>,
    checkouts: HashMap<String, (Option<Checkout>, Instant)>,
}

impl State {
    /// History-only projects default to collapsed so open work stays on top.
    pub(super) fn collapsed(&self, key: &str, default: bool) -> bool {
        self.collapsed.get(key).copied().unwrap_or(default)
    }

    fn toggle(&mut self, key: &str, default: bool) {
        let next = !self.collapsed(key, default);
        self.collapsed.insert(key.to_owned(), next);
    }

    /// Focusing a session reveals its project once, and then respects manual
    /// collapse until focus moves to another session.
    pub(super) fn sync_focus(&mut self, session_id: Option<&str>, project: Option<&str>) {
        if self.focused.as_deref() != session_id {
            self.focused = session_id.map(str::to_owned);
            if let Some(project) = project {
                self.collapsed.insert(project.to_owned(), false);
            }
        }
    }

    /// The local checkout a session runs in. Remote sessions never probe local Git.
    pub(super) fn checkout(&mut self, session: &jcode_sdk::SessionInfo) -> Option<Checkout> {
        if harness::remote_host(&session.session_id).is_some() {
            return None;
        }
        let directory = session
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())?;
        if let Some((cached, read)) = self.checkouts.get(directory)
            && read.elapsed() < CHECKOUT_TTL
        {
            return cached.clone();
        }
        let value = probe_checkout(Path::new(directory));
        self.checkouts
            .insert(directory.to_owned(), (value.clone(), Instant::now()));
        value
    }

    fn root(&mut self, directory: &str) -> Option<PathBuf> {
        // Borrow the key on cache hits rather than allocating it for entry().
        // A cached negative result is authoritative too.
        if let Some(root) = self.roots.get(directory) {
            return root.clone();
        }
        let root = git_root(Path::new(directory));
        self.roots.insert(directory.to_owned(), root.clone());
        root
    }

    /// The session's project and, when it differs, its directory inside it.
    pub(super) fn project(
        &mut self,
        session: &jcode_sdk::SessionInfo,
    ) -> (Project, Option<String>) {
        let directory = session
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty());
        if let Some(host) = harness::remote_host(&session.session_id) {
            let label = match directory {
                Some(dir) => format!("{host} · {}", path_label(dir)),
                None => host.clone(),
            };
            return (
                Project {
                    key: format!("ssh://{host}{}", directory.unwrap_or_default()),
                    label,
                    location: sidebar_session_directory(session),
                },
                None,
            );
        }
        let Some(directory) = directory else {
            return (
                Project {
                    key: OTHER.into(),
                    label: crate::i18n::tr("No directory").into(),
                    location: None,
                },
                None,
            );
        };
        let root = self
            .root(directory)
            .unwrap_or_else(|| PathBuf::from(directory));
        let root_text = root.to_string_lossy().into_owned();
        // The project key is the plain spelling of the root, so the directory
        // is spelled the same way before the two are compared.
        let subdirectory = match plain_path(PathBuf::from(directory)).strip_prefix(&root) {
            Ok(relative) if relative.as_os_str().is_empty() => None,
            Ok(relative) => Some(relative.to_string_lossy().into_owned()),
            // A linked worktree lives outside the main checkout.
            Err(_) => sidebar_session_directory(session),
        };
        (
            Project {
                label: path_label(&root_text),
                location: Some(compact_working_dir(&root_text)),
                key: root_text,
            },
            subdirectory,
        )
    }

    /// Project key for a session id and working directory that may not be in
    /// the session catalog yet, such as a draft panel. Labels and checkouts are
    /// not computed because callers only need the stable grouping key.
    pub(super) fn key_for(&mut self, session_id: &str, directory: Option<&str>) -> String {
        let directory = directory.map(str::trim).filter(|dir| !dir.is_empty());
        if let Some(host) = harness::remote_host(session_id) {
            return format!("ssh://{host}{}", directory.unwrap_or_default());
        }
        let Some(directory) = directory else {
            return OTHER.into();
        };
        self.root(directory)
            .unwrap_or_else(|| PathBuf::from(directory))
            .to_string_lossy()
            .into_owned()
    }
}

fn path_label(path: &str) -> String {
    let compact = compact_working_dir(path);
    if compact.starts_with("~ ") {
        return "~".into();
    }
    Path::new(path.trim_end_matches('/'))
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or(compact)
}

/// `canonicalize` prefixes Windows paths with `\\?\`, while session working
/// directories never carry it. Both spellings name the same directory, so
/// project keys and checkout paths are compared in the plain form: otherwise a
/// linked worktree looks like a project of its own.
#[cfg(not(windows))]
pub(super) fn plain_path(path: PathBuf) -> PathBuf {
    path
}

#[cfg(windows)]
pub(super) fn plain_path(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return path;
    };
    // Verbatim UNC paths are spelled `\\?\UNC\server\share`.
    match rest.strip_prefix("UNC\\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None => PathBuf::from(rest),
    }
}

/// Nearest enclosing repository. Linked worktrees resolve to the main
/// checkout so every branch of one repository shares a project.
pub(super) fn git_root(directory: &Path) -> Option<PathBuf> {
    for ancestor in directory.ancestors() {
        let marker = ancestor.join(".git");
        if marker.is_dir() {
            return Some(plain_path(ancestor.to_path_buf()));
        }
        if marker.is_file() {
            return Some(
                linked_worktree_main(ancestor, &marker)
                    .unwrap_or_else(|| plain_path(ancestor.to_path_buf())),
            );
        }
    }
    None
}

/// Nearest enclosing checkout and its branch, read straight from `.git` so the
/// sidebar never spawns Git while rendering.
pub(super) fn probe_checkout(directory: &Path) -> Option<Checkout> {
    for ancestor in directory.ancestors() {
        let marker = ancestor.join(".git");
        let (gitdir, linked) = if marker.is_dir() {
            (marker, false)
        } else if marker.is_file() {
            let contents = std::fs::read_to_string(&marker).ok()?;
            let gitdir = ancestor.join(contents.trim().strip_prefix("gitdir:")?.trim());
            // Submodules have a gitdir file but no commondir.
            let linked = gitdir.join("commondir").is_file();
            (gitdir, linked)
        } else {
            continue;
        };
        let head = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
        let head = head.trim();
        let branch = match head.strip_prefix("ref:") {
            Some(reference) => {
                let reference = reference.trim();
                reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(reference)
                    .to_owned()
            }
            None => crate::i18n::tr_fmt(
                "detached {}",
                &[&head.chars().take(8).collect::<String>()],
            ),
        };
        return Some(Checkout {
            path: plain_path(ancestor.to_path_buf())
                .to_string_lossy()
                .into_owned(),
            branch,
            linked,
        });
    }
    None
}

fn linked_worktree_main(worktree: &Path, marker: &Path) -> Option<PathBuf> {
    let contents = std::fs::read_to_string(marker).ok()?;
    let gitdir = contents.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = worktree.join(gitdir);
    // Submodules have no commondir and remain their own project.
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    // `commondir` is relative to the worktree's gitdir, so the `..` segments
    // must be resolved before the main checkout can be compared with a session
    // directory. Canonicalizing also yields the plain Windows spelling.
    let common = plain_path(std::fs::canonicalize(gitdir.join(common.trim())).ok()?);
    (common.file_name()? == ".git").then(|| common.parent().map(Path::to_path_buf))?
}

impl Workspace {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_project_header(
        &self,
        index: usize,
        project: &Project,
        count: usize,
        collapsed: bool,
        branch: Option<String>,
        focused: bool,
        agent_created: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let agent_style = agent_created.then(sidebar_personal::agent_project_style);
        let sessions = if count == 1 {
            crate::i18n::tr_fmt("{} session", &[&count.to_string()])
        } else {
            crate::i18n::tr_fmt("{} sessions", &[&count.to_string()])
        };
        let tooltip = crate::i18n::tr_fmt(
            "{} {} · {}",
            &[
                if collapsed {
                    crate::i18n::tr("Expand")
                } else {
                    crate::i18n::tr("Collapse")
                },
                project.location.as_deref().unwrap_or(&project.label),
                &sessions,
            ],
        );
        let key = project.key.clone();
        // Only local directories can host a new thread or worktree from here.
        let local = Path::new(&project.key)
            .is_absolute()
            .then(|| project.key.clone());
        let git = local
            .as_deref()
            .is_some_and(|dir| Path::new(dir).join(".git").exists());
        let group: &'static str = "sidebar-project-header";
        let label_size = crate::config::sidebar_project_title_font_size();
        div()
            .id(("sidebar-project", index))
            .debug_selector(move || format!("sidebar-project-{index}"))
            .group(group)
            .relative()
            .mx_2()
            .mb_1()
            .pl_2()
            .pr_1()
            .h(px((label_size + 10.0).max(24.0)))
            .flex()
            .items_center()
            .gap_1()
            .rounded_full()
            .cursor_pointer()
            // A wash states which project holds focus without moving any row.
            .when(focused, |el| el.bg(focused_project_fill()))
            // Agent-created projects wear their own wash so they read apart
            // from the user's own projects at a glance.
            .when(!focused && agent_style.is_some(), |el| {
                el.bg(agent_style.expect("checked").wash)
            })
            .hover(|el| el.bg(theme.TOOL_BG))
            .tooltip(move |_, cx| {
                cx.new(|_| remotes::HeaderTooltip(tooltip.clone().into()))
                    .into()
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.sidebar_projects.toggle(&key, collapsed);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(12.0))
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_DIM)
                    .child(if collapsed { "›" } else { "⌄" }),
            )
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .truncate()
                    .debug_selector(move || format!("sidebar-project-label-{index}"))
                    .text_size(px(label_size))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    // The focused session's project reads brighter than its
                    // neighbours, so the drawer names where focus lives.
                    .text_color(match agent_style {
                        Some(style) => style.text,
                        None if focused => theme.TEXT,
                        None => theme.TEXT_DIM,
                    })
                    .child(project.label.clone()),
            )
            .when_some(agent_style, |el, style| {
                el.child(
                    sidebar_personal::render_pill(style, move || {
                        format!("sidebar-project-agent-{index}")
                    }),
                )
            })
            .children(branch.map(|branch| {
                div()
                    .debug_selector(move || format!("sidebar-project-branch-{index}"))
                    .flex_shrink(1.0)
                    .min_w(px(24.0))
                    .h(px(16.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .rounded_full()
                    .bg(theme.TOOL_BG)
                    .text_size(px(9.0))
                    .text_color(theme.TEXT_DIM)
                    .child(sidebar_worktrees::icon(sidebar_worktrees::BRANCH_ICON, 9.0))
                    .child(div().min_w_0().truncate().child(branch))
            }))
            // Zero-size marker: the header's own selector must stay stable for
            // existing assertions, so focus gets an element of its own.
            .when(focused, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size(px(0.0))
                        .debug_selector(move || format!("sidebar-project-focus-{index}")),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .w(px(16.0))
                    .text_right()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_DIM)
                    .child(count.to_string()),
            )
            // Actions overlay the row end on hover instead of reserving width.
            .when(git || local.is_some() || project.key != OTHER, |el| {
                let mut actions = sidebar_worktrees::hover_actions(group, 24.0);
                if git {
                    let directory = local.clone().unwrap_or_default();
                    actions = actions.child(
                        sidebar_worktrees::header_action(
                            format!("sidebar-project-worktree-{index}").into(),
                            crate::i18n::tr(
                                "New worktree: start a branch in its own checkout",
                            ),
                            sidebar_worktrees::icon(sidebar_worktrees::BRANCH_ICON, 11.0),
                            true,
                            group,
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.begin_worktree(directory.clone(), window, cx);
                            }),
                        ),
                    );
                }
                if let Some(directory) = local.clone() {
                    let key = project.key.clone();
                    actions = actions.child(
                        sidebar_worktrees::header_action(
                            format!("sidebar-project-new-{index}").into(),
                            crate::i18n::tr("New thread in this project"),
                            div().child("+").into_any_element(),
                            true,
                            group,
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.sidebar_projects.collapsed.insert(key.clone(), false);
                                this.focus_pending = true;
                                this.open_local_draft(Some(directory.clone()), cx);
                            }),
                        ),
                    );
                }
                if project.key != OTHER {
                    let key = project.key.clone();
                    actions = actions.child(
                        sidebar_worktrees::header_action(
                            format!("sidebar-project-delete-{index}").into(),
                            crate::i18n::tr(
                                "Remove project from the sidebar (files stay on disk)",
                            ),
                            sidebar_worktrees::icon(sidebar_worktrees::TRASH_ICON, 11.0),
                            true,
                            group,
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.delete_sidebar_project(key.clone(), window, cx);
                            }),
                        ),
                    );
                }
                el.child(actions)
            })
            .into_any_element()
    }

    /// Branch row separating checkouts of one project.
    pub(super) fn render_checkout_header(
        &self,
        index: usize,
        checkout: Option<&Checkout>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let group: &'static str = "sidebar-checkout-header";
        let (label, tooltip) = match checkout {
            Some(checkout) => (
                checkout.branch.clone(),
                format!(
                    "{} · {}",
                    if checkout.linked {
                        crate::i18n::tr("Worktree")
                    } else {
                        crate::i18n::tr("Main checkout")
                    },
                    compact_working_dir(&checkout.path)
                ),
            ),
            None => (
                crate::i18n::tr("Outside Git").into(),
                crate::i18n::tr("Threads outside any checkout").into(),
            ),
        };
        let path = checkout.map(|checkout| checkout.path.clone());
        let label_size = (crate::config::sidebar_font_size() - 1.0).max(8.0);
        div()
            .id(("sidebar-checkout", index))
            .debug_selector(move || format!("sidebar-checkout-{index}"))
            .group(group)
            .relative()
            .ml(px(18.0))
            .mr_2()
            .mb(px(2.0))
            .pl_1()
            .pr_1()
            .h(px((label_size + 11.0).max(22.0)))
            .flex()
            .items_center()
            .gap_1()
            .rounded_full()
            .text_size(px(label_size))
            .text_color(theme.TEXT_DIM)
            .tooltip(move |_, cx| {
                cx.new(|_| remotes::HeaderTooltip(tooltip.clone().into()))
                    .into()
            })
            .child(sidebar_worktrees::icon(
                if checkout.is_some_and(|c| c.linked) {
                    sidebar_worktrees::BRANCH_ICON
                } else {
                    sidebar_worktrees::FOLDER_ICON
                },
                11.0,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .debug_selector(move || format!("sidebar-checkout-label-{index}"))
                    .child(label),
            )
            .when(checkout.is_some_and(|c| c.linked), |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(6.0))
                        .rounded_full()
                        .bg(theme.TOOL_BG)
                        .text_size(px(9.0))
                        .child(crate::i18n::tr("worktree")),
                )
            })
            .when_some(path, |el, path| {
                el.child(
                    sidebar_worktrees::hover_actions(group, 4.0).child(
                        sidebar_worktrees::header_action(
                            format!("sidebar-checkout-new-{index}").into(),
                            crate::i18n::tr("New thread on this branch"),
                            div().child("+").into_any_element(),
                            true,
                            group,
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.focus_pending = true;
                                this.open_local_draft(Some(path.clone()), cx);
                            }),
                        ),
                    ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_missing_repository_is_not_probed_again() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().to_str().unwrap();
        let mut state = State::default();
        assert_eq!(state.root(directory), None);
        std::fs::create_dir(temp.path().join(".git")).unwrap();
        assert_eq!(git_root(temp.path()), Some(temp.path().to_path_buf()));
        assert_eq!(state.root(directory), None);
        assert_eq!(state.roots.len(), 1);
    }

    #[test]
    fn repositories_group_subdirectories_and_linked_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        // Sessions report plain paths, so the fixture spells them the same way.
        let repo = plain_path(std::fs::canonicalize(temp.path()).unwrap()).join("repo");
        std::fs::create_dir_all(repo.join(".git/worktrees/feature")).unwrap();
        std::fs::create_dir_all(repo.join("crates/ui")).unwrap();
        let feature = repo.parent().unwrap().join("feature");
        std::fs::create_dir_all(&feature).unwrap();
        std::fs::write(
            feature.join(".git"),
            format!(
                "gitdir: {}\n",
                repo.join(".git/worktrees/feature").display()
            ),
        )
        .unwrap();
        std::fs::write(repo.join(".git/worktrees/feature/commondir"), "../..\n").unwrap();
        let plain = repo.parent().unwrap().join("notes");
        std::fs::create_dir_all(&plain).unwrap();

        assert_eq!(git_root(&repo), Some(repo.clone()));
        assert_eq!(git_root(&repo.join("crates/ui")), Some(repo.clone()));
        assert_eq!(git_root(&feature), Some(repo.clone()));

        let mut state = State::default();
        let mut session = |id: &str, dir: &Path| {
            let mut info = super::super::tests::session_info(id, None);
            info.working_dir = Some(dir.to_string_lossy().into_owned());
            state.project(&info)
        };
        let (root, none) = session("a", &repo);
        let (nested, sub) = session("b", &repo.join("crates/ui"));
        let (linked, _) = session("c", &feature);
        let (notes, _) = session("d", &plain);
        assert_eq!(root.label, "repo");
        assert_eq!(none, None);
        assert_eq!(nested.key, root.key);
        let expected_sub = Path::new("crates").join("ui");
        assert_eq!(
            sub.as_deref().map(Path::new),
            Some(expected_sub.as_path()),
            "the directory is reported relative to the project root"
        );
        assert_eq!(linked.key, root.key);
        assert_eq!(notes.label, "notes");
        assert_ne!(notes.key, root.key);
        let (other, _) = State::default().project(&super::super::tests::session_info("e", None));
        assert_eq!(other.key, OTHER);
    }

    #[test]
    fn focus_reveals_its_project_once_and_manual_collapse_survives_renders() {
        let mut state = State::default();
        assert!(state.collapsed("/a", true));
        assert!(!state.collapsed("/a", false));
        state.toggle("/a", false);
        state.sync_focus(Some("s1"), Some("/a"));
        assert!(!state.collapsed("/a", true));
        state.toggle("/a", false);
        state.sync_focus(Some("s1"), Some("/a"));
        assert!(
            state.collapsed("/a", false),
            "same focus must not undo manual collapse"
        );
        state.sync_focus(Some("s2"), Some("/a"));
        assert!(!state.collapsed("/a", true));
    }

    fn panel_in(workspace: &mut Workspace, id: &str, dir: &str, cx: &mut Context<Workspace>) {
        workspace.push_test_panel(id, cx);
        let panel = workspace.slots.last().unwrap().panel.clone();
        panel.update(cx, |panel, _| panel.working_dir = Some(dir.into()));
    }

    #[gpui::test]
    fn sessions_group_under_project_headers_with_open_panels_first(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            panel_in(
                &mut workspace,
                "session_fox_alpha_one",
                "/nowhere/alpha",
                cx,
            );
            panel_in(&mut workspace, "session_owl_beta_one", "/nowhere/beta", cx);
            panel_in(
                &mut workspace,
                "session_hare_alpha_two",
                "/nowhere/alpha",
                cx,
            );
            let mut history =
                super::super::tests::session_info("session_cat_alpha_old", Some("old"));
            history.working_dir = Some("/nowhere/alpha".into());
            let mut gamma = super::super::tests::session_info("session_elk_gamma", Some("gamma"));
            gamma.working_dir = Some("/nowhere/gamma".into());
            workspace
                .sidebar_closed_sessions
                .extend(["session_cat_alpha_old".into(), "session_elk_gamma".into()]);
            workspace.sessions = vec![history, gamma];
            workspace.active = 0;
            workspace
        });
        vcx.run_until_parked();
        let order = |workspace: &Entity<Workspace>, vcx: &mut gpui::VisualTestContext| {
            workspace.read_with(vcx, |w, _| {
                w.sidebar_session_layout
                    .iter()
                    .map(|item| (item.session_id.clone(), item.project))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            order(&workspace, vcx),
            vec![
                ("session_fox_alpha_one".into(), 0),
                ("session_hare_alpha_two".into(), 0),
                ("session_cat_alpha_old".into(), 0),
                ("session_owl_beta_one".into(), 1),
                ("session_elk_gamma".into(), 2),
            ]
        );
        let alpha = vcx.debug_bounds("sidebar-project-0").unwrap();
        let beta = vcx.debug_bounds("sidebar-project-1").unwrap();
        assert!(alpha.bottom() <= vcx.debug_bounds("sidebar-session-0").unwrap().top());
        assert!(vcx.debug_bounds("sidebar-session-2").unwrap().bottom() <= beta.top());
        assert!(
            vcx.debug_bounds("sidebar-section-2").is_some(),
            "history is labelled apart from open panels inside a project"
        );

        // Collapsing hides members but keeps the header, and never navigates.
        vcx.simulate_click(beta.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-project-1").is_some());
        assert!(vcx.debug_bounds("sidebar-session-title-3").is_none());
        workspace.read_with(vcx, |w, cx| {
            assert_eq!(
                w.slots[w.active].panel.read(cx).session_id,
                "session_fox_alpha_one"
            );
        });
        // Focusing a session inside a collapsed project reveals it.
        workspace.update(vcx, |w, cx| {
            w.active = 1;
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-session-title-3").is_some());
    }

    #[gpui::test]
    fn live_slots_without_catalog_entries_appear_immediately_in_map_order(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            // Creation order deliberately differs from the map's row-major order.
            workspace.active_row = 1;
            workspace.push_test_panel("session_fox_lower", cx);
            workspace.active_row = 0;
            workspace.push_test_panel("session_owl_upper_left", cx);
            workspace.push_test_panel("session_hare_upper_right", cx);
            workspace.active = 1;
            workspace
        });
        vcx.run_until_parked();
        workspace.read_with(vcx, |workspace, _| {
            assert!(
                workspace.sessions.is_empty(),
                "rendering must not populate the catalog"
            );
            assert_eq!(
                workspace
                    .sidebar_session_layout
                    .iter()
                    .map(|item| item.session_id.as_str())
                    .collect::<Vec<_>>(),
                vec![
                    "session_owl_upper_left",
                    "session_hare_upper_right",
                    "session_fox_lower"
                ],
            );
        });
        assert!(
            vcx.debug_bounds("sidebar-project-0").is_none(),
            "a lone directory-less group needs no header"
        );
        for (selector, expected) in [
            ("sidebar-session-0", "session_owl_upper_left"),
            ("sidebar-session-1", "session_hare_upper_right"),
            ("sidebar-session-2", "session_fox_lower"),
        ] {
            let bounds = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(bounds.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            workspace.read_with(vcx, |workspace, cx| {
                assert_eq!(
                    workspace.slots.len(),
                    3,
                    "clicking a live row must not open a duplicate"
                );
                assert_eq!(
                    workspace.slots[workspace.active].panel.read(cx).session_id,
                    expected
                );
            });
        }
    }

    #[gpui::test]
    fn every_live_row_in_a_shared_project_shows_details(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            for name in ["session_fox_1700000000000_a", "session_owl_1700000000001_b"] {
                panel_in(&mut workspace, name, "/nowhere/live-work", cx);
            }
            workspace.active = 0;
            workspace
        });
        vcx.run_until_parked();
        for active in [0, 1, 0] {
            workspace.update(vcx, |workspace, cx| {
                workspace.active = active;
                cx.notify();
            });
            vcx.run_until_parked();
            workspace.read_with(vcx, |workspace, _| {
                for item in &workspace.sidebar_session_layout {
                    assert!(item.details);
                }
            });
            for index in 0..2 {
                let bounds = vcx
                    .debug_bounds(["sidebar-session-0", "sidebar-session-1"][index])
                    .unwrap();
                assert!(bounds.size.height > px(24.0), "row {index} active {active}");
            }
        }
    }
    /// The sidebar must state which project holds focus: the focused session's
    /// row and its project header both carry a marker, and only that pair does.
    /// Markers are zero-size children so switching focus cannot reflow rows.
    #[gpui::test]
    fn focus_marks_only_the_focused_row_and_its_project_header(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, mut vcx) = cx.add_window_view(|_, cx| {
            let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
            panel_in(&mut workspace, "session_fox_alpha_one", "/nowhere/alpha", cx);
            panel_in(&mut workspace, "session_owl_beta_one", "/nowhere/beta", cx);
            workspace.active = 0;
            workspace
        });
        vcx.run_until_parked();

        let marks = |vcx: &mut gpui::VisualTestContext| {
            let project = (0..2)
                .map(|index| {
                    vcx.debug_bounds(
                        format!("sidebar-project-focus-{index}").leak() as &'static str,
                    )
                    .is_some()
                })
                .collect::<Vec<_>>();
            let session = (0..2)
                .map(|index| {
                    vcx.debug_bounds(
                        format!("sidebar-session-focus-{index}").leak() as &'static str,
                    )
                    .is_some()
                })
                .collect::<Vec<_>>();
            (project, session)
        };

        assert_eq!(marks(vcx), (vec![true, false], vec![true, false]));
        let alpha_row = vcx.debug_bounds("sidebar-session-0").unwrap();
        let beta_row = vcx.debug_bounds("sidebar-session-1").unwrap();
        let alpha_header = vcx.debug_bounds("sidebar-project-0").unwrap();

        // Focus the other project's session through the same path a click uses.
        workspace.update(vcx, |workspace, cx| {
            workspace.active = 1;
            cx.notify();
        });
        vcx.run_until_parked();
        assert_eq!(marks(vcx), (vec![false, true], vec![false, true]));

        // Highlighting is paint-only: rows and headers keep their geometry.
        assert_eq!(vcx.debug_bounds("sidebar-session-0").unwrap(), alpha_row);
        assert_eq!(vcx.debug_bounds("sidebar-session-1").unwrap(), beta_row);
        assert_eq!(vcx.debug_bounds("sidebar-project-0").unwrap(), alpha_header);

        // A collapsed project still shows where focus went.
        vcx.simulate_click(alpha_header.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("sidebar-session-focus-0").is_none(),
            "a collapsed project hides its rows"
        );
        assert!(vcx.debug_bounds("sidebar-project-focus-1").is_some());
    }
}
