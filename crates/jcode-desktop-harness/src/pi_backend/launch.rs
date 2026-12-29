//! Resolve how to start the `pi` coding agent in RPC mode.
//!
//! The desktop prefers running pi's JavaScript entry point directly through
//! Node: npm's Windows `.cmd` shims cannot be spawned without a shell, and
//! spawning a shell just to find the real entry point adds quoting hazards.

use jcode_desktop_i18n::{tr, tr_fmt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiLaunch {
    pub program: PathBuf,
    pub prefix_args: Vec<String>,
}

impl PiLaunch {
    /// Resolve the pi executable from the environment or PATH.
    ///
    /// `PI_DESKTOP_PI` may name a `cli.js`, an executable, or an npm shim.
    pub fn resolve() -> Result<Self, String> {
        if let Some(explicit) = std::env::var_os("PI_DESKTOP_PI") {
            let path = PathBuf::from(explicit);
            if !path.as_os_str().is_empty() {
                return from_path(&path);
            }
        }
        if let Some(found) = find_on_path() {
            return from_path(&found);
        }
        Err(tr(concat!(
            "pi-gui needs the pi coding agent, but pi is not installed. Install it with: ",
            "npm install -g @earendil-works/pi-coding-agent — then restart pi-gui. ",
            "If pi is installed in a custom location, set PI_DESKTOP_PI to point at it.",
        ))
        .into())
    }
}

fn from_path(path: &Path) -> Result<PiLaunch, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "js" | "mjs" | "cjs" => Ok(PiLaunch {
            program: node_for(path),
            prefix_args: vec![path.to_string_lossy().into_owned()],
        }),
        "cmd" | "bat" => {
            let dir = path.parent().unwrap_or_else(|| Path::new("."));
            let cli = dir
                .join("node_modules")
                .join("@earendil-works")
                .join("pi-coding-agent")
                .join("dist")
                .join("bundle")
                .join("cli.js");
            if cli.is_file() {
                return Ok(PiLaunch {
                    program: node_for(path),
                    prefix_args: vec![cli.to_string_lossy().into_owned()],
                });
            }
            Err(tr_fmt(
                "could not locate pi's cli.js next to {}",
                &[&path.display().to_string()],
            ))
        }
        _ => Ok(PiLaunch {
            program: path.to_path_buf(),
            prefix_args: Vec::new(),
        }),
    }
}

fn node_for(pi_path: &Path) -> PathBuf {
    if let Some(explicit) = std::env::var_os("PI_DESKTOP_NODE") {
        let path = PathBuf::from(explicit);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    if let Some(dir) = pi_path.parent() {
        for name in ["node.exe", "node"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("node")
}

fn find_on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["pi.cmd", "pi.exe", "pi.bat", "pi"]
    } else {
        &["pi"]
    };
    for dir in std::env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
