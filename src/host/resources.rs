use std::{
    collections::HashMap,
    ffi::c_void,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use copie_desktop_api::{
    ABI_VERSION, HOST_FAILED, HOST_OK, HostApi, TERMINAL_ENGINE_REPLIES, TerminalRead,
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const ROWS: u16 = 40;
const COLS: u16 = 120;
const MAX_REPLAY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    available_from: u64,
    closed: bool,
}

struct TerminalResource {
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    output: Arc<Mutex<Output>>,
    attachments: usize,
    process_id: Option<u32>,
    reported_cwd: Option<PathBuf>,
    last_cwd_check: Option<Instant>,
}

impl TerminalResource {
    /// Track the shell's real working directory without changing the host ABI.
    /// The host appends a private OSC 7 sequence to the output stream when it
    /// changes. Older UIs drain and ignore OSC; new UIs use it for the path
    /// header, git detection and completion.
    fn poll_working_directory(&mut self) {
        let Some(pid) = self.process_id else {
            return;
        };
        let now = Instant::now();
        if self
            .last_cwd_check
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_millis(180))
        {
            return;
        }
        self.last_cwd_check = Some(now);
        let Some(directory) = copie_desktop_sys::process_working_directory(pid) else {
            return;
        };
        if self.reported_cwd.as_deref() == Some(directory.as_path()) {
            return;
        }
        self.reported_cwd = Some(directory.clone());
        let mut output = self.output.lock().expect("terminal output poisoned");
        if output.closed {
            return;
        }
        output.bytes.extend_from_slice(b"\x1b]7;");
        output
            .bytes
            .extend_from_slice(encode_osc_path(&directory).as_bytes());
        output.bytes.push(0x07);
        if output.bytes.len() > MAX_REPLAY_BYTES {
            let remove = output.bytes.len() - MAX_REPLAY_BYTES;
            output.bytes.drain(..remove);
            output.available_from += remove as u64;
        }
    }
}

fn encode_osc_path(directory: &Path) -> String {
    let mut encoded = String::new();
    for &byte in directory.to_string_lossy().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'\\' | b':' | b'.' | b'-' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[derive(Default)]
struct Terminals {
    next_id: u64,
    resources: HashMap<u64, TerminalResource>,
}

#[derive(Default)]
pub struct HostState {
    snapshot: Mutex<Option<(u32, Vec<u8>)>>,
    terminals: Mutex<Terminals>,
    /// Host-owned harness bridge. It lives here, not in a UI generation, so a
    /// hot reload or a window swap never drops the last handle and stops every
    /// running pi session.
    pi_bridge: Mutex<Option<copie_desktop_harness::harness::Bridge>>,
}

impl HostState {
    pub fn api(&self) -> HostApi {
        HostApi {
            abi_version: ABI_VERSION,
            struct_size: size_of::<HostApi>() as u32,
            context: self as *const Self as *mut c_void,
            store_snapshot,
            terminal_create,
            terminal_write,
            terminal_read,
            terminal_resize,
            terminal_release,
            element_arena_context: gpui::ElementArenaContext::current(),
            pi_bridge_acquire,
        }
    }

    /// Stable address of the host-owned bridge, spawned on first use.
    pub fn pi_bridge_pointer(&self) -> *mut copie_desktop_harness::harness::Bridge {
        let mut slot = self.pi_bridge.lock().expect("pi bridge lock poisoned");
        slot.get_or_insert_with(|| copie_desktop_harness::harness::spawn_for_session(None, None))
            as *mut copie_desktop_harness::harness::Bridge
    }

    /// A clone of the host-owned bridge; dropping it never stops the workers.
    pub fn pi_bridge(&self) -> copie_desktop_harness::harness::Bridge {
        // SAFETY: the slot holds the bridge until `shutdown_pi_bridge` runs on
        // quit; the lock is released before cloning through the raw pointer so
        // the clone never re-enters the mutex.
        let pointer = self.pi_bridge_pointer();
        unsafe { (&*pointer).clone() }
    }

    /// Stop every pi worker on quit. Reloads keep the bridge; only leaving the
    /// process does not.
    pub fn shutdown_pi_bridge(&self) {
        let bridge = self
            .pi_bridge
            .lock()
            .expect("pi bridge lock poisoned")
            .take();
        if let Some(bridge) = bridge {
            bridge.send(copie_desktop_harness::harness::Command::Shutdown);
        }
    }

    pub fn clear_snapshot(&self) {
        *self.snapshot.lock().expect("snapshot lock poisoned") = None;
    }

    pub fn take_snapshot(&self) -> Option<(u32, Vec<u8>)> {
        self.snapshot.lock().expect("snapshot lock poisoned").take()
    }
}

fn state<'a>(context: *mut c_void) -> Option<&'a HostState> {
    // SAFETY: the context is the HostState pointer this host installed in its HostApi, which outlives every callback.
    unsafe { context.cast::<HostState>().as_ref() }
}

unsafe extern "C-unwind" fn pi_bridge_acquire(context: *mut c_void) -> *mut c_void {
    let Some(state) = state(context) else {
        return std::ptr::null_mut();
    };
    // SAFETY: the slot lives inside the host's HostState for the process
    // lifetime and is only cleared on app quit, after every UI is gone. The
    // plugin clones the bridge and never owns this pointer.
    state.pi_bridge_pointer().cast::<c_void>()
}

unsafe extern "C-unwind" fn store_snapshot(
    context: *mut c_void,
    data: *const u8,
    len: usize,
    schema: u32,
) -> i32 {
    let Some(state) = state(context) else {
        return HOST_FAILED;
    };
    if len != 0 && data.is_null() {
        return HOST_FAILED;
    }
    let bytes = if len == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller passes a pointer/length pair describing a readable buffer that stays alive for this call (ABI contract; null only with length 0 is handled by the caller).
        unsafe { std::slice::from_raw_parts(data, len) }.to_vec()
    };
    *state.snapshot.lock().expect("snapshot lock poisoned") = Some((schema, bytes));
    HOST_OK
}

unsafe extern "C-unwind" fn terminal_create(
    context: *mut c_void,
    requested_id: u64,
    working_dir: *const u8,
    working_dir_len: usize,
) -> u64 {
    let Some(state) = state(context) else {
        return 0;
    };
    let cwd = if working_dir_len == 0 {
        None
    } else if working_dir.is_null() {
        return 0;
    } else {
        // SAFETY: the caller passes a pointer/length pair describing a readable buffer that stays alive for this call (ABI contract; null only with length 0 is handled by the caller).
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(working_dir, working_dir_len) })
            .ok()
            .map(str::to_owned)
    };

    if requested_id != 0 {
        let mut terminals = state.terminals.lock().expect("terminal lock poisoned");
        if let Some(resource) = terminals.resources.get_mut(&requested_id) {
            resource.attachments += 1;
            return requested_id;
        }
        return 0;
    }

    let Ok(resource) = spawn_terminal(cwd.as_deref()) else {
        return 0;
    };
    let mut terminals = state.terminals.lock().expect("terminal lock poisoned");
    terminals.next_id = terminals.next_id.saturating_add(1).max(1);
    let id = terminals.next_id;
    terminals.resources.insert(id, resource);
    id
}

fn spawn_terminal(working_dir: Option<&str>) -> anyhow::Result<TerminalResource> {
    // The saved `[terminal] shell` decides which shell starts here. The UI only
    // renders the choice; the host owns the process, so the setting applies to
    // every new panel without restarting the app.
    let shell = copie_desktop_model::terminal_shell::resolve_configured();
    let mut command = CommandBuilder::new(shell.program.clone());
    for arg in &shell.args {
        command.arg(arg);
    }
    command.env("TERM", "xterm-256color");
    command.env("TERM_PROGRAM", "copie");
    command.env("COLORTERM", "truecolor");
    if let Some(dir) = working_dir {
        command.cwd(dir);
    }

    spawn_terminal_command(
        command,
        working_dir
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok()),
    )
}

fn spawn_terminal_command(
    command: CommandBuilder,
    initial_cwd: Option<PathBuf>,
) -> anyhow::Result<TerminalResource> {
    let pair = native_pty_system().openpty(PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let mut child = pair.slave.spawn_command(command)?;
    let process_id = child.process_id();
    let killer = child.clone_killer();
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let writer = Arc::new(Mutex::new(pair.master.take_writer()?));
    let output = Arc::new(Mutex::new(Output::default()));
    let reader_output = output.clone();
    std::thread::Builder::new()
        .name("copie-terminal-host-reader".into())
        .spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        let mut output = reader_output.lock().expect("terminal output poisoned");
                        output.bytes.extend_from_slice(&buffer[..count]);
                        if output.bytes.len() > MAX_REPLAY_BYTES {
                            let remove = output.bytes.len() - MAX_REPLAY_BYTES;
                            output.bytes.drain(..remove);
                            output.available_from += remove as u64;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    // Linux reports EIO when the final slave closes.
                    Err(error) if error.raw_os_error() == Some(5) => break,
                    Err(_) => break,
                }
            }
            reader_output
                .lock()
                .expect("terminal output poisoned")
                .closed = true;
        })?;
    std::thread::Builder::new()
        .name("copie-terminal-host-waiter".into())
        .spawn(move || {
            // Reap the child, but only the reader may declare EOF. The PTY can
            // still contain output, or descendants can still hold its slave open.
            let _ = child.wait();
        })?;

    Ok(TerminalResource {
        master: pair.master,
        writer,
        killer,
        output,
        attachments: 1,
        process_id,
        reported_cwd: initial_cwd,
        last_cwd_check: None,
    })
}

unsafe extern "C-unwind" fn terminal_write(
    context: *mut c_void,
    id: u64,
    data: *const u8,
    len: usize,
) -> i32 {
    let Some(state) = state(context) else {
        return HOST_FAILED;
    };
    if len != 0 && data.is_null() {
        return HOST_FAILED;
    }
    let bytes = if len == 0 {
        &[]
    } else {
        // SAFETY: the caller passes a pointer/length pair describing a readable buffer that stays alive for this call (ABI contract; null only with length 0 is handled by the caller).
        unsafe { std::slice::from_raw_parts(data, len) }
    };
    let writer = {
        let terminals = state.terminals.lock().expect("terminal lock poisoned");
        let Some(resource) = terminals.resources.get(&id) else {
            return HOST_FAILED;
        };
        resource.writer.clone()
    };
    let result = writer
        .lock()
        .expect("terminal writer poisoned")
        .write_all(bytes);
    if result.is_ok() { HOST_OK } else { HOST_FAILED }
}

unsafe extern "C-unwind" fn terminal_resize(
    context: *mut c_void,
    id: u64,
    rows: u16,
    cols: u16,
) -> i32 {
    let Some(state) = state(context) else {
        return HOST_FAILED;
    };
    if rows == 0 || cols == 0 {
        return HOST_FAILED;
    }
    let terminals = state.terminals.lock().expect("terminal lock poisoned");
    let Some(resource) = terminals.resources.get(&id) else {
        return HOST_FAILED;
    };
    match resource.master.resize(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(()) => HOST_OK,
        Err(_) => HOST_FAILED,
    }
}

unsafe extern "C-unwind" fn terminal_read(
    context: *mut c_void,
    id: u64,
    cursor: u64,
    destination: *mut u8,
    capacity: usize,
) -> TerminalRead {
    let Some(state) = state(context) else {
        return TerminalRead::default();
    };
    if capacity != 0 && destination.is_null() {
        return TerminalRead::default();
    }
    // ID zero is never allocated. This tagged, zero-capacity probe lets a new
    // UI distinguish transport-only hosts from older hosts that answer queries.
    // Ordinary EOF remains a boolean, including for older UI generations.
    if id == 0 && cursor == 0 && capacity == 0 {
        return TerminalRead {
            next_cursor: TERMINAL_ENGINE_REPLIES,
            closed: 1,
            ..Default::default()
        };
    }
    let mut terminals = state.terminals.lock().expect("terminal lock poisoned");
    let Some(resource) = terminals.resources.get_mut(&id) else {
        return TerminalRead {
            closed: 1,
            ..Default::default()
        };
    };
    resource.poll_working_directory();
    let output = resource.output.lock().expect("terminal output poisoned");
    let cursor = cursor.max(output.available_from);
    let relative = usize::try_from(cursor - output.available_from)
        .unwrap_or(usize::MAX)
        .min(output.bytes.len());
    let copied = capacity.min(output.bytes.len() - relative);
    if copied != 0 {
        // SAFETY: the caller provides `destination` writable for `capacity` bytes, `copied <= capacity`, and the source is a distinct Rust-owned buffer.
        unsafe {
            std::ptr::copy_nonoverlapping(output.bytes[relative..].as_ptr(), destination, copied)
        };
    }
    TerminalRead {
        copied,
        next_cursor: cursor + copied as u64,
        available_from: output.available_from,
        // Consumers may stop polling on closed, so deliver the entire retained
        // tail first, even when their buffer is smaller than the pending output.
        closed: u8::from(output.closed && relative + copied == output.bytes.len()),
    }
}

unsafe extern "C-unwind" fn terminal_release(context: *mut c_void, id: u64) {
    let Some(state) = state(context) else {
        return;
    };
    let mut terminals = state.terminals.lock().expect("terminal lock poisoned");
    let remove = terminals.resources.get_mut(&id).is_some_and(|resource| {
        resource.attachments = resource.attachments.saturating_sub(1);
        resource.attachments == 0
    });
    if remove {
        if let Some(mut resource) = terminals.resources.remove(&id) {
            let _ = resource.killer.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use copie_desktop_api::HostHandle;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    /// The shell tests read the process environment and `config.toml`; without
    /// this lock the config test would change which shell the PTY tests spawn.
    fn shell_env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn lock_shell_env() -> std::sync::MutexGuard<'static, ()> {
        shell_env_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn terminal_engine_reply_probe_does_not_create_a_resource() {
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        assert!(host.terminal_engine_replies());
        assert!(state.terminals.lock().unwrap().resources.is_empty());
        let missing = host.terminal_read(999, 0, &mut []);
        assert_eq!(missing.closed, 1);
        assert_eq!(missing.next_cursor, 0);
        assert_eq!(missing.copied, 0);
    }

    #[cfg(unix)]
    fn scripted_terminal(state: &HostState, script: &str) -> u64 {
        let mut command = CommandBuilder::new("/bin/sh");
        command.arg("-c");
        command.arg(script);
        let resource =
            spawn_terminal_command(command, Some(std::env::current_dir().unwrap()))
                .expect("spawn scripted PTY");
        let mut terminals = state.terminals.lock().unwrap();
        terminals.next_id += 1;
        let id = terminals.next_id;
        terminals.resources.insert(id, resource);
        id
    }

    fn collect_until_closed(host: HostHandle, id: u64, capacity: usize) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut cursor = 0;
        let mut bytes = Vec::new();
        let mut buffer = vec![0; capacity];
        loop {
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            bytes.extend_from_slice(&buffer[..read.copied]);
            if read.closed != 0 {
                return bytes;
            }
            assert!(Instant::now() < deadline, "PTY never reached EOF");
            if read.copied == 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn terminal_queries_are_forwarded_without_host_replies() {
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        // In noncanonical mode dd times out if the host correctly leaves query
        // handling to the UI. An unsolicited host reply appears in the output.
        let id = scripted_terminal(
            &state,
            r"stty -echo -icanon min 0 time 2; printf '\033[?u\033[>0q\033]11;?\033\\\033[c'; dd bs=256 count=1 2>/dev/null; printf done",
        );
        let bytes = collect_until_closed(host, id, 4096);
        host.terminal_release(id);
        assert_eq!(bytes, b"\x1b[?u\x1b[>0q\x1b]11;?\x1b\\\x1b[cdone");
    }

    #[test]
    #[cfg(unix)]
    fn terminal_eof_waits_for_descendants_and_buffered_tail() {
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let id = scripted_terminal(
            &state,
            "trap '' HUP; (sleep 0.3; printf trailing-output-after-shell-exit) & exit 0",
        );
        let bytes = collect_until_closed(host, id, 3);
        host.terminal_release(id);
        assert_eq!(bytes, b"trailing-output-after-shell-exit");
    }

    #[test]
    #[cfg(unix)]
    fn terminal_closed_is_reported_only_after_retained_tail_is_delivered() {
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let id = scripted_terminal(&state, "printf buffered-tail");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let closed = state.terminals.lock().unwrap().resources[&id]
                .output
                .lock()
                .unwrap()
                .closed;
            if closed {
                break;
            }
            assert!(Instant::now() < deadline, "reader never reached EOF");
            std::thread::sleep(Duration::from_millis(10));
        }
        // A zero-capacity read must not announce EOF with unread bytes pending.
        assert_eq!(host.terminal_read(id, 0, &mut []).closed, 0);
        let bytes = collect_until_closed(host, id, 2);
        assert_eq!(bytes, b"buffered-tail");
        assert_ne!(
            host.terminal_read(id, bytes.len() as u64, &mut []).closed,
            0
        );
        host.terminal_release(id);
    }

    #[test]
    fn snapshot_is_copied_into_host_storage() {
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let mut source = b"workspace".to_vec();
        assert!(host.store_snapshot(&source, 7));
        source.fill(0);
        assert_eq!(state.take_snapshot(), Some((7, b"workspace".to_vec())));
    }

    #[test]
    fn terminal_resource_survives_generation_handoff() {
        let _shell_env = lock_shell_env();
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let id = host.terminal_create(None, None).expect("create PTY");
        let same = host.terminal_create(Some(id), None).expect("reattach PTY");
        assert_eq!(same, id);
        host.terminal_release(id);
        assert!(host.terminal_write(same, preserved_command()));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut cursor = 0;
        let mut parser = handterm_common::terminal::Terminal::new(COLS, ROWS);
        while Instant::now() < deadline {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(same, cursor, &mut buffer);
            cursor = read.next_cursor;
            parser.process(&buffer[..read.copied]);
            if let Some(responses) = parser.drain_responses() {
                assert!(host.terminal_write(same, &responses));
            }
            if parser.grid.get_all_text().contains("copie-pty-preserved") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(parser.grid.get_all_text().contains("copie-pty-preserved"));
        host.terminal_release(same);
    }

    #[test]
    #[cfg(unix)]
    fn terminal_resizes_and_reports_shell_exit() {
        let _shell_env = lock_shell_env();
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let id = host.terminal_create(None, None).expect("create PTY");

        let startup_deadline = Instant::now() + Duration::from_secs(2);
        let mut cursor = 0;
        let mut parser = handterm_common::terminal::Terminal::new(COLS, ROWS);
        while Instant::now() < startup_deadline {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            parser.process(&buffer[..read.copied]);
            if !parser.grid.get_all_text().trim().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert!(host.terminal_resize(id, 24, 80));
        assert!(host.terminal_write(id, b"exit\r"));
        let deadline = Instant::now() + Duration::from_secs(3);
        let closed = loop {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            if read.closed != 0 {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(closed, "PTY did not report the exited shell as closed");
        host.terminal_release(id);
    }

    /// The whole chain with no fakes: the Settings writer stores the choice in
    /// config.toml, the resolver reads that file back, and the host starts the
    /// chosen shell in a real PTY.
    #[test]
    fn saved_setting_drives_the_next_terminal() {
        let _shell_env = lock_shell_env();
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[appearance]\ntheme = \"Pure Black\"\n").unwrap();
        // SAFETY: this test holds the shell-env lock, so no other test reads COPIE_CONFIG concurrently.
        unsafe { std::env::set_var("COPIE_CONFIG", &config) };

        let saved = copie_desktop_ui_core::config::set_terminal_shell("powershell").unwrap();
        assert_eq!(saved, "powershell");
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.contains("theme = \"Pure Black\""), "other settings survive: {text}");
        assert_eq!(
            copie_desktop_model::terminal_shell::configured_spec(),
            "powershell"
        );

        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let id = host.terminal_create(None, None).expect("create PTY");
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut cursor = 0;
        let mut parser = handterm_common::terminal::Terminal::new(COLS, ROWS);
        while Instant::now() < deadline {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            parser.process(&buffer[..read.copied]);
            if let Some(responses) = parser.drain_responses() {
                host.terminal_write(id, &responses);
            }
            if !parser.grid.get_all_text().trim().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(host.terminal_write(id, identity_command()));
        let command_deadline = Instant::now() + Duration::from_secs(3);
        let mut ran = false;
        while Instant::now() < command_deadline {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            parser.process(&buffer[..read.copied]);
            if let Some(responses) = parser.drain_responses() {
                host.terminal_write(id, &responses);
            }
            // Only PowerShell expands $env: variables in this command.
            if parser
                .grid
                .get_all_text()
                .contains("copie-terminal-ready copie|truecolor")
            {
                ran = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        host.terminal_release(id);
        // SAFETY: restores the name this test set.
        unsafe { std::env::remove_var("COPIE_CONFIG") };
        assert!(ran, "the saved PowerShell choice did not reach the spawned terminal");
    }

    #[test]
    fn configured_shell_is_what_a_new_terminal_starts() {
        let _shell_env = lock_shell_env();
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[terminal]\nshell = \"powershell\"\n").unwrap();
        // SAFETY: single-threaded env access is not required for `set_var` in this test binary; COPIE_CONFIG is only read by the shell resolver below.
        unsafe { std::env::set_var("COPIE_CONFIG", &config) };
        let shell = copie_desktop_model::terminal_shell::resolve_configured();
        assert_eq!(
            shell.kind,
            copie_desktop_model::terminal_shell::ShellKind::PowerShell,
            "saved [terminal] shell must win over auto detection"
        );
        assert_eq!(
            copie_desktop_model::terminal_shell::configured_spec(),
            "powershell"
        );
        // SAFETY: restores the name this test set.
        unsafe { std::env::remove_var("COPIE_CONFIG") };
    }

    #[test]
    fn zero_length_null_write_is_safe() {
        let _shell_env = lock_shell_env();
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the context is this test's live host state, and null pointers are passed only with zero lengths.
        let id = unsafe { (api.terminal_create)(api.context, 0, std::ptr::null(), 0) };
        assert_ne!(id, 0);
        // SAFETY: the context is this test's live host state, and null pointers are passed only with zero lengths.
        let written = unsafe { (api.terminal_write)(api.context, id, std::ptr::null(), 0) };
        assert_eq!(written, HOST_OK);
        // SAFETY: the context is this test's live host state, and null pointers are passed only with zero lengths.
        unsafe { (api.terminal_release)(api.context, id) };
    }

    #[test]
    fn terminal_startup_has_no_visible_error() {
        let _shell_env = lock_shell_env();
        let state = HostState::default();
        let api = state.api();
        // SAFETY: the table is a live, fully initialised HostApi of the current ABI whose context outlives the handle in this test.
        let host = unsafe { HostHandle::new(&api) }.unwrap();
        let id = host.terminal_create(None, None).expect("create PTY");
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut cursor = 0;
        let mut parser = handterm_common::terminal::Terminal::new(COLS, ROWS);
        while Instant::now() < deadline {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            parser.process(&buffer[..read.copied]);
            if let Some(responses) = parser.drain_responses() {
                assert!(host.terminal_write(id, &responses));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let contents = parser.grid.get_all_text();
        eprintln!("headless terminal startup:\n{contents}");
        assert!(
            !contents.trim().is_empty(),
            "shell startup never reached a visible prompt"
        );
        assert!(
            !contents.to_ascii_lowercase().contains("error"),
            "shell startup rendered an error: {contents}"
        );
        assert!(host.terminal_write(id, identity_command()));
        let command_deadline = Instant::now() + Duration::from_secs(2);
        let mut command_ran = false;
        while Instant::now() < command_deadline {
            let mut buffer = [0; 4096];
            let read = host.terminal_read(id, cursor, &mut buffer);
            cursor = read.next_cursor;
            parser.process(&buffer[..read.copied]);
            if let Some(responses) = parser.drain_responses() {
                assert!(host.terminal_write(id, &responses));
            }
            if parser
                .grid
                .get_all_text()
                .contains("copie-terminal-ready copie|truecolor")
            {
                command_ran = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            command_ran,
            "shell did not execute terminal input with Desktop's terminal identity: {}",
            parser.grid.get_all_text(),
        );
        host.terminal_release(id);
    }

    /// The commands above must match the shell the terminal actually starts,
    /// which is now Git Bash when this machine has it.
    fn shell_kind() -> copie_desktop_model::terminal_shell::ShellKind {
        copie_desktop_model::terminal_shell::resolve_configured().kind
    }

    fn preserved_command() -> &'static [u8] {
        use copie_desktop_model::terminal_shell::ShellKind;
        match (cfg!(windows), shell_kind()) {
            (true, ShellKind::GitBash) | (false, _) => {
                b"printf '%s%s\\n' copie-pty- preserved\r"
            }
            (true, ShellKind::Cmd) => b"echo copie-pty-preserved\r",
            (true, _) => b"Write-Output 'copie-pty-preserved'\r",
        }
    }

    #[test]
    fn the_host_owns_the_pi_bridge_across_ui_generations() {
        let _guard = lock_shell_env();
        let previous = std::env::var_os("JCODE_DESKTOP_SCREENSHOT");
        // SAFETY: the module lock serialises environment mutation in this test binary.
        unsafe { std::env::set_var("JCODE_DESKTOP_SCREENSHOT", "1") };
        let host = HostState::default();
        let first = host.pi_bridge_pointer();
        // A UI generation clones the bridge and drops its clone on reload; the
        // host's slot must keep the same bridge, so no pi worker is stopped.
        drop(host.pi_bridge());
        assert_eq!(host.pi_bridge_pointer(), first);
        let api = host.api();
        // SAFETY: `api` is a live table for the duration of this block.
        let handle = unsafe { HostHandle::new(&api) }.expect("host api");
        assert_eq!(handle.pi_bridge_acquire(), first.cast());
        host.shutdown_pi_bridge();
        assert!(host.pi_bridge.lock().expect("lock").is_none());
        match previous {
            // SAFETY: the module lock serialises environment mutation in this test binary.
            Some(value) => unsafe { std::env::set_var("JCODE_DESKTOP_SCREENSHOT", value) },
            // SAFETY: the module lock serialises environment mutation in this test binary.
            None => unsafe { std::env::remove_var("JCODE_DESKTOP_SCREENSHOT") },
        }
    }

    fn identity_command() -> &'static [u8] {
        use copie_desktop_model::terminal_shell::ShellKind;
        match (cfg!(windows), shell_kind()) {
            (true, ShellKind::GitBash) | (false, _) => {
                b"printf '%s%s %s|%s\\n' copie-terminal- ready \"$TERM_PROGRAM\" \"$COLORTERM\"\r"
            }
            (true, ShellKind::Cmd) => {
                b"echo copie-terminal-ready %TERM_PROGRAM%^|%COLORTERM%\r"
            }
            (true, _) => {
                b"Write-Output ('copie-terminal-ready ' + $env:TERM_PROGRAM + '|' + $env:COLORTERM)\r"
            }
        }
    }
}
