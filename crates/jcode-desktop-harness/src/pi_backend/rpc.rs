//! Minimal JSONL client for `pi --mode rpc`.
//!
//! One process per session. The reader thread parses stdout records, resolves
//! command responses by id, answers blocking extension dialogs with a
//! cancellation (the desktop has no dialog surface yet) and forwards a notice
//! of what pi asked, so the session can explain the automatic refusal, and
//! forwards session events to the session worker.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::launch::PiLaunch;

#[derive(Clone, Debug, Default)]
pub struct PiSpawnOptions {
    /// Built-in or user extensions loaded with `--extension`.
    pub extensions: Vec<std::path::PathBuf>,
    /// Extra instructions appended to pi's system prompt for this process.
    pub append_system_prompt: Option<String>,
    /// Optional model override, for example `provider/id`.
    pub model: Option<String>,
    /// Optional thinking level override.
    pub thinking: Option<String>,
    /// Extra environment variables for the child pi process.
    pub env: Vec<(String, String)>,
    /// Fork an existing session into a new one in this process's cwd
    /// (`pi --fork <session file>`). Used to move the Personal Agent.
    pub fork: Option<std::path::PathBuf>,
    /// `pi --no-mcp`: no MCP servers connect and no MCP tools are declared.
    pub no_mcp: bool,
}

/// Keep pi's console window hidden when the desktop runs on Windows.
/// The `pi` arguments for one session process, without the launch prefix.
fn pi_args(session_file: Option<&Path>, options: &PiSpawnOptions) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec!["--mode".into(), "rpc".into()];
    if let Some(fork) = &options.fork {
        args.push("--fork".into());
        args.push(fork.clone().into_os_string());
    } else if let Some(session) = session_file {
        args.push("--session".into());
        args.push(session.as_os_str().to_owned());
    }
    for extension in &options.extensions {
        args.push("--extension".into());
        args.push(extension.clone().into_os_string());
    }
    if options.no_mcp {
        args.push("--no-mcp".into());
    }
    if let Some(prompt) = &options.append_system_prompt {
        args.push("--append-system-prompt".into());
        args.push(prompt.clone().into());
    }
    if let Some(model) = &options.model {
        args.push("--model".into());
        args.push(model.clone().into());
    }
    if let Some(thinking) = &options.thinking {
        args.push("--thinking".into());
        args.push(thinking.clone().into());
    }
    args
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const STDERR_TAIL_LIMIT: usize = 4096;

/// Extension UI methods pi blocks on until the client answers. The remaining
/// methods (`notify`, `setStatus`, `setWidget`, `setTitle`, `set_editor_text`)
/// are fire-and-forget and never expect a response.
const EXTENSION_DIALOG_METHODS: [&str; 4] = ["select", "confirm", "input", "editor"];
/// Longest dialog text carried into a transcript notice, in characters. The
/// complete text stays in pi's own session log.
const DIALOG_TEXT_LIMIT: usize = 1000;

type Pending = Arc<Mutex<HashMap<String, Sender<Result<Value, String>>>>>;
type StdinSlot = Arc<Mutex<Option<ChildStdin>>>;

pub struct PiRpc {
    child: Arc<Mutex<Child>>,
    stdin: StdinSlot,
    pending: Pending,
    events: Receiver<Value>,
    next_id: AtomicU64,
    closed: Arc<AtomicBool>,
    stderr_tail: Arc<Mutex<String>>,
}

impl PiRpc {
    /// Start `pi --mode rpc` with copie's extension, prompt and environment.
    pub fn spawn_with(
        launch: &PiLaunch,
        cwd: &Path,
        session_file: Option<&Path>,
        options: &PiSpawnOptions,
    ) -> Result<Self, String> {
        if !cwd.is_dir() {
            return Err(format!("working directory does not exist: {}", cwd.display()));
        }
        let mut command = ProcessCommand::new(&launch.program);
        command.args(&launch.prefix_args);
        command.args(pi_args(session_file, options));
        for (key, value) in &options.env {
            command.env(key, value);
        }
        command.current_dir(cwd);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start pi ({}): {error}", launch.program.display()))?;
        let stdin = child.stdin.take().ok_or("pi stdin unavailable")?;
        let stdout = child.stdout.take().ok_or("pi stdout unavailable")?;
        let stderr = child.stderr.take().ok_or("pi stderr unavailable")?;

        let stdin: StdinSlot = Arc::new(Mutex::new(Some(stdin)));
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let (event_tx, event_rx) = mpsc::channel::<Value>();

        // Reader: strict LF framing. `read_until` does not split on U+2028.
        {
            let stdin = stdin.clone();
            let pending = pending.clone();
            let closed = closed.clone();
            std::thread::Builder::new()
                .name("pi-rpc-stdout".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut buffer = Vec::new();
                    loop {
                        buffer.clear();
                        match reader.read_until(b'\n', &mut buffer) {
                            Ok(0) => break,
                            Ok(_) => {}
                            Err(_) => break,
                        }
                        while matches!(buffer.last(), Some(b'\n' | b'\r')) {
                            buffer.pop();
                        }
                        if buffer.is_empty() {
                            continue;
                        }
                        let Ok(record) = serde_json::from_slice::<Value>(&buffer) else {
                            continue;
                        };
                        match record.get("type").and_then(Value::as_str) {
                            Some("response") => {
                                let Some(id) = record.get("id").and_then(Value::as_str) else {
                                    continue;
                                };
                                let waiter = pending
                                    .lock()
                                    .unwrap_or_else(|error| error.into_inner())
                                    .remove(id);
                                if let Some(waiter) = waiter {
                                    let _ = waiter.send(Ok(record));
                                }
                            }
                            Some("extension_ui_request") => {
                                // The desktop has no dialog surface, so every
                                // blocking dialog is refused at once. The notice
                                // goes to the session worker so the transcript can
                                // explain why the agent did not get an answer.
                                if let Some((response, notice)) =
                                    extension_dialog_cancellation(&record)
                                {
                                    let _ = write_record(&stdin, &response);
                                    if event_tx.send(notice).is_err() {
                                        break;
                                    }
                                }
                            }
                            _ => {
                                if event_tx.send(record).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    closed.store(true, Ordering::SeqCst);
                    let mut waiters = pending.lock().unwrap_or_else(|error| error.into_inner());
                    for (_, waiter) in waiters.drain() {
                        let _ = waiter.send(Err("pi process exited".into()));
                    }
                    drop(waiters);
                    drop(event_tx);
                })
                .map_err(|error| format!("could not start pi stdout reader: {error}"))?;
        }

        // Stderr: pi diagnostics only. Keep a bounded tail for error messages.
        {
            let stderr_tail = stderr_tail.clone();
            std::thread::Builder::new()
                .name("pi-rpc-stderr".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stderr);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        let trimmed = line.trim_end();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let mut tail = stderr_tail.lock().unwrap_or_else(|error| error.into_inner());
                        if tail.len() + trimmed.len() + 1 > STDERR_TAIL_LIMIT {
                            let keep_from = tail.len().saturating_sub(STDERR_TAIL_LIMIT / 2);
                            tail.drain(..keep_from);
                        }
                        tail.push_str(trimmed);
                        tail.push('\n');
                    }
                })
                .ok();
        }

        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            stdin,
            pending,
            events: event_rx,
            next_id: AtomicU64::new(0),
            closed,
            stderr_tail,
        })
    }

    /// Send one command and wait for its matching response.
    ///
    /// Returns the response's `data` on success and the error string on
    /// failure. A response without `data` (for example `abort`) is `Value::Null`.
    pub fn request(&self, mut command: Value, timeout: Duration) -> Result<Value, String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(self.exit_message());
        }
        let id = format!("d{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let Some(object) = command.as_object_mut() else {
            return Err("pi command must be a JSON object".into());
        };
        object.insert("id".into(), Value::String(id.clone()));

        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id.clone(), tx);
        if let Err(error) = write_record(&self.stdin, &command) {
            self.pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
            return Err(error);
        }
        match rx.recv_timeout(timeout) {
            Ok(Ok(record)) => {
                if record.get("success").and_then(Value::as_bool) == Some(true) {
                    Ok(record.get("data").cloned().unwrap_or(Value::Null))
                } else {
                    Err(record
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("pi command failed")
                        .to_string())
                }
            }
            Ok(Err(error)) => Err(error),
            Err(RecvTimeoutError::Timeout) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&id);
                Err(format!(
                    "timed out waiting for pi to answer {}",
                    command_type(&command)
                ))
            }
            Err(RecvTimeoutError::Disconnected) => Err(self.exit_message()),
        }
    }

    pub fn request_default(&self, command: Value) -> Result<Value, String> {
        self.request(command, DEFAULT_REQUEST_TIMEOUT)
    }

    /// Wait up to `timeout` for the next session event.
    pub fn next_event(&self, timeout: Duration) -> Option<Value> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(_) => None,
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Diagnostic message describing why the process ended.
    pub fn exit_message(&self) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .trim()
            .to_string();
        if tail.is_empty() {
            "pi process exited".into()
        } else {
            format!("pi process exited: {tail}")
        }
    }

    /// Close stdin for an orderly shutdown, then wait briefly and kill.
    pub fn shutdown(&self) {
        let stdin = self
            .stdin
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        drop(stdin);
        let deadline = Instant::now() + Duration::from_millis(1500);
        loop {
            {
                let mut child = self.child.lock().unwrap_or_else(|error| error.into_inner());
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) => {}
                    Err(_) => return,
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let mut child = self.child.lock().unwrap_or_else(|error| error.into_inner());
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Refuse a blocking extension dialog and describe what pi asked.
///
/// pi blocks until the matching `extension_ui_response` arrives, so the
/// cancellation goes back on stdin immediately. The desktop cannot show any of
/// the four dialog methods yet, so the answer is always `cancelled` — the
/// default deny, never a chosen option. The returned notice travels to the
/// session worker, which turns it into a transcript note explaining why the
/// agent did not get an answer. Non-dialog extension requests return `None`
/// and stay out of the transcript.
fn extension_dialog_cancellation(record: &Value) -> Option<(Value, Value)> {
    let method = record.get("method").and_then(Value::as_str)?;
    if !EXTENSION_DIALOG_METHODS.contains(&method) {
        return None;
    }
    let id = record.get("id").and_then(Value::as_str)?;
    let response = json!({
        "type": "extension_ui_response",
        "id": id,
        "cancelled": true,
    });
    let notice = json!({
        "type": "extension_ui_cancelled",
        "method": method,
        "title": dialog_text(record, "title"),
        "detail": dialog_detail(method, record),
    });
    Some((response, notice))
}

/// What pi asked besides the title: the confirm message, the select options,
/// the input placeholder or the editor prefill.
fn dialog_detail(method: &str, record: &Value) -> String {
    match method {
        "confirm" => dialog_text(record, "message"),
        "select" => record
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|option| !option.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default(),
        "input" => dialog_text(record, "placeholder"),
        "editor" => dialog_text(record, "prefill"),
        _ => String::new(),
    }
}

/// One dialog text field, trimmed and bounded. A huge prefill must not bloat
/// the transcript; the complete text is still in pi's own session log.
fn dialog_text(record: &Value, field: &str) -> String {
    let text = record
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if text.chars().count() <= DIALOG_TEXT_LIMIT {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(DIALOG_TEXT_LIMIT).collect();
    cut.push('…');
    cut
}

fn command_type(command: &Value) -> String {
    command
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("command")
        .to_string()
}

fn write_record(stdin: &StdinSlot, record: &Value) -> Result<(), String> {
    let mut line = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    line.push(b'\n');
    let mut guard = stdin.lock().unwrap_or_else(|error| error.into_inner());
    let Some(stdin) = guard.as_mut() else {
        return Err("pi stdin is closed".into());
    };
    stdin
        .write_all(&line)
        .and_then(|_| stdin.flush())
        .map_err(|error| format!("could not write to pi: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancelled(record: &Value) -> (Value, Value) {
        extension_dialog_cancellation(record).expect("a dialog must be answered")
    }

    #[test]
    fn personal_and_project_processes_get_no_mcp_and_workers_do() {
        let args = |options: &PiSpawnOptions| -> Vec<String> {
            pi_args(None, options)
                .into_iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        };
        let mut options = PiSpawnOptions {
            no_mcp: true,
            ..Default::default()
        };
        assert!(args(&options).iter().any(|arg| arg == "--no-mcp"));
        options.no_mcp = false;
        assert!(!args(&options).iter().any(|arg| arg == "--no-mcp"));

        // `--fork` replaces `--session`.
        let session = std::path::Path::new("/tmp/old.jsonl");
        let with_session: Vec<String> = pi_args(Some(session), &PiSpawnOptions::default())
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(with_session.windows(2).any(|pair| pair == ["--session", "/tmp/old.jsonl"]));
        let forked: Vec<String> = pi_args(
            Some(session),
            &PiSpawnOptions {
                fork: Some(session.to_path_buf()),
                no_mcp: true,
                ..Default::default()
            },
        )
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
        assert!(forked.windows(2).any(|pair| pair == ["--fork", "/tmp/old.jsonl"]));
        assert!(!forked.iter().any(|arg| arg == "--session"));
        assert!(forked.iter().any(|arg| arg == "--no-mcp"));
    }

    #[test]
    fn every_dialog_method_is_cancelled_with_a_notice_of_what_pi_asked() {
        let cases = [
            (
                json!({"type": "extension_ui_request", "id": "a", "method": "select",
                    "title": "Allow dangerous command?", "options": ["Allow", "Block"]}),
                "Allow dangerous command?",
                "Allow · Block",
            ),
            (
                json!({"type": "extension_ui_request", "id": "b", "method": "confirm",
                    "title": "Clear session?", "message": "All messages will be lost."}),
                "Clear session?",
                "All messages will be lost.",
            ),
            (
                json!({"type": "extension_ui_request", "id": "c", "method": "input",
                    "title": "Enter a value", "placeholder": "type something..."}),
                "Enter a value",
                "type something...",
            ),
            (
                json!({"type": "extension_ui_request", "id": "d", "method": "editor",
                    "title": "Edit some text", "prefill": "Line 1\nLine 2"}),
                "Edit some text",
                "Line 1\nLine 2",
            ),
        ];
        for (record, title, detail) in cases {
            let (response, notice) = cancelled(&record);
            // The refusal goes back to pi exactly as before: never a value,
            // never `confirmed: true`.
            assert_eq!(
                response,
                json!({
                    "type": "extension_ui_response",
                    "id": record["id"],
                    "cancelled": true,
                })
            );
            assert!(response.get("value").is_none());
            assert!(response.get("confirmed").is_none());
            // The transcript notice names the method and carries what pi asked.
            assert_eq!(notice["type"], "extension_ui_cancelled");
            assert_eq!(notice["method"], record["method"]);
            assert_eq!(notice["title"], title);
            assert_eq!(notice["detail"], detail);
        }
    }

    #[test]
    fn fire_and_forget_extension_requests_are_neither_answered_nor_reported() {
        for record in [
            json!({"type": "extension_ui_request", "id": "e", "method": "notify",
                "message": "Command blocked by user"}),
            json!({"type": "extension_ui_request", "id": "f", "method": "setStatus",
                "statusKey": "my-ext", "statusText": "Turn 3 running..."}),
            json!({"type": "extension_ui_request", "id": "g", "method": "setTitle",
                "title": "pi - my project"}),
            json!({"type": "extension_ui_request", "id": "h", "method": "set_editor_text",
                "text": "prefilled"}),
        ] {
            assert!(
                extension_dialog_cancellation(&record).is_none(),
                "a fire-and-forget request must not produce a transcript notice: {record}"
            );
        }
    }

    #[test]
    fn a_dialog_without_an_id_is_left_alone_and_long_text_is_bounded() {
        assert!(
            extension_dialog_cancellation(&json!({"type": "extension_ui_request", "method": "confirm"}))
                .is_none()
        );
        let long = "x".repeat(DIALOG_TEXT_LIMIT + 50);
        let (_, notice) = cancelled(&json!({
            "type": "extension_ui_request", "id": "i", "method": "editor",
            "title": "  Edit  ", "prefill": long,
        }));
        assert_eq!(notice["title"], "Edit");
        let detail = notice["detail"].as_str().unwrap();
        assert_eq!(detail.chars().count(), DIALOG_TEXT_LIMIT + 1);
        assert!(detail.ends_with('…'));
    }
}
