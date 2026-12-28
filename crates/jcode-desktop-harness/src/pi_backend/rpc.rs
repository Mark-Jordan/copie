//! Minimal JSONL client for `pi --mode rpc`.
//!
//! One process per session. The reader thread parses stdout records, resolves
//! command responses by id, answers blocking extension dialogs with a
//! cancellation (the desktop has no dialog surface yet), and forwards session
//! events to the session worker.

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
    /// Built-in or user extension loaded with `--extension`.
    pub extension: Option<std::path::PathBuf>,
    /// Extra instructions appended to pi's system prompt for this process.
    pub append_system_prompt: Option<String>,
    /// Optional model override, for example `provider/id`.
    pub model: Option<String>,
    /// Optional thinking level override.
    pub thinking: Option<String>,
    /// Extra environment variables for the child pi process.
    pub env: Vec<(String, String)>,
}

/// Keep pi's console window hidden when the desktop runs on Windows.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const STDERR_TAIL_LIMIT: usize = 4096;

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
    /// Start `pi --mode rpc` with pi-gui's extension, prompt and environment.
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
        command.arg("--mode").arg("rpc");
        if let Some(session) = session_file {
            command.arg("--session").arg(session);
        }
        if let Some(extension) = &options.extension {
            command.arg("--extension").arg(extension);
        }
        if let Some(prompt) = &options.append_system_prompt {
            command.arg("--append-system-prompt").arg(prompt);
        }
        if let Some(model) = &options.model {
            command.arg("--model").arg(model);
        }
        if let Some(thinking) = &options.thinking {
            command.arg("--thinking").arg(thinking);
        }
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
                                let method = record
                                    .get("method")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default();
                                if matches!(method, "select" | "confirm" | "input" | "editor")
                                    && let Some(id) = record.get("id").and_then(Value::as_str)
                                {
                                    let response = json!({
                                        "type": "extension_ui_response",
                                        "id": id,
                                        "cancelled": true,
                                    });
                                    let _ = write_record(&stdin, &response);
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
