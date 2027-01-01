//! LAN access: a paired phone browser drives this computer's agent over
//! WebSocket, and sees the same transcript the desktop panel shows.
//!
//! The gateway is deliberately thin. A phone is just another harness API
//! client: it says `hello`, attaches a session, and gets the same NDJSON
//! frames the desktop bridge gets. That is why input from the phone appears in
//! the desktop transcript and desktop replies stream to the phone without any
//! extra synchronization: the runtime is the single source of truth, and
//! every attachment observes it.
//!
//! Two boundaries are added on top of the raw proxy:
//! - an allowlist, so a browser cannot read the disk or rewrite credentials
//!   through the agent's own API;
//! - a sandbox for the files and images a transcript already displays, rooted
//!   at the session's working directory.
#![deny(unsafe_code)]

mod assets;
mod auth;
mod daemon;
mod http;
mod qr;
mod sandbox;
mod server;
mod ws;

use serde::{Deserialize, Serialize};

pub use auth::{
    DEVICE_NAME_MAX, Device, PAIR_CODE_LEN, PAIR_CODE_TTL, PairCode, constant_time_eq, new_device,
    new_token, now_ms, token_hash, verify_token,
};
pub use qr::{QrMatrix, matrix as qr_matrix};
pub use sandbox::{Kind, SandboxError};
pub use server::{
    DEFAULT_PORT, Endpoint, MAX_PORT, MIN_PORT, Server, Status, UiRequest, normalize_port,
    primary_address,
};

/// Sidebar rows the desktop has hidden.
///
/// The phone lists sessions exactly like the desktop sidebar, so it must see
/// the same removals. Removing a row never deletes a transcript; it is a
/// display choice the desktop owns and this crate only mirrors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenRows {
    pub sessions: Vec<String>,
    pub projects: Vec<String>,
}

/// Desktop-owned state and actions.
///
/// Implemented by the UI. Every method must be cheap and safe to call from the
/// gateway's threads: `hidden` reads persisted configuration, and the rest
/// hand work back to the UI thread rather than touching GPUI directly.
pub trait Desktop: Send + Sync {
    /// Hidden sidebar rows, as the desktop last persisted them.
    fn hidden(&self) -> HiddenRows;
    /// Persisted device rows, so a restart keeps paired phones working.
    fn devices(&self) -> Vec<Device>;
    /// Persist a changed device table.
    fn save_devices(&self, devices: Vec<Device>);
    /// Ask the desktop to apply a sidebar change.
    fn request(&self, request: UiRequest);
}

/// Requests this gateway accepts from a browser.
///
/// Everything that changes a conversation, or reads the state a panel already
/// renders, is allowed. File access and credentials are not: the phone reads
/// files through the gateway's sandbox instead, and can never reach the
/// agent's private tooling. `hello` is handled separately because it must be
/// the first frame on every connection.
pub fn request_allowed(request: &str) -> bool {
    matches!(
        request,
        "hello"
            | "ping"
            | "list_sessions"
            | "attach_session"
            | "detach_session"
            | "get_history"
            | "peek_session"
            | "send_message"
            | "soft_interrupt"
            | "cancel"
            | "cancel_soft_interrupts"
            | "permission_response"
            | "list_models"
            | "get_runtime_info"
            | "set_model"
            | "set_reasoning_effort"
            | "rename_session"
            | "set_session_saved"
            | "set_context_cap"
            | "compact"
            | "archive_session"
            | "restore_session"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_and_transcript_requests_are_allowed() {
        for request in [
            "hello",
            "attach_session",
            "get_history",
            "send_message",
            "soft_interrupt",
            "cancel",
            "permission_response",
            "rename_session",
            "set_session_saved",
        ] {
            assert!(request_allowed(request), "{request} must be allowed");
        }
    }

    #[test]
    fn disk_credentials_and_tool_configuration_are_refused() {
        for request in [
            "read_file",
            "find_files",
            "search_text",
            "file_status",
            "set_api_key",
            "clear_api_key",
            "notify_auth_changed",
            "runtime_command",
            "applet_action",
            "configure_tools",
            "set_session_env",
            "ack_todo_follow_up",
            "list_tools",
            "tool_result",
            "",
        ] {
            assert!(!request_allowed(request), "{request} must be refused");
        }
    }

    #[test]
    fn hidden_rows_round_trip_as_configuration_data() {
        let rows = HiddenRows {
            sessions: vec!["a".into()],
            projects: vec!["/work/b".into()],
        };
        let encoded = serde_json::to_string(&rows).unwrap();
        assert_eq!(serde_json::from_str::<HiddenRows>(&encoded).unwrap(), rows);
    }
}
