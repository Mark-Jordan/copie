//! Public pi-gui release status, plus the legacy jcode updater state that
//! macOS registers Sparkle callbacks into.
//!
//! pi-gui checks for updates by reading the latest public GitHub release of
//! `Mark-Jordan/pi-gui`. That check is read-only: it never downloads, installs,
//! or relaunches anything, and `update_entry::updates_enabled()` keeps the old
//! jcode installer (which would install jcode-desktop) switched off.

#[cfg(target_os = "linux")]
mod linux;
mod packaged;

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock};

/// Tests run in parallel and render workspace headers whose width follows
/// this state. Each test thread gets its own copy so one test's update state
/// never changes another test's layout.
#[cfg(test)]
macro_rules! per_test_thread {
    ($ty:ty, $init:expr) => {{
        thread_local! {
            static CELL: &'static Mutex<$ty> = Box::leak(Box::new(Mutex::new($init)));
        }
        CELL.with(|cell| *cell)
    }};
}

/// Public release availability, independent of installer/download state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ReleaseStatus {
    #[default]
    Unknown,
    Checking,
    /// Running release is equal to or newer than the latest public release.
    Current {
        latest: String,
    },
    Newer {
        version: String,
        /// The GitHub release page to open in the user's browser. pi-gui has
        /// no in-place installer, so this link is the only action.
        url: String,
    },
    Error {
        message: String,
    },
    /// A checkout build cannot claim to be a published release.
    Source,
}

fn release_state() -> &'static Mutex<ReleaseStatus> {
    #[cfg(test)]
    return per_test_thread!(ReleaseStatus, ReleaseStatus::Unknown);
    #[cfg(not(test))]
    {
        static STATE: OnceLock<Mutex<ReleaseStatus>> = OnceLock::new();
        STATE.get_or_init(|| Mutex::new(ReleaseStatus::Unknown))
    }
}

pub fn release_status() -> ReleaseStatus {
    release_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

fn store_release_status(next: ReleaseStatus) {
    *release_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = next;
    note_change();
}

/// How long the result of a check the user asked for stays visible.
pub const CHECK_FEEDBACK: std::time::Duration = std::time::Duration::from_secs(6);

#[derive(Clone, Copy, Default)]
struct Feedback {
    /// When the user last clicked to check.
    requested: Option<std::time::Instant>,
    /// When the release or update state last changed.
    changed: Option<std::time::Instant>,
}

fn feedback() -> &'static Mutex<Feedback> {
    #[cfg(test)]
    return per_test_thread!(Feedback, Feedback::default());
    #[cfg(not(test))]
    {
        static FEEDBACK: Mutex<Feedback> = Mutex::new(Feedback {
            requested: None,
            changed: None,
        });
        &FEEDBACK
    }
}

fn note_change() {
    feedback()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .changed = Some(std::time::Instant::now());
}

/// Record that the user asked to check, so the UI shows its progress and result.
pub fn note_user_check() {
    let now = std::time::Instant::now();
    *feedback().lock().unwrap_or_else(|error| error.into_inner()) = Feedback {
        requested: Some(now),
        changed: Some(now),
    };
}

/// Whether a check the user asked for is still running or its result is
/// still fresh enough to show beside the version.
pub fn user_check_visible() -> bool {
    let Feedback { requested, changed } =
        *feedback().lock().unwrap_or_else(|error| error.into_inner());
    let Some(requested) = requested else {
        return false;
    };
    if release_status() == ReleaseStatus::Checking || current().is_busy() {
        return true;
    }
    let settled = changed.map_or(requested, |changed| changed.max(requested));
    settled.elapsed() < CHECK_FEEDBACK
}

/// Whether this process runs from a Cargo checkout rather than an install.
pub fn is_source_build() -> bool {
    static SOURCE: OnceLock<bool> = OnceLock::new();
    *SOURCE.get_or_init(source_build)
}

#[cfg(test)]
pub fn set_release_status(next: ReleaseStatus) {
    store_release_status(next);
}

fn source_build() -> bool {
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(checkout) = manifest.parent().and_then(std::path::Path::parent) else {
        return false;
    };
    #[cfg(target_os = "linux")]
    {
        linux::source_executable(&executable, checkout)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let Ok(relative) = executable.strip_prefix(checkout.join("target")) else {
            return false;
        };
        let components: Vec<_> = relative.iter().collect();
        checkout.join("Cargo.toml").is_file()
            && match components.as_slice() {
                [profile, binary] | [_, profile, binary] => {
                    (*profile == "debug" || *profile == "release")
                        && matches!(
                            binary.to_str(),
                            Some(
                                "jcode-desktop"
                                    | "jcode-desktop.exe"
                                    | "pi-gui"
                                    | "pi-gui.exe"
                            )
                        )
                }
                _ => false,
            }
    }
}

/// pi-gui publishes releases from its own GitHub repository. The check reads
/// that public metadata and nothing else: no assets, no installer, no writes.
pub const RELEASES_API: &str = "https://api.github.com/repos/Mark-Jordan/pi-gui/releases/latest";
/// Where a release is downloaded, used when the payload omits `html_url`.
pub const RELEASES_PAGE: &str = "https://github.com/Mark-Jordan/pi-gui/releases/latest";
const FEED_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const FEED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const FEED_USER_AGENT: &str = "pi-gui-release-check";
/// The release payload is a few kilobytes. Refuse anything absurd.
const FEED_LIMIT: u64 = 512 * 1024;

/// The newest public pi-gui release.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LatestRelease {
    pub version: semver::Version,
    /// The release page, opened in the user's browser to download it.
    pub url: String,
}

/// Why a release lookup failed, in terms a user can act on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FeedError {
    /// No usable path to GitHub: offline, DNS, TLS, or a timeout.
    Offline,
    /// GitHub answered but refused the request, usually rate limiting.
    Refused { status: u16 },
    /// GitHub answered with something that is not release metadata.
    Unexpected,
}

impl FeedError {
    /// One friendly sentence. Never a stack trace and never a system dialog.
    pub fn message(&self) -> String {
        match self {
            Self::Offline => crate::i18n::tr(
                "Could not reach the update server. Check your connection and try again.",
            )
            .into(),
            Self::Refused { .. } => crate::i18n::tr(
                "The update server is temporarily unavailable. Try again later.",
            )
            .into(),
            Self::Unexpected => {
                crate::i18n::tr("The update server returned an unexpected response.").into()
            }
        }
    }
}

/// Parse a release version written either as `0.9.0` or `v0.9.0`. Build
/// metadata is kept in the value but never affects precedence.
pub fn parse_release_version(text: &str) -> Option<semver::Version> {
    let text = text.trim();
    let text = text
        .strip_prefix('v')
        .or_else(|| text.strip_prefix('V'))
        .unwrap_or(text);
    semver::Version::parse(text).ok()
}

/// Read a GitHub `releases/latest` payload. Pure, so tests need no network.
pub fn parse_latest_release(body: &str) -> Result<LatestRelease, FeedError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|_| FeedError::Unexpected)?;
    let tag = value
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or(FeedError::Unexpected)?;
    let version = parse_release_version(tag).ok_or(FeedError::Unexpected)?;
    let url = value
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .filter(|url| url.starts_with("https://"))
        .unwrap_or(RELEASES_PAGE)
        .to_owned();
    Ok(LatestRelease { version, url })
}

/// Blocking metadata read. Runs on the release-check worker thread, never on
/// the render thread, and gives up after [`FEED_TIMEOUT`].
fn fetch_latest_release() -> Result<LatestRelease, FeedError> {
    use std::io::Read;

    let client = reqwest::blocking::Client::builder()
        .user_agent(FEED_USER_AGENT)
        .connect_timeout(FEED_CONNECT_TIMEOUT)
        .timeout(FEED_TIMEOUT)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|_| FeedError::Offline)?;
    let response = client
        .get(RELEASES_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .map_err(|_| FeedError::Offline)?;
    let status = response.status();
    if !status.is_success() {
        return Err(FeedError::Refused {
            status: status.as_u16(),
        });
    }
    let mut bytes = Vec::new();
    response
        .take(FEED_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| FeedError::Offline)?;
    if bytes.len() as u64 > FEED_LIMIT {
        return Err(FeedError::Unexpected);
    }
    let body = String::from_utf8(bytes).map_err(|_| FeedError::Unexpected)?;
    parse_latest_release(&body)
}

/// Turn a finished lookup into the state the UI renders. Split out so tests
/// can exercise every outcome without touching the network.
pub(crate) fn settle_release(result: Result<LatestRelease, FeedError>) -> ReleaseStatus {
    match result {
        Ok(release) => compare_release(env!("JCODE_DESKTOP_VERSION"), &release).unwrap_or_else(|_| {
            ReleaseStatus::Error {
                message: crate::i18n::tr(
                    "Could not compare this build's version with the latest release.",
                )
                .into(),
            }
        }),
        Err(error) => ReleaseStatus::Error {
            message: error.message(),
        },
    }
}

/// What a finished check means to the user, in one sentence. `None` while a
/// check is still running, so the pill and `/update` agree on every outcome.
pub fn release_outcome_message(status: &ReleaseStatus) -> Option<String> {
    Some(match status {
        ReleaseStatus::Unknown | ReleaseStatus::Checking => return None,
        ReleaseStatus::Current { .. } => crate::i18n::tr_fmt(
            "Up to date · v{}",
            &[crate::update_entry::RELEASE_VERSION],
        ),
        ReleaseStatus::Newer { version, url } => crate::i18n::tr_fmt(
            "New version v{} is available. Download it from {}",
            &[version, url],
        ),
        ReleaseStatus::Error { message } => message.clone(),
        ReleaseStatus::Source => {
            crate::i18n::tr("Could not determine the latest pi-gui release.").into()
        }
    })
}

fn compare_release(running: &str, latest: &LatestRelease) -> anyhow::Result<ReleaseStatus> {
    let running = parse_release_version(running)
        .ok_or_else(|| anyhow::anyhow!("invalid running version {running:?}"))?;
    // Build metadata does not affect SemVer precedence.
    Ok(if latest.version.cmp_precedence(&running).is_gt() {
        ReleaseStatus::Newer {
            version: latest.version.to_string(),
            url: latest.url.clone(),
        }
    } else {
        ReleaseStatus::Current {
            latest: latest.version.to_string(),
        }
    })
}

fn fixture_release_status(value: &str) -> ReleaseStatus {
    match value {
        "current" => ReleaseStatus::Current {
            latest: crate::build_info::VERSION.into(),
        },
        "newer" => ReleaseStatus::Newer {
            version: "0.2.0-beta.1".into(),
            url: RELEASES_PAGE.into(),
        },
        "checking" => ReleaseStatus::Checking,
        "error" => ReleaseStatus::Error {
            message: crate::i18n::tr("Could not reach the release server").into(),
        },
        "source" => ReleaseStatus::Source,
        _ => ReleaseStatus::Unknown,
    }
}

/// Safe to call from every render. Only the first call starts a read-only worker.
/// This never invokes request_now, Sparkle, an installer, or a source rebuild.
/// UI rendering observes completion via release_status, with no host ABI changes.
pub fn ensure_release_check() {
    let mut state = release_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if *state != ReleaseStatus::Unknown {
        return;
    }
    if crate::harness::screenshot_mode() {
        // Offline screenshots must never contact the network, except the
        // automatic-update acceptance test, which opts in to the live channel.
        if std::env::var_os("JCODE_DESKTOP_LIVE_UPDATE_TEST").is_some() && packaged::supported() {
            *state = ReleaseStatus::Checking;
            drop(state);
            report_active();
            packaged::schedule();
            return;
        }
        *state = fixture_release_status(
            &std::env::var("JCODE_DESKTOP_SCREENSHOT_RELEASE_STATUS")
                .unwrap_or_else(|_| "source".into()),
        );
        drop(state);
        // Preview the inline result of clicking the version pill.
        if std::env::var_os("JCODE_DESKTOP_SCREENSHOT_UPDATE_CLICKED").is_some() {
            note_user_check();
        }
        return;
    }
    // Render tests run from Cargo test executables, not a packaged release.
    // Never let a unit test start external network work.
    if cfg!(test) || is_source_build() || !crate::update_entry::updates_enabled() {
        *state = ReleaseStatus::Source;
        return;
    }
    *state = ReleaseStatus::Checking;
    drop(state);
    note_change();
    report_active();
    // Packaged builds without Sparkle download updates on their own, the same
    // way Sparkle does on macOS.
    if CHECK_NOW.load(Ordering::Acquire).is_null() && packaged::supported() {
        packaged::schedule();
    }
    spawn_release_check();
}

/// A release check the user asked for: click the version pill, pick
/// "Check for Updates…", or type `/update`. Unlike the automatic check this
/// also runs in source builds, so a checkout can see whether a newer release
/// exists. It never installs, downloads, or rebuilds anything.
pub fn check_release_now() {
    {
        let mut state = release_state()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if *state == ReleaseStatus::Checking {
            return;
        }
        if cfg!(test) {
            // Never touch the network from tests.
            *state = ReleaseStatus::Checking;
            drop(state);
            note_change();
            return;
        }
        if crate::harness::screenshot_mode() {
            // Offline screenshots resolve to their fixture instead.
            *state = fixture_release_status(
                &std::env::var("JCODE_DESKTOP_SCREENSHOT_RELEASE_STATUS")
                    .unwrap_or_else(|_| "current".into()),
            );
            drop(state);
            note_change();
            return;
        }
        *state = ReleaseStatus::Checking;
    }
    note_change();
    spawn_release_check();
}

/// Read the latest pi-gui release on a worker thread, so a slow or unreachable
/// GitHub never blocks rendering. The result lands in the shared state the
/// pill and `/update` read.
fn spawn_release_check() {
    if let Err(error) = std::thread::Builder::new()
        .name("pi-gui-release-check".into())
        .spawn(|| {
            let result = std::panic::catch_unwind(fetch_latest_release).unwrap_or_else(|_| {
                Err(FeedError::Unexpected)
            });
            store_release_status(settle_release(result));
        })
    {
        store_release_status(ReleaseStatus::Error {
            message: crate::i18n::tr_fmt(
                "Could not start release checker: {}",
                &[&error.to_string()],
            ),
        });
    }
}

/// Anonymous fleet version telemetry for a packaged build: at most once per day
/// per version, honoring the user's telemetry opt-out. This is how we measure
/// whether a release actually reaches users.
fn report_active() {
    if !crate::update_entry::updates_enabled() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("desktop-active".into())
        .spawn(|| {
            jcode_base::telemetry::record_desktop_active(crate::update_entry::RELEASE_VERSION)
        });
}

/// Forget the cached release result so the next render checks again.
/// An in-flight check is left alone.
pub fn recheck_release() {
    let mut state = release_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if *state != ReleaseStatus::Checking {
        *state = ReleaseStatus::Unknown;
    }
}

/// What the updater is doing right now, in the user's terms.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum UpdateState {
    /// Nothing to say: the app is current, or has not looked yet.
    #[default]
    Idle,
    /// A Linux request completed without forcibly restarting the user's work.
    Finished { message: String },
    /// A recoverable error. A subsequent `/update` retries the operation.
    Failed { message: String },
    /// A scheduled or user-requested check is in flight.
    Checking,
    /// A newer build exists and Sparkle is fetching it.
    Available { version: String },
    /// The download is staged; the next launch runs the new build.
    ReadyToRestart { version: String },
}

impl UpdateState {
    /// The chip's text. `None` means the chip should not paint at all, which
    /// keeps the quiet case genuinely quiet.
    pub fn label(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Finished { .. } => {
                Some(crate::i18n::tr("desktop update status · see result").into())
            }
            Self::Failed { .. } => Some(
                crate::i18n::tr("desktop update failed · see /update result").into(),
            ),
            Self::Checking => Some(crate::i18n::tr("checking for updates").to_owned()),
            Self::Available { version } => {
                Some(crate::i18n::tr_fmt("downloading {}", &[version]))
            }
            Self::ReadyToRestart { version } => {
                Some(crate::i18n::tr_fmt("{} ready · restart", &[version]))
            }
        }
    }

    /// Whether this state is still in motion. Finished work stops animating so
    /// a permanently pulsing chip never becomes background noise.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Available { .. })
    }

    /// Restarting is the only action the user can usefully take from the chip.
    pub fn is_actionable(&self) -> bool {
        matches!(self, Self::ReadyToRestart { .. })
    }
}

fn state() -> &'static Mutex<UpdateState> {
    #[cfg(test)]
    return per_test_thread!(UpdateState, UpdateState::Idle);
    #[cfg(not(test))]
    {
        static STATE: OnceLock<Mutex<UpdateState>> = OnceLock::new();
        STATE.get_or_init(|| Mutex::new(UpdateState::Idle))
    }
}

/// The updater's current state, for the render path.
pub fn current() -> UpdateState {
    state()
        .lock()
        .map(|state| state.clone())
        .unwrap_or_default()
}

/// Record a new state. Used by the Objective-C delegate and by tests.
pub fn set(next: UpdateState) {
    if let Ok(mut state) = state().lock() {
        *state = next;
    }
    note_change();
}

/// Numeric mirror of [`UpdateState`], shared with `updater_bootstrap.m`.
/// Keep these values in sync with the `JcodeUpdate*` constants there.
pub const STATE_IDLE: u32 = 0;
pub const STATE_CHECKING: u32 = 1;
pub const STATE_AVAILABLE: u32 = 2;
pub const STATE_READY: u32 = 3;

/// Called by the macOS updater bootstrap whenever Sparkle changes state.
///
/// # Safety
/// `version` must be null or a valid NUL-terminated C string that stays valid
/// for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jcode_update_report(state: u32, version: *const c_char) {
    let version = if version.is_null() {
        String::new()
    } else {
        // SAFETY: the caller passes a non-null, NUL-terminated version string valid for this call, checked above for null.
        unsafe { CStr::from_ptr(version) }
            .to_string_lossy()
            .into_owned()
    };
    set(from_parts(state, version));
}

/// Translate the C-level report into the typed state. Split out so a test can
/// exercise the mapping without constructing C strings.
pub(crate) fn from_parts(state: u32, version: String) -> UpdateState {
    let version = if version.trim().is_empty() {
        crate::i18n::tr("a new version").to_owned()
    } else {
        version
    };
    match state {
        STATE_CHECKING => UpdateState::Checking,
        STATE_AVAILABLE => UpdateState::Available { version },
        STATE_READY => UpdateState::ReadyToRestart { version },
        _ => UpdateState::Idle,
    }
}

/// Entry point registered by the platform layer to relaunch into the staged
/// update. Stored as a raw pointer so this crate never links against Sparkle.
static CHECK_NOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static INSTALL_NOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Result of asking the platform updater to act now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateRequest {
    Checking,
    AlreadyChecking,
    Downloading,
    Restarting,
    Unavailable,
}

/// Called by the macOS updater bootstrap once Sparkle is live.
///
/// # Safety
/// Both arguments must be valid `extern "C" fn()` pointers that stay valid for
/// the lifetime of the process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jcode_update_register_actions(
    check_now: extern "C" fn(),
    install_now: extern "C" fn(),
) {
    CHECK_NOW.store(check_now as *mut c_void, Ordering::Release);
    INSTALL_NOW.store(install_now as *mut c_void, Ordering::Release);
}

fn call_action(action: &AtomicPtr<c_void>) -> bool {
    let pointer = action.load(Ordering::Acquire);
    if pointer.is_null() {
        return false;
    }
    // Safety: only `jcode_update_register_actions` stores these pointers, and
    // it requires `extern "C" fn()` values valid for the process lifetime.
    let action: extern "C" fn() = unsafe { std::mem::transmute(pointer) };
    action();
    true
}

/// Check for an update, continue an active download, or install a staged build.
/// This is the single entry point used by `/update`.
pub fn request_now() -> UpdateRequest {
    if !cfg!(test) && !crate::update_entry::updates_enabled() {
        return UpdateRequest::Unavailable;
    }
    // Claim the request before calling the platform. Callbacks may complete
    // synchronously, so setting Checking afterwards loses their final result.
    let previous = {
        let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
        match &*state {
            UpdateState::Checking => return UpdateRequest::AlreadyChecking,
            UpdateState::Available { .. } => return UpdateRequest::Downloading,
            UpdateState::ReadyToRestart { .. } => {
                drop(state);
                return if install_now() {
                    UpdateRequest::Restarting
                } else {
                    UpdateRequest::Unavailable
                };
            }
            _ => std::mem::replace(&mut *state, UpdateState::Checking),
        }
    };
    if call_action(&CHECK_NOW) {
        return UpdateRequest::Checking;
    }
    #[cfg(all(target_os = "linux", not(test)))]
    if linux::is_source_checkout() {
        let _ = previous;
        linux::start();
        return UpdateRequest::Checking;
    }
    #[cfg(not(test))]
    if packaged::supported() {
        let _ = previous;
        packaged::start();
        return UpdateRequest::Checking;
    }
    set(previous);
    UpdateRequest::Unavailable
}

/// Ask the platform updater to install the staged build and relaunch.
/// Returns whether an installer was actually available to call.
pub fn install_now() -> bool {
    call_action(&INSTALL_NOW) || (!cfg!(test) && packaged::install_now())
}

#[cfg(test)]
pub(crate) fn clear_test_actions() {
    CHECK_NOW.store(std::ptr::null_mut(), Ordering::Release);
    INSTALL_NOW.store(std::ptr::null_mut(), Ordering::Release);
    set(UpdateState::Idle);
    *feedback().lock().unwrap_or_else(|error| error.into_inner()) = Feedback::default();
}

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(version: &str) -> LatestRelease {
        LatestRelease {
            version: semver::Version::parse(version).unwrap(),
            url: format!("https://github.com/Mark-Jordan/pi-gui/releases/tag/v{version}"),
        }
    }

    #[test]
    fn release_comparison_respects_numeric_beta_and_stable_precedence() {
        for (running, latest, newer) in [
            ("0.1.0-beta.9", "0.1.0-beta.10", true),
            ("0.1.0-beta.10", "0.1.0-beta.9", false),
            ("0.1.0-beta.10", "0.1.0-beta.10", false),
            ("0.1.0-beta.99", "0.1.0", true),
            ("0.1.0", "0.1.0-beta.99", false),
            ("0.1.0+local", "0.1.0", false),
            ("0.2.0", "0.1.0", false),
            ("0.3.0-dev.9", "0.3.0-dev.10", true),
            ("0.3.0-dev.10", "0.3.0", true),
            ("0.3.0-dev.10", "0.2.1", false),
        ] {
            let status = compare_release(running, &self::latest(latest)).unwrap();
            assert_eq!(
                matches!(status, ReleaseStatus::Newer { .. }),
                newer,
                "{running} versus {latest}"
            );
        }
        assert!(compare_release("not a version", &latest("1.0.0")).is_err());
    }

    #[test]
    fn a_newer_release_carries_the_page_to_download_it() {
        let status = compare_release("0.9.0", &latest("1.0.0")).unwrap();
        assert_eq!(
            status,
            ReleaseStatus::Newer {
                version: "1.0.0".into(),
                url: "https://github.com/Mark-Jordan/pi-gui/releases/tag/v1.0.0".into(),
            }
        );
        let status = compare_release("0.9.0", &latest("0.9.0")).unwrap();
        assert_eq!(
            status,
            ReleaseStatus::Current {
                latest: "0.9.0".into()
            }
        );
    }

    #[test]
    fn running_versions_parse_with_or_without_a_v_prefix() {
        for running in ["0.9.0", "v0.9.0", "V0.9.0", " 0.9.0 "] {
            assert_eq!(
                parse_release_version(running),
                Some(semver::Version::new(0, 9, 0)),
                "{running}"
            );
            assert_eq!(
                compare_release(running, &latest("0.9.0")).unwrap(),
                ReleaseStatus::Current {
                    latest: "0.9.0".into()
                }
            );
        }
        assert_eq!(parse_release_version("v0.10.0-rc.2"), Some(semver::Version::parse("0.10.0-rc.2").unwrap()));
        assert_eq!(parse_release_version("nightly"), None);
        assert_eq!(parse_release_version(""), None);
    }

    #[test]
    fn the_latest_release_payload_yields_a_version_and_a_download_page() {
        let release = parse_latest_release(
            r#"{"tag_name":"v1.2.3","html_url":"https://github.com/Mark-Jordan/pi-gui/releases/tag/v1.2.3","assets":[]}"#,
        )
        .unwrap();
        assert_eq!(release.version, semver::Version::new(1, 2, 3));
        assert_eq!(
            release.url,
            "https://github.com/Mark-Jordan/pi-gui/releases/tag/v1.2.3"
        );
        // A payload without a usable page still points somewhere real.
        let release = parse_latest_release(r#"{"tag_name":"1.2.3","html_url":"javascript:x"}"#).unwrap();
        assert_eq!(release.url, RELEASES_PAGE);
        // Anything that is not release metadata is a failure, never a guess.
        assert_eq!(parse_latest_release("{}"), Err(FeedError::Unexpected));
        assert_eq!(
            parse_latest_release(r#"{"tag_name":"nightly"}"#),
            Err(FeedError::Unexpected)
        );
        assert_eq!(parse_latest_release("<html>"), Err(FeedError::Unexpected));
    }

    #[test]
    fn every_lookup_failure_becomes_a_friendly_message() {
        for error in [
            FeedError::Offline,
            FeedError::Refused { status: 403 },
            FeedError::Unexpected,
        ] {
            let status = settle_release(Err(error.clone()));
            let ReleaseStatus::Error { message } = status else {
                panic!("{error:?} must not claim the build is current");
            };
            assert_eq!(message, error.message());
            assert!(!message.is_empty());
        }
        assert!(
            release_outcome_message(&settle_release(Err(FeedError::Offline)))
                .unwrap()
                .contains("Could not reach the update server")
        );
    }

    #[test]
    fn a_settled_lookup_reports_current_or_newer_without_a_network() {
        let running = env!("JCODE_DESKTOP_VERSION");
        assert_eq!(
            settle_release(Ok(LatestRelease {
                version: parse_release_version(running).unwrap(),
                url: RELEASES_PAGE.into(),
            })),
            ReleaseStatus::Current {
                latest: parse_release_version(running).unwrap().to_string()
            }
        );
        let newer = settle_release(Ok(latest("99.0.0")));
        assert_eq!(
            newer,
            ReleaseStatus::Newer {
                version: "99.0.0".into(),
                url: "https://github.com/Mark-Jordan/pi-gui/releases/tag/v99.0.0".into(),
            }
        );
        assert_eq!(
            release_outcome_message(&newer).unwrap(),
            format!(
                "New version v99.0.0 is available. Download it from {}",
                "https://github.com/Mark-Jordan/pi-gui/releases/tag/v99.0.0"
            )
        );
    }

    #[test]
    fn a_finished_check_tells_the_user_which_version_they_run() {
        let running = env!("JCODE_DESKTOP_VERSION");
        assert_eq!(
            release_outcome_message(&ReleaseStatus::Current {
                latest: running.into()
            }),
            Some(format!("Up to date · v{running}"))
        );
        assert_eq!(release_outcome_message(&ReleaseStatus::Checking), None);
        assert_eq!(release_outcome_message(&ReleaseStatus::Unknown), None);
        assert_eq!(
            release_outcome_message(&ReleaseStatus::Error {
                message: "offline".into()
            }),
            Some("offline".into())
        );
        assert!(release_outcome_message(&ReleaseStatus::Source).is_some());
    }

    #[test]
    fn release_status_is_independent_and_render_checks_do_not_repeat_or_install() {
        let _guard = test_lock();
        static CALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        extern "C" fn unexpected() {
            CALLED.store(true, Ordering::Release);
        }
        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe { jcode_update_register_actions(unexpected, unexpected) };
        set(UpdateState::Idle);
        for status in [
            ReleaseStatus::Checking,
            ReleaseStatus::Current {
                latest: "0.1.0".into(),
            },
            ReleaseStatus::Newer {
                version: "0.2.0".into(),
                url: RELEASES_PAGE.into(),
            },
            ReleaseStatus::Error {
                message: "offline".into(),
            },
            ReleaseStatus::Source,
        ] {
            set_release_status(status.clone());
            ensure_release_check();
            ensure_release_check();
            assert_eq!(release_status(), status);
            assert_eq!(current(), UpdateState::Idle);
        }
        assert!(
            !CALLED.load(Ordering::Acquire),
            "release check invoked an updater action"
        );
        clear_test_actions();
        set_release_status(ReleaseStatus::Unknown);
    }

    #[test]
    fn offline_release_fixtures_cover_all_visible_states() {
        assert!(matches!(
            fixture_release_status("current"),
            ReleaseStatus::Current { .. }
        ));
        assert!(matches!(
            fixture_release_status("newer"),
            ReleaseStatus::Newer { .. }
        ));
        assert!(matches!(
            fixture_release_status("error"),
            ReleaseStatus::Error { .. }
        ));
        assert_eq!(fixture_release_status("checking"), ReleaseStatus::Checking);
        assert_eq!(fixture_release_status("source"), ReleaseStatus::Source);
    }

    #[test]
    fn synchronous_check_completion_is_not_overwritten() {
        let _guard = test_lock();
        extern "C" fn complete() {
            set(UpdateState::Finished {
                message: "Already current".into(),
            });
        }
        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe { jcode_update_register_actions(complete, complete) };
        set(UpdateState::Idle);
        assert_eq!(request_now(), UpdateRequest::Checking);
        assert!(matches!(current(), UpdateState::Finished { .. }));
        CHECK_NOW.store(std::ptr::null_mut(), Ordering::Release);
        INSTALL_NOW.store(std::ptr::null_mut(), Ordering::Release);
        set(UpdateState::Idle);
    }

    #[test]
    fn terminal_linux_states_are_visible_and_not_actionable() {
        for state in [
            UpdateState::Finished {
                message: "Restart when ready".into(),
            },
            UpdateState::Failed {
                message: "Network unavailable".into(),
            },
        ] {
            assert!(state.label().is_some());
            assert!(!state.is_busy());
            assert!(!state.is_actionable());
        }
    }

    #[test]
    fn a_quiet_updater_paints_nothing() {
        assert_eq!(UpdateState::Idle.label(), None);
        assert!(!UpdateState::Idle.is_busy());
        assert!(!UpdateState::Idle.is_actionable());
    }

    #[test]
    fn each_working_state_explains_itself_and_animates() {
        let checking = UpdateState::Checking;
        assert_eq!(checking.label().as_deref(), Some("checking for updates"));
        assert!(checking.is_busy());

        let available = UpdateState::Available {
            version: "0.1.0-beta.15".to_owned(),
        };
        assert_eq!(
            available.label().as_deref(),
            Some("downloading 0.1.0-beta.15")
        );
        assert!(available.is_busy());
        assert!(!available.is_actionable());
    }

    #[test]
    fn a_staged_update_stops_animating_and_offers_the_restart() {
        let ready = UpdateState::ReadyToRestart {
            version: "0.1.0-beta.15".to_owned(),
        };
        assert_eq!(
            ready.label().as_deref(),
            Some("0.1.0-beta.15 ready · restart")
        );
        assert!(!ready.is_busy(), "a finished download should stop pulsing");
        assert!(ready.is_actionable());
    }

    #[test]
    fn the_c_report_maps_onto_the_typed_state() {
        assert_eq!(from_parts(STATE_IDLE, String::new()), UpdateState::Idle);
        assert_eq!(
            from_parts(STATE_CHECKING, String::new()),
            UpdateState::Checking
        );
        assert_eq!(
            from_parts(STATE_AVAILABLE, "0.1.0-beta.15".to_owned()),
            UpdateState::Available {
                version: "0.1.0-beta.15".to_owned()
            }
        );
        assert_eq!(
            from_parts(STATE_READY, "0.1.0-beta.15".to_owned()),
            UpdateState::ReadyToRestart {
                version: "0.1.0-beta.15".to_owned()
            }
        );
    }

    #[test]
    fn a_version_less_report_still_reads_as_a_sentence() {
        // Sparkle can omit a display version string. The chip must not render
        // "downloading " with a dangling space.
        assert_eq!(
            from_parts(STATE_AVAILABLE, "   ".to_owned())
                .label()
                .as_deref(),
            Some("downloading a new version")
        );
    }

    #[test]
    fn reporting_through_the_c_abi_updates_what_the_ui_reads() {
        let _guard = test_lock();
        let version = std::ffi::CString::new("0.1.0-beta.15").unwrap();
        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe { jcode_update_report(STATE_READY, version.as_ptr()) };
        assert_eq!(
            current(),
            UpdateState::ReadyToRestart {
                version: "0.1.0-beta.15".to_owned()
            }
        );
        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe { jcode_update_report(STATE_IDLE, std::ptr::null()) };
        assert_eq!(current(), UpdateState::Idle);
    }

    #[test]
    fn a_registered_installer_is_invoked_and_reported() {
        let _guard = test_lock();
        // Source builds and tests have no Sparkle framework, so the chip must
        // report "nothing to run" rather than crashing. Once the platform
        // registers an entry point, clicking must actually reach it.
        static CALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        extern "C" fn install() {
            CALLED.store(true, Ordering::Release);
        }

        assert!(
            INSTALL_NOW.load(Ordering::Acquire).is_null(),
            "no updater should be registered in a source build"
        );
        assert!(!install_now(), "an unregistered installer cannot run");

        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe { jcode_update_register_actions(install, install) };
        assert!(install_now(), "a registered installer should run");
        assert!(CALLED.load(Ordering::Acquire));

        INSTALL_NOW.store(std::ptr::null_mut(), Ordering::Release);
        CHECK_NOW.store(std::ptr::null_mut(), Ordering::Release);
    }

    #[test]
    fn update_request_checks_when_idle_and_installs_when_ready() {
        let _guard = test_lock();
        static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        extern "C" fn action() {
            CALLS.fetch_add(1, Ordering::AcqRel);
        }

        // SAFETY: the arguments are valid extern "C" callbacks or a NUL-terminated string (or null) that outlive the call, as the export requires.
        unsafe { jcode_update_register_actions(action, action) };
        set(UpdateState::Idle);
        assert_eq!(request_now(), UpdateRequest::Checking);
        assert_eq!(current(), UpdateState::Checking);
        assert_eq!(request_now(), UpdateRequest::AlreadyChecking);

        set(UpdateState::ReadyToRestart {
            version: "0.1.0-beta.16".to_owned(),
        });
        assert_eq!(request_now(), UpdateRequest::Restarting);
        assert_eq!(CALLS.load(Ordering::Acquire), 2);

        INSTALL_NOW.store(std::ptr::null_mut(), Ordering::Release);
        CHECK_NOW.store(std::ptr::null_mut(), Ordering::Release);
        set(UpdateState::Idle);
    }
}
