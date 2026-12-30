//! Resolve how to start the `pi` coding agent in RPC mode.
//!
//! The desktop prefers running pi's JavaScript entry point directly through
//! Node: npm's Windows `.cmd` shims cannot be spawned without a shell, and
//! spawning a shell just to find the real entry point adds quoting hazards.
//!
//! Release packages ship pi and Node in a `pi` directory next to the
//! executable, so a fresh machine needs no npm install and no system Node.

use jcode_desktop_i18n::{tr, tr_fmt};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Subdirectory next to the executable holding the bundled pi agent and Node.
const BUNDLED_DIR: &str = "pi";
/// pi's bundled entry point inside the bundled directory (its `dist/bundle`).
const BUNDLED_CLI: &str = "bundle/cli.js";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiLaunch {
    pub program: PathBuf,
    pub prefix_args: Vec<String>,
}

impl PiLaunch {
    /// Resolve the pi executable.
    ///
    /// Order: `PI_DESKTOP_PI`, then the pi bundled next to the executable, then
    /// pi on `PATH`. `PI_DESKTOP_PI` may name a `cli.js`, an executable, or an
    /// npm shim.
    pub fn resolve() -> Result<Self, String> {
        resolve_with(bundled_root().as_deref(), env_path("PI_DESKTOP_PI"))
    }
}

fn resolve_with(bundled: Option<&Path>, explicit: Option<PathBuf>) -> Result<PiLaunch, String> {
    if let Some(path) = explicit {
        return from_path(bundled, &path);
    }
    if let Some(cli) = bundled.and_then(bundled_cli) {
        return from_path(bundled, &cli);
    }
    if let Some(found) = find_on_path() {
        return from_path(bundled, &found);
    }
    Err(tr(concat!(
        "copie needs the pi coding agent, but pi is not installed. Install it with: ",
        "npm install -g @earendil-works/pi-coding-agent — then restart copie. ",
        "If pi is installed in a custom location, set PI_DESKTOP_PI to point at it.",
    ))
    .into())
}

/// The `pi` directory shipped beside the running executable.
fn bundled_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join(BUNDLED_DIR);
    dir.is_dir().then_some(dir)
}

fn bundled_cli(bundled: &Path) -> Option<PathBuf> {
    let cli = bundled.join(BUNDLED_CLI);
    cli.is_file().then_some(cli)
}

fn bundled_node(bundled: &Path) -> Option<PathBuf> {
    ["node.exe", "node"]
        .into_iter()
        .map(|name| bundled.join(name))
        .find(|candidate| candidate.is_file())
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn from_path(bundled: Option<&Path>, path: &Path) -> Result<PiLaunch, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "js" | "mjs" | "cjs" => Ok(PiLaunch {
            program: node_for(bundled, path),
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
                    program: node_for(bundled, path),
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

fn node_for(bundled: Option<&Path>, pi_path: &Path) -> PathBuf {
    if let Some(explicit) = env_path("PI_DESKTOP_NODE") {
        return explicit;
    }
    if let Some(node) = bundled.and_then(bundled_node) {
        return node;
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
    find_in_path(std::env::var_os("PATH").as_deref())
}

fn find_in_path(path: Option<&OsStr>) -> Option<PathBuf> {
    let path = path?;
    let names: &[&str] = if cfg!(windows) {
        &["pi.cmd", "pi.exe", "pi.bat", "pi"]
    } else {
        &["pi"]
    };
    for dir in std::env::split_paths(path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled_fixture(root: &Path, node: &str) {
        let bundle = root.join(BUNDLED_DIR);
        let cli = bundle.join(BUNDLED_CLI);
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, "// pi").unwrap();
        std::fs::write(bundle.join(node), "node").unwrap();
    }

    #[test]
    fn bundled_pi_and_node_are_used_without_env_or_path() {
        let root = tempfile::tempdir().unwrap();
        bundled_fixture(root.path(), if cfg!(windows) { "node.exe" } else { "node" });
        let bundled = root.path().join(BUNDLED_DIR);
        let launch = resolve_with(Some(&bundled), None).unwrap();
        assert_eq!(launch.program, bundled.join(if cfg!(windows) { "node.exe" } else { "node" }));
        assert_eq!(
            launch.prefix_args,
            vec![bundled.join(BUNDLED_CLI).to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn explicit_pi_override_still_wins_over_the_bundle() {
        let root = tempfile::tempdir().unwrap();
        bundled_fixture(root.path(), if cfg!(windows) { "node.exe" } else { "node" });
        let bundled = root.path().join(BUNDLED_DIR);
        let explicit = root.path().join("custom/cli.js");
        std::fs::create_dir_all(explicit.parent().unwrap()).unwrap();
        std::fs::write(&explicit, "// pi").unwrap();
        let launch = resolve_with(Some(&bundled), Some(explicit.clone())).unwrap();
        assert_eq!(launch.prefix_args, vec![explicit.to_string_lossy().into_owned()]);
        // The bundled Node still runs the overridden script.
        assert_eq!(launch.program, bundled.join(if cfg!(windows) { "node.exe" } else { "node" }));
    }

    #[test]
    fn path_pi_is_the_fallback_when_no_bundle_is_present() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(windows) { "pi.cmd" } else { "pi" };
        let pi = dir.join(name);
        std::fs::write(&pi, "").unwrap();
        let found = find_in_path(Some(dir.as_os_str())).unwrap();
        assert_eq!(found, pi);
        assert!(find_in_path(None).is_none());
    }
}
