//! Personal Agent sidebar identity: role predicates plus the role and worker
//! colors and text pills derived from the active theme's semantic tokens.
use super::*;

/// The fixed Personal Agent session. Older relocated Personal sessions lose
/// the role, so they stay in history instead of pinning twice.
pub(super) fn is_personal(session: &jcode_sdk::SessionInfo) -> bool {
    session.role.as_deref() == Some("personal")
}

/// The `[agents] personal` switch. When it is off the session is not pinned
/// and wears no Personal treatment; the session itself stays in history.
pub(super) fn personal_enabled() -> bool {
    crate::config::agents().personal
}

/// Pinned to the top of the sidebar, outside every project group.
pub(super) fn is_pinned_personal(session: &jcode_sdk::SessionInfo) -> bool {
    personal_enabled() && is_personal(session)
}

/// A Project Lead owns its own project group and never nests under Personal.
pub(super) fn is_project_lead(session: &jcode_sdk::SessionInfo) -> bool {
    session.role.as_deref() == Some("project")
}

pub(super) fn is_worker(session: &jcode_sdk::SessionInfo) -> bool {
    session.role.as_deref() == Some("worker")
}

/// Projects created through `project_create` by an agent. Older records spell
/// the origin as an empty string, which stays a user project.
pub(super) fn is_agent_project(session: &jcode_sdk::SessionInfo) -> bool {
    session.project_origin.as_deref() == Some("agent")
}

const WORKER_FUNCTIONS: [&str; 6] = ["dev", "verify", "research", "review", "docs", "general"];

pub(super) fn worker_function(session: &jcode_sdk::SessionInfo) -> &'static str {
    let function = session
        .worker_function
        .as_deref()
        .filter(|function| !function.trim().is_empty())
        .unwrap_or("general");
    WORKER_FUNCTIONS
        .into_iter()
        .find(|candidate| *candidate == function)
        .unwrap_or("general")
}

/// Role or worker function a row names in its pill and colors itself with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Personal,
    ProjectLead,
    Worker(&'static str),
}

pub(super) fn role(session: &jcode_sdk::SessionInfo) -> Option<Role> {
    if is_pinned_personal(session) {
        Some(Role::Personal)
    } else if is_project_lead(session) {
        Some(Role::ProjectLead)
    } else if is_worker(session) {
        Some(Role::Worker(worker_function(session)))
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Style {
    pub text: gpui::Rgba,
    pub wash: gpui::Rgba,
    pub pill: &'static str,
}

/// Rotate only the hue so every role keeps the palette's own lightness and
/// contrast instead of hard-coding per-theme hex values.
fn hue_shift(color: gpui::Rgba, degrees: f32) -> gpui::Rgba {
    let mut hsl: gpui::Hsla = color.into();
    hsl.h = (hsl.h + degrees / 360.0).rem_euclid(1.0);
    hsl.into()
}

/// Low-saturation 6% wash of `tint` over the opaque panel paper.
fn wash(tint: gpui::Rgba, strength: f32) -> gpui::Rgba {
    let mut paper = Theme::global().PANEL_BG;
    paper.a = 1.0;
    paper.blend(tint.opacity(strength))
}

/// Role text color, row wash and pill label. Every role also has a pill, so
/// the sidebar never distinguishes agents by color alone.
pub(super) fn style(role: Role) -> Style {
    let theme = Theme::global();
    let (tint, pill) = match role {
        Role::Personal => (hue_shift(theme.ACCENT, 70.0), crate::i18n::tr("Personal Assistant")),
        Role::ProjectLead => (
            hue_shift(theme.ACCENT, 35.0),
            crate::i18n::tr("Project Lead"),
        ),
        Role::Worker("dev") => (theme.ACCENT, crate::i18n::tr("Dev")),
        Role::Worker("verify") => (theme.OK, crate::i18n::tr("Verify")),
        Role::Worker("research") => (theme.WARN, crate::i18n::tr("Research")),
        Role::Worker("review") => (theme.ERROR, crate::i18n::tr("Review")),
        Role::Worker("docs") => (theme.TEXT_DIM, crate::i18n::tr("Docs")),
        Role::Worker(_) => (theme.TEXT_DIM, crate::i18n::tr("General")),
    };
    Style {
        text: tint,
        wash: wash(tint, 0.06),
        pill,
    }
}

/// Group header style for a project an agent created through `project_create`.
pub(super) fn agent_project_style() -> Style {
    let theme = Theme::global();
    let tint = hue_shift(theme.ACCENT, -45.0);
    Style {
        text: tint,
        wash: wash(tint, 0.07),
        pill: crate::i18n::tr("Agent created"),
    }
}

/// The compact pill that names a role or worker function next to a title.
pub(super) fn render_pill(
    style: Style,
    debug_selector: impl Fn() -> String + 'static,
) -> gpui::AnyElement {
    div()
        .debug_selector(debug_selector)
        .flex_none()
        .h(px(14.0))
        .px(px(5.0))
        .flex()
        .items_center()
        .rounded_full()
        .bg(style.wash)
        .text_size(px(8.5))
        .text_color(style.text)
        .child(style.pill)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(role: Option<&str>, function: Option<&str>) -> jcode_sdk::SessionInfo {
        let mut session = super::super::tests::session_info("session_fox_personal", Some("Agent"));
        session.role = role.map(str::to_owned);
        session.worker_function = function.map(str::to_owned);
        session
    }

    #[test]
    fn roles_map_from_session_metadata() {
        assert_eq!(role(&session(Some("personal"), None)), Some(Role::Personal));
        assert_eq!(role(&session(Some("project"), None)), Some(Role::ProjectLead));
        assert_eq!(
            role(&session(Some("worker"), Some("verify"))),
            Some(Role::Worker("verify"))
        );
        assert_eq!(
            role(&session(Some("worker"), None)),
            Some(Role::Worker("general")),
            "an older worker record defaults to the general function"
        );
        assert_eq!(
            role(&session(Some("worker"), Some("unknown"))),
            Some(Role::Worker("general"))
        );
        assert_eq!(role(&session(None, None)), None);
    }

    #[test]
    fn every_role_and_worker_function_has_its_own_pill_and_tint() {
        let mut seen = Vec::new();
        for role in [
            Role::Personal,
            Role::ProjectLead,
            Role::Worker("dev"),
            Role::Worker("verify"),
            Role::Worker("research"),
            Role::Worker("review"),
            Role::Worker("docs"),
            Role::Worker("general"),
        ] {
            let style = style(role);
            assert!(!style.pill.is_empty(), "{role:?} needs a text pill");
            assert!(
                !seen.contains(&style.pill),
                "{role:?} reuses another role's pill"
            );
            seen.push(style.pill);
            // The wash is a subtle tint of opaque paper, never a solid block.
            assert_eq!(style.wash.a, 1.0);
            let distance = (style.wash.r - Theme::global().PANEL_BG.r).abs()
                + (style.wash.g - Theme::global().PANEL_BG.g).abs()
                + (style.wash.b - Theme::global().PANEL_BG.b).abs();
            assert!(
                distance < 0.35,
                "{role:?} wash is too strong: {distance}"
            );
            assert_ne!(style.text, style.wash);
        }
        let agent = agent_project_style();
        assert!(!seen.contains(&agent.pill));
        assert_ne!(agent.text, style(Role::Personal).text);
        assert_ne!(agent.text, style(Role::ProjectLead).text);
    }

    #[test]
    fn agent_origin_only_matches_agent_projects() {
        let mut session = session(None, None);
        assert!(!is_agent_project(&session));
        session.project_origin = Some(String::new());
        assert!(!is_agent_project(&session), "legacy records are user projects");
        session.project_origin = Some("user".into());
        assert!(!is_agent_project(&session));
        session.project_origin = Some("agent".into());
        assert!(is_agent_project(&session));
    }
}
