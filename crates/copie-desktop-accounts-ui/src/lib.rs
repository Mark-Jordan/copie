//! Jcode Desktop's login leaves.
//!
//! The masked secret input, the provider catalog ordering, and the
//! `jcode auth doctor` connection health. None of these touch `Panel` or
//! `Workspace`. `copie-desktop-ui` re-exports them at their old paths
//! (`crate::login_input`, `panel::login::{catalog, connection}`). Test a change
//! here with `justrust test -p copie-desktop-accounts-ui`.

#![deny(unsafe_code)]

pub mod catalog;
pub mod connection;
pub mod login_input;

use copie_desktop_harness::{harness, platform};
use copie_desktop_ui_core::{render_stats, theme};
