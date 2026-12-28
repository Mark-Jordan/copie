//! pi-backed harness bridge.
//!
//! Replaces the jcode daemon connection with one `pi --mode rpc` process per
//! attached session, translating pi's JSONL events into the desktop's
//! [`Update`]/[`ApiEvent`] surface so the existing GPUI workspace keeps
//! working unchanged.

mod launch;
mod rpc;
mod sessions;
mod subagents;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jcode_desktop_i18n::{tr, tr_fmt};
use jcode_sdk::api::ErrorCode;
use jcode_sdk::{
    ApiEvent, ModelRouteInfo, SessionInfo, TurnStopReason,
};
use serde_json::{Value, json};

use crate::harness::{Bridge, Command, SessionOperation, Update, UpdateSender};
use launch::PiLaunch;
use rpc::PiRpc;
use subagents::{BridgeContext, ControlServer, SubagentBinding, SubagentStore};

const EVENT_POLL: Duration = Duration::from_millis(15);
const STATE_TIMEOUT: Duration = Duration::from_secs(15);

type SharedWorkers = Arc<Mutex<HashMap<String, Sender<PiSessionCommand>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InjectMode {
    /// Steer a streaming turn; start a normal turn when idle.
    Auto,
    Steer,
    FollowUp,
}

enum PiSessionCommand {
    Watch,
    Send {
        client_id: Option<String>,
        content: String,
        images: Vec<(String, String)>,
    },
    Inject {
        content: String,
        mode: InjectMode,
        display: bool,
        reply: Option<Sender<Result<(), String>>>,
    },
    Cancel,
    SetModel(String),
    Operation(SessionOperation),
    Fork,
    Stop,
}

/// Spawn the pi bridge. Returns immediately; pi processes start on workers.
pub(crate) fn spawn(requested: Option<String>) -> Bridge {
    crate::harness::spawn_custom("pi-bridge", move |updates, commands, _internal| {
        run_bridge(updates, commands, requested)
    })
}

fn run_bridge(updates: UpdateSender, commands: Receiver<Command>, _requested: Option<String>) {
    let _ = updates.send(Update::Status(tr("connecting to pi…").into()));
    subagents::reset_stale_running();
    let workers: SharedWorkers = Arc::new(Mutex::new(HashMap::new()));
    let (control, listener) = match subagents::bind_control() {
        Ok((listener, info)) => (info, Some(listener)),
        Err(error) => {
            eprintln!("pi-gui: {error}; subagents are unavailable");
            (subagents::disabled_control(), None)
        }
    };
    let context = BridgeContext {
        workers: workers.clone(),
        updates: updates.clone(),
        subagents: Arc::new(SubagentStore::default()),
        control,
    };
    let control_server: Option<ControlServer> = listener
        .map(|listener| subagents::serve_control(listener, context.clone()));

    // Announce the catalog and connected state off the command loop.
    {
        let updates = updates.clone();
        let _ = std::thread::Builder::new()
            .name("pi-bridge-catalog".into())
            .spawn(move || {
                let sessions = sessions::list_sessions();
                let _ = updates.send(Update::Connected);
                let _ = updates.send(Update::Sessions { sessions });
            });
    }

    while let Ok(command) = commands.recv() {
        match command {
            Command::Shutdown => break,
            Command::RefreshSessions => {
                let updates = updates.clone();
                let _ = std::thread::Builder::new()
                    .name("pi-bridge-refresh".into())
                    .spawn(move || {
                        let sessions = sessions::list_sessions();
                        let _ = updates.send(Update::Sessions { sessions });
                    });
            }
            Command::CreateSession {
                working_dir,
                request_id,
            } => {
                spawn_create(context.clone(), working_dir, request_id);
            }
            Command::CreateRemoteSession {
                host,
                request_id,
                ..
            } => {
                let _ = updates.send(Update::CommandFailed {
                    session_id: request_id.unwrap_or_default(),
                    reason: tr_fmt("remote host {} is not supported by the pi backend", &[&host]),
                });
            }
            Command::Watch { session_id } => {
                if route(&workers, &session_id, PiSessionCommand::Watch) {
                    continue;
                }
                spawn_resume(context.clone(), session_id);
            }
            Command::Unwatch { session_id } => {
                let mut map = lock_workers(&workers);
                if let Some(worker) = map.remove(&session_id) {
                    let _ = worker.send(PiSessionCommand::Stop);
                }
            }
            Command::Send {
                session_id,
                client_id,
                content,
                images,
            } => {
                let command = PiSessionCommand::Send {
                    client_id: client_id.clone(),
                    content: content.clone(),
                    images: images.clone(),
                };
                if !route(&workers, &session_id, command) {
                    let _ = updates.send(Update::SendFailed {
                        session_id,
                        client_id,
                        reason: tr("session is not connected").into(),
                    });
                }
            }
            Command::Cancel { session_id } => {
                route(&workers, &session_id, PiSessionCommand::Cancel);
            }
            Command::SetModel { session_id, model } => {
                if !route(&workers, &session_id, PiSessionCommand::SetModel(model)) {
                    let _ = updates.send(Update::CommandFailed {
                        session_id,
                        reason: tr("session is not connected").into(),
                    });
                }
            }
            Command::SessionOperation {
                session_id,
                operation,
            } => {
                if !route(
                    &workers,
                    &session_id,
                    PiSessionCommand::Operation(operation),
                ) {
                    let _ = updates.send(Update::CommandFailed {
                        session_id,
                        reason: tr("session is not connected").into(),
                    });
                }
            }
            Command::Fork { session_id } => {
                if !route(&workers, &session_id, PiSessionCommand::Fork) {
                    let _ = updates.send(Update::CommandFailed {
                        session_id,
                        reason: tr("session is not connected").into(),
                    });
                }
            }
            Command::SetSessionSaved { session_id, saved } => {
                // pi has no bookmark concept; acknowledge so the sidebar settles.
                let _ = updates.send(Update::SessionSaved {
                    session_id,
                    saved,
                    label: None,
                });
            }
            Command::TodoState { session_id } => {
                let _ = updates.send(Update::TodoState {
                    session_id,
                    state: None,
                });
            }
            Command::RefreshRuntime { .. } => {}
            Command::AuthChanged { .. } => {}
            Command::BackgroundTool { .. } => {}
            Command::Transfer { .. } => {}
            Command::AckTodoFollowUp { .. } => {}
            Command::RuntimeCommand { .. } => {}
            Command::ForkWithPrompt { session_id, .. } => {
                let _ = updates.send(Update::CommandFailed {
                    session_id,
                    reason: tr("fork with prompt is not supported yet").into(),
                });
            }
            Command::ForkedInternal { .. } | Command::CreatedInternal { .. } => {}
        }
    }

    let mut map = lock_workers(&workers);
    for (_, worker) in map.drain() {
        let _ = worker.send(PiSessionCommand::Stop);
    }
    drop(map);
    if let Some(server) = control_server {
        server.shutdown();
    }
}

fn lock_workers(workers: &SharedWorkers) -> std::sync::MutexGuard<'_, HashMap<String, Sender<PiSessionCommand>>> {
    workers.lock().unwrap_or_else(|error| error.into_inner())
}

fn route(workers: &SharedWorkers, session_id: &str, command: PiSessionCommand) -> bool {
    let mut map = lock_workers(workers);
    let Some(worker) = map.get(session_id) else {
        return false;
    };
    if worker.send(command).is_ok() {
        true
    } else {
        map.remove(session_id);
        false
    }
}

fn default_cwd() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir()
        && cwd.is_dir()
    {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        if exe_dir.as_deref() != Some(cwd.as_path()) {
            return cwd;
        }
    }
    sessions::home_dir()
}

fn spawn_create(
    context: BridgeContext,
    working_dir: Option<String>,
    request_id: Option<String>,
) {
    let _ = std::thread::Builder::new()
        .name("pi-create-session".into())
        .spawn(move || {
            let updates = context.updates.clone();
            let fail_updates = updates.clone();
            let fail_request_id = request_id.clone();
            let fail = |reason: String| {
                let _ = fail_updates.send(Update::CommandFailed {
                    session_id: fail_request_id.clone().unwrap_or_default(),
                    reason,
                });
            };
            let launch = match PiLaunch::resolve() {
                Ok(launch) => launch,
                Err(error) => return fail(error),
            };
            let cwd = working_dir
                .as_deref()
                .map(str::trim)
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
                .unwrap_or_else(default_cwd);
            let options = subagents::base_options(&context, None);
            let rpc = match PiRpc::spawn_with(&launch, &cwd, None, &options) {
                Ok(rpc) => rpc,
                Err(error) => return fail(error),
            };
            let state = match fetch_state(&rpc) {
                Ok(state) => state,
                Err(error) => {
                    rpc.shutdown();
                    return fail(error);
                }
            };
            let Some(session_id) = state.get("sessionId").and_then(Value::as_str) else {
                rpc.shutdown();
                return fail(tr("pi did not report a session id").into());
            };
            let session_id = session_id.to_string();
            let session = session_info_from_state(&session_id, &state, Some(&cwd));
            let (tx, rx) = channel();
            lock_workers(&context.workers).insert(session_id.clone(), tx);
            // Notify before the worker emits history so the panel exists first.
            let _ = updates.send(Update::SessionCreated { session, request_id });
            let thread_context = context.clone();
            let _ = std::thread::Builder::new()
                .name(format!("pi-session-{session_id}"))
                .spawn(move || {
                    session_worker(&session_id, rpc, Some(state), rx, thread_context, None);
                });
        });
}

fn spawn_resume(context: BridgeContext, session_id: String) {
    let _ = std::thread::Builder::new()
        .name("pi-resume-session".into())
        .spawn(move || {
            let updates = context.updates.clone();
            if let Err(reason) = subagents::start_resume(&context, &session_id) {
                let _ = updates.send(Update::SessionLost { session_id, reason });
            }
        });
}

fn fetch_state(rpc: &PiRpc) -> Result<Value, String> {
    let deadline = Instant::now() + STATE_TIMEOUT;
    loop {
        let last_error = match rpc.request(json!({"type": "get_state"}), Duration::from_secs(5)) {
            Ok(state) if state.get("sessionId").and_then(Value::as_str).is_some() => return Ok(state),
            Ok(_) => tr("pi returned no session state").to_string(),
            Err(error) => error,
        };
        if rpc.is_closed() {
            return Err(rpc.exit_message());
        }
        if Instant::now() >= deadline {
            return Err(last_error);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn session_info_from_state(session_id: &str, state: &Value, cwd: Option<&PathBuf>) -> SessionInfo {
    let name = state
        .get("sessionName")
        .and_then(Value::as_str)
        .map(str::to_string);
    SessionInfo {
        user_connected: false,
        edit_stats: None,
        session_id: session_id.to_string(),
        parent_session_id: None,
        agent_label: None,
        swarm_status: None,
        working_dir: cwd.map(|path| path.to_string_lossy().into_owned()),
        title: name,
        status: "idle".into(),
        transcript_bytes: None,
        saved: false,
        save_label: None,
        updated_at_ms: None,
        last_active_at_ms: None,
        archived: false,
        archived_at_ms: None,
    }
}

struct WorkerState {
    session_id: String,
    updates: UpdateSender,
    subagent: Option<SubagentBinding>,
    last_assistant: String,
    last_error: Option<String>,
    streaming: bool,
    started_tools: HashSet<String>,
    tool_input: HashMap<String, String>,
    content_index_calls: HashMap<i64, String>,
    partial_outputs: HashMap<String, String>,
    models: Vec<Value>,
    provider: Option<String>,
    model_id: Option<String>,
    thinking_level: Option<String>,
}

impl WorkerState {
    fn new(
        session_id: String,
        updates: UpdateSender,
        subagent: Option<SubagentBinding>,
    ) -> Self {
        Self {
            session_id,
            updates,
            subagent,
            last_assistant: String::new(),
            last_error: None,
            streaming: false,
            started_tools: HashSet::new(),
            tool_input: HashMap::new(),
            content_index_calls: HashMap::new(),
            partial_outputs: HashMap::new(),
            models: Vec::new(),
            provider: None,
            model_id: None,
            thinking_level: None,
        }
    }

    fn emit(&self, event: ApiEvent) {
        let _ = self.updates.send(Update::Event {
            session_id: self.session_id.clone(),
            event,
        });
    }

    fn apply_state(&mut self, state: &Value) {
        if let Some(model) = state.get("model").filter(|model| model.is_object()) {
            self.provider = model.get("provider").and_then(Value::as_str).map(str::to_string);
            self.model_id = model.get("id").and_then(Value::as_str).map(str::to_string);
        }
        self.thinking_level = state
            .get("thinkingLevel")
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    fn model_key(provider: &str, id: &str) -> String {
        format!("{provider}/{id}")
    }

    fn current_model_key(&self) -> Option<String> {
        let id = self.model_id.as_deref()?;
        match self.provider.as_deref() {
            Some(provider) if !provider.is_empty() => Some(Self::model_key(provider, id)),
            _ => Some(id.to_string()),
        }
    }

    fn emit_identity(&self) {
        let model = self.current_model_key();
        self.emit(ApiEvent::ModelInfo {
            session_id: self.session_id.clone(),
            provider: self.provider.clone(),
            model: model.clone(),
            reasoning_effort: self.thinking_level.clone(),
            auth_method: None,
            account_label: None,
        });
        let routes = self
            .models
            .iter()
            .filter_map(|model| {
                let id = model.get("id").and_then(Value::as_str)?;
                let provider = model.get("provider").and_then(Value::as_str).unwrap_or("");
                Some(ModelRouteInfo {
                    model: Self::model_key(provider, id),
                    provider: provider.to_string(),
                    api_method: model
                        .get("api")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    available: true,
                    detail: model
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    usage: None,
                })
            })
            .collect();
        self.emit(ApiEvent::RuntimeInfo {
            session_id: self.session_id.clone(),
            provider: self.provider.clone(),
            model,
            reasoning_effort: self.thinking_level.clone(),
            auth_method: None,
            account_label: None,
            routes,
        });
    }

    fn emit_history(&self, rpc: &PiRpc) {
        match rpc.request_default(json!({"type": "get_messages"})) {
            Ok(data) => {
                let messages = data
                    .get("messages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let (rows, images) = sessions::history_from_messages(&messages);
                let _ = self.updates.send(Update::History {
                    session_id: self.session_id.clone(),
                    messages: rows,
                    images,
                });
            }
            Err(error) => {
                let _ = self.updates.send(Update::Status(tr_fmt("could not load pi history: {}", &[&error])));
            }
        }
    }

    fn emit_status(&self, status: &str) {
        self.emit(ApiEvent::SessionStatus {
            session_id: self.session_id.clone(),
            status: status.to_string(),
            pending_soft_interrupts: None,
        });
    }

    /// Handle one worker command. Returns true when the worker should stop.
    fn handle_command(&mut self, command: PiSessionCommand, rpc: &PiRpc) -> bool {
        match command {
            PiSessionCommand::Stop => true,
            PiSessionCommand::Watch => {
                let _ = self.updates.send(Update::SessionConnected {
                    session_id: self.session_id.clone(),
                });
                self.emit_history(rpc);
                self.emit_identity();
                self.emit_status(if self.streaming { "generating" } else { "idle" });
                false
            }
            PiSessionCommand::Send {
                client_id,
                content,
                images,
            } => {
                let mut prompt = json!({"type": "prompt", "message": content});
                if !images.is_empty() {
                    prompt["images"] = Value::Array(
                        images
                            .iter()
                            .map(|(mime, data)| {
                                json!({"type": "image", "data": data, "mimeType": mime})
                            })
                            .collect(),
                    );
                }
                if self.streaming {
                    prompt["streamingBehavior"] = json!("steer");
                }
                match rpc.request_default(prompt) {
                    Ok(_) => {
                        self.emit(ApiEvent::MessageAccepted {
                            session_id: self.session_id.clone(),
                        });
                    }
                    Err(reason) => {
                        let _ = self.updates.send(Update::SendFailed {
                            session_id: self.session_id.clone(),
                            client_id,
                            reason,
                        });
                    }
                }
                false
            }
            PiSessionCommand::Inject {
                content,
                mode,
                display,
                reply,
            } => {
                let mut prompt = json!({"type": "prompt", "message": content});
                if self.streaming {
                    let behavior = match mode {
                        InjectMode::FollowUp => "followUp",
                        InjectMode::Steer | InjectMode::Auto => "steer",
                    };
                    prompt["streamingBehavior"] = json!(behavior);
                }
                match rpc.request_default(prompt) {
                    Ok(_) => {
                        if display {
                            self.emit(ApiEvent::PeerUserMessage {
                                session_id: self.session_id.clone(),
                                content: content.clone(),
                            });
                        }
                        if let Some(reply) = reply {
                            let _ = reply.send(Ok(()));
                        }
                    }
                    Err(reason) => {
                        if let Some(reply) = reply {
                            let _ = reply.send(Err(reason.clone()));
                        }
                        if let Some(binding) = self.subagent.clone() {
                            binding.set_status("error", Some(reason.clone()));
                            binding.deliver(tr_fmt(
                                "[subagent \"{}\" error]\n{}",
                                &[&binding.label, &reason],
                            ));
                        } else {
                            let _ = self.updates.send(Update::SendFailed {
                                session_id: self.session_id.clone(),
                                client_id: None,
                                reason,
                            });
                        }
                    }
                }
                false
            }
            PiSessionCommand::Cancel => {
                if let Err(error) = rpc.request(json!({"type": "abort"}), Duration::from_secs(15)) {
                    let _ = self.updates.send(Update::CommandFailed {
                        session_id: self.session_id.clone(),
                        reason: error,
                    });
                }
                false
            }
            PiSessionCommand::SetModel(model) => {
                let selected = self.models.iter().find_map(|candidate| {
                    let id = candidate.get("id").and_then(Value::as_str)?;
                    let provider = candidate.get("provider").and_then(Value::as_str).unwrap_or("");
                    let key = Self::model_key(provider, id);
                    (key == model || id == model).then(|| (provider.to_string(), id.to_string()))
                });
                let Some((provider, model_id)) = selected else {
                    let _ = self.updates.send(Update::CommandFailed {
                        session_id: self.session_id.clone(),
                        reason: tr_fmt("pi has no model named {}", &[&model]),
                    });
                    return false;
                };
                match rpc.request_default(json!({
                    "type": "set_model",
                    "provider": provider,
                    "modelId": model_id,
                })) {
                    Ok(_) => {
                        self.provider = Some(provider);
                        self.model_id = Some(model_id);
                        self.emit_identity();
                    }
                    Err(error) => {
                        let _ = self.updates.send(Update::CommandFailed {
                            session_id: self.session_id.clone(),
                            reason: error,
                        });
                    }
                }
                false
            }
            PiSessionCommand::Operation(operation) => self.handle_operation(operation, rpc),
            PiSessionCommand::Fork => {
                match rpc.request(json!({"type": "clone"}), Duration::from_secs(15)) {
                    Ok(data)
                        if data.get("cancelled").and_then(Value::as_bool) == Some(true) =>
                    {
                        return false;
                    }
                    Ok(_) => match rpc.request_default(json!({"type": "get_state"})) {
                        Ok(state) => {
                            if let Some(new_id) = state.get("sessionId").and_then(Value::as_str) {
                                let session = match sessions::find_session(new_id) {
                                    Some(meta) => meta.info("idle"),
                                    None => session_info_from_state(new_id, &state, None),
                                };
                                let _ = self.updates.send(Update::SessionForked { session });
                            }
                        }
                        Err(error) => {
                            let _ = self.updates.send(Update::CommandFailed {
                                session_id: self.session_id.clone(),
                                reason: error,
                            });
                        }
                    },
                    Err(error) => {
                        let _ = self.updates.send(Update::CommandFailed {
                            session_id: self.session_id.clone(),
                            reason: error,
                        });
                    }
                }
                // The pi process now points at the forked session file; stop
                // this worker so the old panel re-attaches its own file.
                true
            }
        }
    }

    fn handle_operation(&mut self, operation: SessionOperation, rpc: &PiRpc) -> bool {
        match operation {
            SessionOperation::Rename(name) => {
                let name = name.unwrap_or_default();
                match rpc.request_default(json!({"type": "set_session_name", "name": name})) {
                    Ok(_) => {
                        self.emit(ApiEvent::SessionRenamed {
                            session_id: self.session_id.clone(),
                            title: Some(name.clone()).filter(|name| !name.is_empty()),
                            display_title: name,
                        });
                    }
                    Err(error) => {
                        let _ = self.updates.send(Update::CommandFailed {
                            session_id: self.session_id.clone(),
                            reason: error,
                        });
                    }
                }
                false
            }
            SessionOperation::Compact => {
                match rpc.request(json!({"type": "compact"}), Duration::from_secs(120)) {
                    Ok(_) => self.emit_history(rpc),
                    Err(error) => {
                        let _ = self.updates.send(Update::CommandFailed {
                            session_id: self.session_id.clone(),
                            reason: error,
                        });
                    }
                }
                false
            }
            SessionOperation::SetEffort(level) => {
                match rpc.request_default(json!({"type": "set_thinking_level", "level": level})) {
                    Ok(_) => {
                        self.thinking_level = Some(level.clone());
                        self.emit_identity();
                        let _ = self.updates.send(Update::EffortSettled {
                            session_id: self.session_id.clone(),
                            effort: level,
                            error: None,
                        });
                    }
                    Err(error) => {
                        let _ = self.updates.send(Update::EffortSettled {
                            session_id: self.session_id.clone(),
                            effort: level,
                            error: Some(error),
                        });
                    }
                }
                false
            }
            SessionOperation::SetSaved(saved, label) => {
                let _ = self.updates.send(Update::SessionSaved {
                    session_id: self.session_id.clone(),
                    saved,
                    label,
                });
                false
            }
            SessionOperation::Clear => {
                // A fresh pi session has a new id; let the workspace heal the
                // panel into a new draft instead of silently swapping ids.
                let _ = rpc.request(json!({"type": "new_session"}), Duration::from_secs(15));
                let _ = self.updates.send(Update::SessionMissing {
                    session_id: self.session_id.clone(),
                    reason: "session cleared".into(),
                });
                true
            }
            SessionOperation::Rewind(_)
            | SessionOperation::RewindUndo
            | SessionOperation::AppletAction { .. }
            | SessionOperation::CloseApplet(_) => false,
        }
    }

    fn handle_event(&mut self, record: Value) {
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "agent_start" => {
                self.streaming = true;
                self.last_assistant.clear();
                self.last_error = None;
                if let Some(binding) = self.subagent.clone() {
                    binding.set_status("running", None);
                }
                self.emit_status("generating");
            }
            "message_update" => self.handle_message_update(&record),
            "message_end" => self.handle_message_end(&record),
            "tool_execution_start" => {
                let call_id = record
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = record
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if self.started_tools.insert(call_id.clone()) {
                    self.emit(ApiEvent::ToolStart {
                        session_id: self.session_id.clone(),
                        call_id: call_id.clone(),
                        name,
                    });
                    if let Some(args) = record.get("args")
                        && !args.is_null()
                    {
                        let delta = args.to_string();
                        self.tool_input.insert(call_id.clone(), delta.clone());
                        self.emit(ApiEvent::ToolInputDelta {
                            session_id: self.session_id.clone(),
                            call_id,
                            delta,
                        });
                    }
                }
                self.emit_status("running_tools");
            }
            "tool_execution_update" => {
                let call_id = record
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let text = tool_result_text(record.get("partialResult").unwrap_or(&Value::Null));
                if text.is_empty() {
                    return;
                }
                let previous = self.partial_outputs.get(&call_id).cloned().unwrap_or_default();
                if text.len() > previous.len() && text.starts_with(&previous) {
                    let delta = text[previous.len()..].to_string();
                    self.partial_outputs.insert(call_id.clone(), text);
                    self.emit(ApiEvent::ToolOutputDelta {
                        session_id: self.session_id.clone(),
                        call_id,
                        delta,
                    });
                }
            }
            "tool_execution_end" => {
                let call_id = record
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = record
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if self.started_tools.insert(call_id.clone()) {
                    self.emit(ApiEvent::ToolStart {
                        session_id: self.session_id.clone(),
                        call_id: call_id.clone(),
                        name: name.clone(),
                    });
                }
                let output = tool_result_text(record.get("result").unwrap_or(&Value::Null));
                let is_error = record
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.partial_outputs.remove(&call_id);
                self.emit(ApiEvent::ToolDone {
                    session_id: self.session_id.clone(),
                    call_id,
                    name,
                    output,
                    error: is_error.then(|| tr("Tool failed").to_string()),
                });
                if self.streaming {
                    self.emit_status("generating");
                }
            }
            "agent_end" => {
                if record.get("willRetry").and_then(Value::as_bool) == Some(true) {
                    self.emit(ApiEvent::ConnectionPhase {
                        session_id: self.session_id.clone(),
                        phase: "retrying".into(),
                    });
                }
            }
            "agent_settled" => {
                let aborted = record
                    .get("aborted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if aborted {
                    self.emit(ApiEvent::TurnStopped {
                        session_id: self.session_id.clone(),
                        reason: TurnStopReason::Interrupted,
                        message: "Interrupted".into(),
                        provider_stop_reason: None,
                    });
                }
                self.streaming = false;
                self.emit(ApiEvent::ConnectionPhase {
                    session_id: self.session_id.clone(),
                    phase: String::new(),
                });
                self.emit(ApiEvent::TurnDone {
                    session_id: self.session_id.clone(),
                    success: Some(!aborted),
                    stop_reason: aborted.then_some(TurnStopReason::Interrupted),
                    pending_soft_interrupts: Some(0),
                });
                self.emit_status("idle");
                if let Some(binding) = self.subagent.clone() {
                    let status = if aborted {
                        "aborted"
                    } else if self.last_error.is_some() {
                        "error"
                    } else {
                        "done"
                    };
                    let output = self.last_assistant.clone();
                    binding.set_status(status, Some(output.clone()));
                    let detail = if let Some(error) = &self.last_error {
                        error.clone()
                    } else if output.trim().is_empty() {
                        tr("(no output)").to_string()
                    } else {
                        output
                    };
                    binding.deliver(tr_fmt(
                        "[subagent \"{}\" {}]\n{}",
                        &[&binding.label, status, &detail],
                    ));
                }
            }
            "auto_retry_start" => {
                let attempt = record.get("attempt").and_then(Value::as_u64).unwrap_or(1);
                let max = record.get("maxAttempts").and_then(Value::as_u64).unwrap_or(attempt);
                self.emit(ApiEvent::ConnectionPhase {
                    session_id: self.session_id.clone(),
                    phase: format!("retrying ({attempt}/{max})"),
                });
            }
            "auto_retry_end" => {
                self.emit(ApiEvent::ConnectionPhase {
                    session_id: self.session_id.clone(),
                    phase: String::new(),
                });
            }
            "compaction_start" => self.emit_status("compacting"),
            "compaction_end" => {
                self.emit_status(if self.streaming { "generating" } else { "idle" });
            }
            "session_info_changed" => {
                let name = record
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.emit(ApiEvent::SessionRenamed {
                    session_id: self.session_id.clone(),
                    title: name.clone(),
                    display_title: name.unwrap_or_default(),
                });
            }
            "thinking_level_changed" => {
                if let Some(level) = record.get("level").and_then(Value::as_str) {
                    self.thinking_level = Some(level.to_string());
                    self.emit_identity();
                }
            }
            "extension_error" => {
                eprintln!(
                    "pi desktop: extension error in {}: {}",
                    self.session_id,
                    record
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                );
            }
            _ => {}
        }
    }

    fn handle_message_update(&mut self, record: &Value) {
        let Some(update) = record.get("assistantMessageEvent") else {
            return;
        };
        match update.get("type").and_then(Value::as_str).unwrap_or("") {
            "text_delta" => {
                if let Some(delta) = update.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.emit(ApiEvent::TextDelta {
                        session_id: self.session_id.clone(),
                        text: delta.to_string(),
                        message_id: None,
                    });
                }
            }
            "thinking_delta" => {
                if let Some(delta) = update.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.emit(ApiEvent::ReasoningDelta {
                        session_id: self.session_id.clone(),
                        text: delta.to_string(),
                    });
                }
            }
            "thinking_end" => {
                self.emit(ApiEvent::ReasoningDone {
                    session_id: self.session_id.clone(),
                    duration_secs: None,
                });
            }
            "toolcall_start" => {
                let call_id = update
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = update
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if let Some(index) = update.get("contentIndex").and_then(Value::as_i64) {
                    self.content_index_calls.insert(index, call_id.clone());
                }
                if self.started_tools.insert(call_id.clone()) {
                    self.emit(ApiEvent::ToolStart {
                        session_id: self.session_id.clone(),
                        call_id,
                        name,
                    });
                }
            }
            "toolcall_delta" => {
                let call_id = update
                    .get("contentIndex")
                    .and_then(Value::as_i64)
                    .and_then(|index| self.content_index_calls.get(&index))
                    .cloned()
                    .unwrap_or_default();
                if let Some(delta) = update.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.tool_input
                        .entry(call_id.clone())
                        .or_default()
                        .push_str(delta);
                    self.emit(ApiEvent::ToolInputDelta {
                        session_id: self.session_id.clone(),
                        call_id,
                        delta: delta.to_string(),
                    });
                }
            }
            "toolcall_end" => {
                let Some(tool_call) = update.get("toolCall") else {
                    return;
                };
                let call_id = tool_call
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = tool_call
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if self.started_tools.insert(call_id.clone()) {
                    self.emit(ApiEvent::ToolStart {
                        session_id: self.session_id.clone(),
                        call_id: call_id.clone(),
                        name,
                    });
                }
                let sent = self.tool_input.get(&call_id).cloned().unwrap_or_default();
                if sent.is_empty() {
                    let arguments = tool_call.get("arguments").cloned().unwrap_or(Value::Null);
                    let delta = if arguments.is_null() {
                        "{}".to_string()
                    } else {
                        arguments.to_string()
                    };
                    self.tool_input.insert(call_id.clone(), delta.clone());
                    self.emit(ApiEvent::ToolInputDelta {
                        session_id: self.session_id.clone(),
                        call_id,
                        delta,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_message_end(&mut self, record: &Value) {
        let message = record.get("message").unwrap_or(&Value::Null);
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let stop_reason = message
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("");
        match stop_reason {
            "error" => {
                let error = message
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .unwrap_or(tr("provider request failed"));
                self.last_error = Some(error.to_string());
                self.emit(ApiEvent::Error {
                    code: ErrorCode::Internal,
                    message: error.to_string(),
                });
            }
            "aborted" => {}
            _ => {}
        }
        let (text, _) = sessions::content_text_and_images(
            message.get("content").unwrap_or(&Value::Null),
        );
        if !text.trim().is_empty() {
            self.last_assistant = text;
        }
        if let Some(usage) = message.get("usage").filter(|usage| usage.is_object()) {
            let (input, output, cache_read, cache_write) = sessions::usage_counters(usage);
            if input > 0 || output > 0 || cache_read > 0 || cache_write > 0 {
                self.emit(ApiEvent::TokenUsage {
                    session_id: self.session_id.clone(),
                    input,
                    output,
                    prompt_tokens: Some(input + cache_read + cache_write),
                    cache_read_input: Some(cache_read),
                    cache_creation_input: Some(cache_write),
                    cache_write_ttls: None,
                    pricing: None,
                    effective_budget: None,
                });
            }
        }
    }
}

/// Flatten a pi tool result (or partial result) into display text.
fn tool_result_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(object) => {
            if let Some(content) = object.get("content") {
                let (text, _) = sessions::content_text_and_images(content);
                if !text.is_empty() {
                    return text;
                }
            }
            if let Some(text) = object.get("text").and_then(Value::as_str) {
                return text.to_string();
            }
            serde_json::to_string(value).unwrap_or_default()
        }
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn session_worker(
    session_id: &str,
    rpc: PiRpc,
    initial: Option<Value>,
    commands: Receiver<PiSessionCommand>,
    context: BridgeContext,
    subagent: Option<SubagentBinding>,
) {
    let updates = context.updates.clone();
    let mut state = WorkerState::new(session_id.to_string(), updates.clone(), subagent);
    let initial_state = match initial {
        Some(state) => state,
        None => match fetch_state(&rpc) {
            Ok(state) => state,
            Err(error) => {
                let _ = updates.send(Update::SessionLost {
                    session_id: session_id.to_string(),
                    reason: error,
                });
                rpc.shutdown();
                return;
            }
        },
    };
    state.apply_state(&initial_state);
    state.streaming = initial_state
        .get("isStreaming")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let _ = updates.send(Update::SessionConnected {
        session_id: session_id.to_string(),
    });
    state.emit_history(&rpc);
    if let Ok(data) = rpc.request_default(json!({"type": "get_available_models"})) {
        state.models = data
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
    }
    state.emit_identity();
    if let Some(name) = initial_state
        .get("sessionName")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    {
        state.emit(ApiEvent::SessionRenamed {
            session_id: session_id.to_string(),
            title: Some(name.to_string()),
            display_title: name.to_string(),
        });
    }
    state.emit_status(if state.streaming { "generating" } else { "idle" });
    for content in context.subagents.take_pending(session_id) {
        state.handle_command(
            PiSessionCommand::Inject {
                content,
                mode: InjectMode::FollowUp,
                display: true,
                reply: None,
            },
            &rpc,
        );
    }

    let mut detached = false;
    loop {
        let mut stop = false;
        while let Ok(command) = commands.try_recv() {
            if state.handle_command(command, &rpc) {
                stop = true;
                break;
            }
        }
        if stop {
            detached = true;
            break;
        }
        if rpc.is_closed() {
            break;
        }
        if let Some(record) = rpc.next_event(EVENT_POLL) {
            state.handle_event(record);
        }
    }

    if !detached && rpc.is_closed() {
        let _ = updates.send(Update::SessionLost {
            session_id: session_id.to_string(),
            reason: rpc.exit_message(),
        });
    }
    rpc.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_for(
        bridge: &Bridge,
        seen: &mut Vec<Update>,
        timeout: Duration,
        mut done: impl FnMut(&[Update]) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            seen.extend(bridge.drain());
            if done(seen) || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "requires a local pi install and model credentials"]
    fn live_pi_session_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let bridge = spawn(None);
        let mut updates = Vec::new();
        wait_for(&bridge, &mut updates, Duration::from_secs(10), |updates| {
            updates.iter().any(|u| matches!(u, Update::Connected))
        });
        assert!(
            updates.iter().any(|u| matches!(u, Update::Connected)),
            "bridge did not connect"
        );
        let cwd = temp.path().to_string_lossy().into_owned();
        bridge.send(Command::CreateSession {
            working_dir: Some(cwd),
            request_id: Some("startup://draft/test".into()),
        });
        wait_for(&bridge, &mut updates, Duration::from_secs(40), |updates| {
            updates
                .iter()
                .any(|u| matches!(u, Update::SessionCreated { .. }))
        });
        let session_id = updates
            .iter()
            .find_map(|u| match u {
                Update::SessionCreated { session, .. } => Some(session.session_id.clone()),
                _ => None,
            })
            .expect("session created");
        wait_for(&bridge, &mut updates, Duration::from_secs(20), |updates| {
            updates.iter().any(|u| {
                matches!(u, Update::History { session_id: id, .. } if id == &session_id)
            })
        });
        assert!(
            updates.iter().any(|u| matches!(u, Update::History { .. })),
            "history arrived"
        );
        bridge.send(Command::Send {
            session_id: session_id.clone(),
            client_id: Some("c1".into()),
            content: "Reply with exactly: pong".into(),
            images: Vec::new(),
        });
        wait_for(&bridge, &mut updates, Duration::from_secs(120), |updates| {
            updates.iter().any(|u| {
                matches!(
                    u,
                    Update::Event {
                        event: ApiEvent::TurnDone { .. },
                        ..
                    }
                )
            })
        });
        let text: String = updates
            .iter()
            .filter_map(|u| match u {
                Update::Event {
                    event: ApiEvent::TextDelta { text, .. },
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        eprintln!("streamed text: {text:?}");
        assert!(text.contains("pong"), "streamed text was {text:?}");
        bridge.send(Command::Unwatch { session_id });
    }

    /// Opt-in end-to-end check: a real parent session calls the built-in
    /// subagent tool, the child reports progress and finishes, and the parent
    /// receives both messages. Run with:
    /// `cargo test -p jcode-desktop-harness live_subagent_roundtrip -- --ignored --nocapture`
    #[test]
    #[ignore = "requires a local pi install and model credentials"]
    #[allow(unsafe_code)]
    fn live_subagent_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[agents]\nsubagents = true\nswarm = false\n").unwrap();
        // SAFETY: this ignored test runs alone against a dedicated temp config.
        unsafe {
            std::env::set_var("PI_GUI_CONFIG", &config);
        }
        let workdir = temp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let bridge = spawn(None);
        let mut updates = Vec::new();
        wait_for(&bridge, &mut updates, Duration::from_secs(15), |updates| {
            updates.iter().any(|u| matches!(u, Update::Connected))
        });
        assert!(
            updates.iter().any(|u| matches!(u, Update::Connected)),
            "bridge did not connect"
        );
        bridge.send(Command::CreateSession {
            working_dir: Some(workdir.to_string_lossy().into_owned()),
            request_id: Some("startup://draft/subagent-live".into()),
        });
        wait_for(&bridge, &mut updates, Duration::from_secs(40), |updates| {
            updates
                .iter()
                .any(|u| matches!(u, Update::SessionCreated { .. }))
        });
        let session_id = updates
            .iter()
            .find_map(|u| match u {
                Update::SessionCreated { session, .. } => Some(session.session_id.clone()),
                _ => None,
            })
            .expect("session created");
        wait_for(&bridge, &mut updates, Duration::from_secs(20), |updates| {
            updates.iter().any(|u| {
                matches!(u, Update::History { session_id: id, .. } if id == &session_id)
            })
        });
        bridge.send(Command::Send {
            session_id: session_id.clone(),
            client_id: Some("c1".into()),
            content: "Call the subagent tool exactly once with label \"probe\" and task \"Call subagent_report with kind progress and message pong-from-child, then reply with exactly CHILD_OK and stop.\" After the subagent starts, reply with exactly PARENT_OK and stop. Do not call any other tools.".into(),
            images: Vec::new(),
        });

        let mut child = None;
        let deadline = Instant::now() + Duration::from_secs(240);
        while Instant::now() < deadline {
            updates.extend(bridge.drain());
            child = subagents::all_records()
                .into_iter()
                .find(|record| record.parent_session_id == session_id);
            let reports = updates
                .iter()
                .filter_map(|u| match u {
                    Update::Event {
                        event: ApiEvent::PeerUserMessage { content, .. },
                        ..
                    } => Some(content.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let child_done = child
                .as_ref()
                .is_some_and(|record| record.status != "running");
            if child_done
                && reports
                    .iter()
                    .any(|content| content.contains("pong-from-child"))
                && reports.iter().any(|content| content.contains("CHILD_OK"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let child = child.expect("parent never spawned a child subagent");
        eprintln!(
            "child: id={} label={} status={} file={:?}",
            child.session_id, child.label, child.status, child.session_file
        );
        eprintln!("child output: {:?}", child.last_output);
        let reports = updates
            .iter()
            .filter_map(|u| match u {
                Update::Event {
                    event: ApiEvent::PeerUserMessage { content, .. },
                    ..
                } => Some(content.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        eprintln!("parent reports: {reports:#?}");
        assert_eq!(child.status, "done");
        assert_eq!(child.label, "probe");
        assert!(child.last_output.contains("CHILD_OK"));
        assert!(
            reports
                .iter()
                .any(|content| content.contains("pong-from-child")),
            "parent did not receive the child progress report: {reports:?}"
        );
        assert!(
            reports.iter().any(|content| content.contains("CHILD_OK")),
            "parent did not receive the child final result: {reports:?}"
        );
        let child_file = child.session_file.expect("child session file");
        let header = std::fs::read_to_string(&child_file).unwrap();
        assert!(
            header.lines().next().unwrap_or_default().contains("parentSession"),
            "child session header must point at its parent"
        );
        bridge.send(Command::Unwatch {
            session_id: session_id.clone(),
        });
        unsafe {
            std::env::remove_var("PI_GUI_CONFIG");
        }
    }

    /// Opt-in end-to-end check: with Swarm mode on and Subagents off, a real
    /// parent session starts two workers with one swarm call and receives both
    /// results. Run with:
    /// `cargo test -p jcode-desktop-harness live_swarm_roundtrip -- --ignored --nocapture`
    #[test]
    #[ignore = "requires a local pi install and model credentials"]
    #[allow(unsafe_code)]
    fn live_swarm_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[agents]\nsubagents = false\nswarm = true\n").unwrap();
        // SAFETY: this ignored test runs alone against a dedicated temp config.
        unsafe {
            std::env::set_var("PI_GUI_CONFIG", &config);
        }
        let workdir = temp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let bridge = spawn(None);
        let mut updates = Vec::new();
        wait_for(&bridge, &mut updates, Duration::from_secs(15), |updates| {
            updates.iter().any(|u| matches!(u, Update::Connected))
        });
        assert!(
            updates.iter().any(|u| matches!(u, Update::Connected)),
            "bridge did not connect"
        );
        bridge.send(Command::CreateSession {
            working_dir: Some(workdir.to_string_lossy().into_owned()),
            request_id: Some("startup://draft/swarm-live".into()),
        });
        wait_for(&bridge, &mut updates, Duration::from_secs(40), |updates| {
            updates
                .iter()
                .any(|u| matches!(u, Update::SessionCreated { .. }))
        });
        let session_id = updates
            .iter()
            .find_map(|u| match u {
                Update::SessionCreated { session, .. } => Some(session.session_id.clone()),
                _ => None,
            })
            .expect("session created");
        wait_for(&bridge, &mut updates, Duration::from_secs(20), |updates| {
            updates.iter().any(|u| {
                matches!(u, Update::History { session_id: id, .. } if id == &session_id)
            })
        });
        bridge.send(Command::Send {
            session_id: session_id.clone(),
            client_id: Some("c1".into()),
            content: "Call the swarm tool exactly once with tasks: label \"alpha\" task \"Reply with exactly ALPHA_OK and stop.\" and label \"beta\" task \"Reply with exactly BETA_OK and stop.\" Then reply with exactly PARENT_OK and stop. Do not call any other tools.".into(),
            images: Vec::new(),
        });

        let mut children = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(240);
        while Instant::now() < deadline {
            updates.extend(bridge.drain());
            children = subagents::all_records()
                .into_iter()
                .filter(|record| record.parent_session_id == session_id)
                .collect();
            let alpha = children.iter().find(|record| record.label == "alpha");
            let beta = children.iter().find(|record| record.label == "beta");
            let alpha_done = alpha.is_some_and(|record| {
                record.status != "running" && record.last_output.contains("ALPHA_OK")
            });
            let beta_done = beta.is_some_and(|record| {
                record.status != "running" && record.last_output.contains("BETA_OK")
            });
            let reports = updates
                .iter()
                .filter_map(|u| match u {
                    Update::Event {
                        event: ApiEvent::PeerUserMessage { content, .. },
                        ..
                    } => Some(content.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if alpha_done
                && beta_done
                && reports.iter().any(|content| content.contains("ALPHA_OK"))
                && reports.iter().any(|content| content.contains("BETA_OK"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for record in &children {
            eprintln!(
                "swarm worker: id={} label={} status={} output={:?}",
                record.session_id, record.label, record.status, record.last_output
            );
        }
        let alpha = children
            .iter()
            .find(|record| record.label == "alpha")
            .expect("swarm never started the alpha worker");
        let beta = children
            .iter()
            .find(|record| record.label == "beta")
            .expect("swarm never started the beta worker");
        let reports = updates
            .iter()
            .filter_map(|u| match u {
                Update::Event {
                    event: ApiEvent::PeerUserMessage { content, .. },
                    ..
                } => Some(content.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        eprintln!("parent reports: {reports:#?}");
        assert_eq!(alpha.status, "done");
        assert_eq!(beta.status, "done");
        assert!(alpha.last_output.contains("ALPHA_OK"));
        assert!(beta.last_output.contains("BETA_OK"));
        assert!(
            reports.iter().any(|content| content.contains("ALPHA_OK")),
            "parent did not receive the alpha result: {reports:?}"
        );
        assert!(
            reports.iter().any(|content| content.contains("BETA_OK")),
            "parent did not receive the beta result: {reports:?}"
        );
        for record in [alpha, beta] {
            let file = record.session_file.clone().expect("worker session file");
            let header = std::fs::read_to_string(&file).unwrap();
            assert!(
                header.lines().next().unwrap_or_default().contains("parentSession"),
                "swarm worker session header must point at its parent"
            );
        }
        bridge.send(Command::Unwatch {
            session_id: session_id.clone(),
        });
        unsafe {
            std::env::remove_var("PI_GUI_CONFIG");
        }
    }
}
