//! pi-backed harness bridge.
//!
//! Replaces the jcode daemon connection with one `pi --mode rpc` process per
//! attached session, translating pi's JSONL events into the desktop's
//! [`Update`]/[`ApiEvent`] surface so the existing GPUI workspace keeps
//! working unchanged.

mod coordination;
mod grants;
mod launch;
mod memory;
mod messages;
mod projects;
mod prompts;
mod questions;
mod rpc;
mod sessions;
pub(crate) mod subagents;
mod tools;
mod usage;
#[cfg(test)]
mod e2e_tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use copie_desktop_i18n::{tr, tr_fmt};
use jcode_sdk::api::ErrorCode;
use jcode_sdk::{
    ApiEvent, ModelRouteInfo, SessionInfo, TurnStopReason,
};
use serde_json::{Value, json};

/// Public read-only memory health summary for Desktop Settings.
pub(crate) fn memory_health_summary() -> Value {
    memory::MemoryStore::health_summary()
}

use crate::harness::{Bridge, Command, SessionOperation, Update, UpdateSender};
pub(crate) use launch::PiLaunch;
use rpc::PiRpc;
use subagents::{BridgeContext, ControlServer, SubagentBinding, SubagentStore};

const EVENT_POLL: Duration = Duration::from_millis(15);
/// Retry a prompt pi held for compaction after this long even without a
/// `compaction_end` event, so a missed event can never strand the prompt.
const DEFERRED_PROMPT_RETRY: Duration = Duration::from_secs(5);
/// Upper bound on prompts held while pi compacts; beyond this the send is
/// refused instead of growing the queue without limit.
const MAX_DEFERRED_PROMPTS: usize = 64;
const STATE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long to wait for a `copie-rewind` command to shrink the context.
const REWIND_POLL_ATTEMPTS: usize = 60;
const REWIND_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// User prompts on the active branch of a pi `get_entries` reply, oldest
/// first. Compaction summaries and other non-user entries are skipped, and
/// abandoned branches are ignored, so the list matches the desktop's prompt
/// numbering even after compaction or an earlier rewind.
fn active_user_prompts(data: &Value) -> Vec<&Value> {
    let Some(entries) = data.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let by_id: HashMap<&str, &Value> = entries
        .iter()
        .filter_map(|entry| Some((entry.get("id")?.as_str()?, entry)))
        .collect();
    let mut chain = Vec::new();
    let mut leaf = data.get("leafId").and_then(Value::as_str);
    while let Some(id) = leaf {
        let Some(entry) = by_id.get(id) else {
            break;
        };
        chain.push(*entry);
        leaf = entry.get("parentId").and_then(Value::as_str);
    }
    chain.reverse();
    chain
        .into_iter()
        .filter(|entry| {
            if entry.get("type").and_then(Value::as_str) != Some("message") {
                return false;
            }
            let message = &entry["message"];
            if message.get("role").and_then(Value::as_str) != Some("user") {
                return false;
            }
            let (text, images) = sessions::content_text_and_images(&message["content"]);
            !text.trim().is_empty() || !images.is_empty()
        })
        .collect()
}

type SharedWorkers = Arc<Mutex<HashMap<String, Sender<PiSessionCommand>>>>;
type SharedWatched = Arc<Mutex<HashSet<String>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InjectMode {
    /// Steer a streaming turn; start a normal turn when idle.
    Auto,
    Steer,
    FollowUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunTrigger {
    Task,
    ParentMessage,
    Resume,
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
        trigger: RunTrigger,
    },
    Cancel,
    SetModel(String),
    RefreshRuntime,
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
    copie_desktop_model::providers::ensure_agent_dir();
    subagents::reset_stale_running();
    let workers: SharedWorkers = Arc::new(Mutex::new(HashMap::new()));
    let watched: SharedWatched = Arc::new(Mutex::new(HashSet::new()));
    let (control, listener) = match subagents::bind_control() {
        Ok((listener, info)) => (info, Some(listener)),
        Err(error) => {
            eprintln!("copie: {error}; subagents are unavailable");
            (subagents::disabled_control(), None)
        }
    };
    let context = BridgeContext::new(
        workers.clone(),
        watched,
        updates.clone(),
        Arc::new(SubagentStore::default()),
        control,
        Arc::new(Mutex::new(HashSet::new())),
    );
    // Background wake can be switched off in `[agents]`; the delivery policy
    // reads the same switch the extension uses for its tool matrix.
    context
        .policy
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .set_background_wake(subagents::config().background_wake);
    let control_server: Option<ControlServer> = listener
        .map(|listener| subagents::serve_control(listener, context.clone()));

    // Announce the catalog and connected state off the command loop.
    {
        let updates = updates.clone();
        let context = context.clone();
        let _ = std::thread::Builder::new()
            .name("pi-bridge-catalog".into())
            .spawn(move || {
                // The Personal Agent session exists before the first catalog so
                // the sidebar can pin it on startup.
                ensure_personal_session(&context);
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
                lock_watched(&context.watched).insert(session_id.clone());
                if route(&workers, &session_id, PiSessionCommand::Watch) {
                    flush_pending(&context, &session_id);
                    continue;
                }
                spawn_resume(context.clone(), session_id);
            }
            Command::Unwatch { session_id } => {
                lock_watched(&context.watched).remove(&session_id);
                unwatch_session(&workers, &session_id);
            }
            Command::RelocatePersonal {
                working_dir,
                request_id,
            } => {
                let context = context.clone();
                let updates = updates.clone();
                let _ = std::thread::Builder::new()
                    .name("pi-relocate-personal".into())
                    .spawn(move || {
                        if let Err(reason) = relocate_personal(&context, &working_dir) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: request_id.unwrap_or_else(|| "personal".into()),
                                reason,
                            });
                        }
                    });
            }
            Command::Send {
                session_id,
                client_id,
                content,
                images,
            } => {
                // Anything queued while the session was idle lands before the
                // person's next message, so a report is never missed.
                flush_pending(&context, &session_id);
                let command = PiSessionCommand::Send {
                    client_id: client_id.clone(),
                    content,
                    images,
                };
                dispatch_or_resume(
                    context.clone(),
                    session_id,
                    command,
                    DispatchFailure::Send { client_id },
                );
            }
            Command::Cancel { session_id } => {
                route(&workers, &session_id, PiSessionCommand::Cancel);
            }
            Command::SetModel { session_id, model } => {
                dispatch_or_resume(
                    context.clone(),
                    session_id,
                    PiSessionCommand::SetModel(model),
                    DispatchFailure::Command,
                );
            }
            Command::SessionOperation {
                session_id,
                operation,
            } => {
                dispatch_or_resume(
                    context.clone(),
                    session_id,
                    PiSessionCommand::Operation(operation),
                    DispatchFailure::Command,
                );
            }
            Command::Fork { session_id } => {
                dispatch_or_resume(
                    context.clone(),
                    session_id,
                    PiSessionCommand::Fork,
                    DispatchFailure::Command,
                );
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
            Command::RefreshRuntime { session_id } => {
                dispatch_or_resume(
                    context.clone(),
                    session_id,
                    PiSessionCommand::RefreshRuntime,
                    DispatchFailure::Command,
                );
            }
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

fn lock_watched(watched: &SharedWatched) -> std::sync::MutexGuard<'_, HashSet<String>> {
    watched.lock().unwrap_or_else(|error| error.into_inner())
}

fn route(workers: &SharedWorkers, session_id: &str, command: PiSessionCommand) -> bool {
    route_command(workers, session_id, command).is_ok()
}

/// Hand a command to the session worker, or give it back when no live worker
/// owns the session (its idle worker was reaped, or its pi process died).
fn route_command(
    workers: &SharedWorkers,
    session_id: &str,
    command: PiSessionCommand,
) -> Result<(), PiSessionCommand> {
    let mut map = lock_workers(workers);
    let Some(worker) = map.get(session_id) else {
        return Err(command);
    };
    match worker.send(command) {
        Ok(()) => Ok(()),
        Err(error) => {
            map.remove(session_id);
            Err(error.0)
        }
    }
}

enum DispatchFailure {
    Send { client_id: Option<String> },
    Command,
}

enum ResumeRouteError {
    Missing,
    Failed(String),
}

/// Route a command to its worker, resuming the session first when the worker
/// is gone. Idle workers are reaped after 30 minutes, so a message sent later
/// must reattach the session instead of failing as disconnected.
fn dispatch_or_resume(
    context: BridgeContext,
    session_id: String,
    command: PiSessionCommand,
    failure: DispatchFailure,
) {
    let Err(command) = route_command(&context.workers, &session_id, command) else {
        return;
    };
    let updates = context.updates.clone();
    let _ = std::thread::Builder::new()
        .name("pi-resume-dispatch".into())
        .spawn(move || match resume_and_route(&context, &session_id, command) {
            Ok(()) => {}
            Err(ResumeRouteError::Missing) if matches!(failure, DispatchFailure::Send { .. }) => {
                let _ = updates.send(Update::SessionMissing {
                    session_id,
                    reason: tr("session file not found").into(),
                });
            }
            Err(error) => {
                let reason = match error {
                    ResumeRouteError::Missing => tr("session file not found").into(),
                    ResumeRouteError::Failed(reason) => reason,
                };
                let _ = match failure {
                    DispatchFailure::Send { client_id } => updates.send(Update::SendFailed {
                        session_id,
                        client_id,
                        reason,
                    }),
                    DispatchFailure::Command => updates.send(Update::CommandFailed {
                        session_id,
                        reason,
                    }),
                };
            }
        });
}

fn resume_and_route(
    context: &BridgeContext,
    session_id: &str,
    command: PiSessionCommand,
) -> Result<(), ResumeRouteError> {
    if sessions::find_session(session_id).is_none() {
        return Err(ResumeRouteError::Missing);
    }
    subagents::start_resume(context, session_id).map_err(ResumeRouteError::Failed)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut command = command;
    loop {
        match route_command(&context.workers, session_id, command) {
            Ok(()) => return Ok(()),
            Err(returned) => {
                command = returned;
                if Instant::now() >= deadline {
                    return Err(ResumeRouteError::Failed(
                        tr("session is not connected").into(),
                    ));
                }
                if !lock_workers(&context.workers).contains_key(session_id) {
                    let _ = subagents::start_resume(context, session_id);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

/// Send a prompt, retrying with an explicit streaming behavior when pi reports
/// that an agent turn is already in progress. The local streaming flag can lag
/// behind pi's real state when a report arrives right after a turn starts.
fn request_prompt(rpc: &PiRpc, mut prompt: Value, behavior: &str) -> Result<Value, String> {
    match rpc.request_default(prompt.clone()) {
        Ok(value) => Ok(value),
        Err(reason)
            if prompt.get("streamingBehavior").is_none() && is_processing_conflict(&reason) =>
        {
            prompt["streamingBehavior"] = json!(behavior);
            rpc.request_default(prompt)
        }
        Err(reason) => Err(reason),
    }
}

fn is_processing_conflict(reason: &str) -> bool {
    reason.contains("already processing") || reason.contains("streamingBehavior")
}

/// pi refuses every submission while its own compaction runs. That refusal is
/// backpressure, not a failed send: the prompt is held and delivered once
/// compaction ends.
fn is_compaction_conflict(reason: &str) -> bool {
    reason.contains("while compaction is in progress")
}

/// Detach the UI view without stopping the worker. Subagents and resumed
/// sessions keep their pi process; explicit shutdown/termination stops them.
fn unwatch_session(workers: &SharedWorkers, session_id: &str) {
    let _ = lock_workers(workers).contains_key(session_id);
}

/// Deliver reports queued for an idle session when it is opened or messaged.
/// Multiple reports are batched into one prompt so they cost one parent turn.
fn flush_pending(ctx: &BridgeContext, session_id: &str) {
    let pending = ctx.subagents.take_pending(session_id);
    if pending.is_empty() {
        return;
    }
    let content = if pending.len() == 1 {
        pending[0].clone()
    } else {
        format!(
            "[{} queued agent reports]\n\n{}",
            pending.len(),
            pending.join("\n\n---\n\n")
        )
    };
    if subagents::inject_to_worker(ctx, session_id, content, InjectMode::FollowUp, true).is_err() {
        for item in pending {
            ctx.subagents.push_pending(session_id, item);
        }
    }
}

/// Fork the Personal Agent into `working_dir`. The old session stays on disk as
/// history; project-lead ownership and queued reports move to the new id.
fn relocate_personal(ctx: &BridgeContext, working_dir: &str) -> Result<Value, String> {
    let target = PathBuf::from(working_dir.trim());
    if !target.is_dir() {
        return Err(format!(
            "working directory does not exist: {}",
            target.display()
        ));
    }
    let canonical = std::fs::canonicalize(&target).unwrap_or(target);
    let previous = projects::load_personal_at(&ctx.personal_dir)
        .ok_or_else(|| subagents::personal_not_registered_reason().to_string())?;
    let previous_cwd = PathBuf::from(&previous.cwd);
    let previous_cwd = std::fs::canonicalize(&previous_cwd).unwrap_or(previous_cwd);
    if canonical == previous_cwd {
        return Ok(json!({"relocated": false, "session_id": previous.session_id}));
    }
    // pi writes a session file only after its first message, so a Personal
    // session with no conversation has no file to fork. It still moves: a
    // fresh session in the new directory loses nothing.
    let old_session_file = personal_fork_source(&previous, |id| sessions::find_session(id));
    let launch = PiLaunch::resolve()?;
    let extensions = subagents::active_extensions()?;
    let session_token = ctx.control.issue_token();
    let env = subagents::AgentEnv {
        role: "personal".into(),
        ..Default::default()
    };
    let mut options = subagents::base_options(ctx, None, &env, &session_token);
    options.extensions = extensions;
    options.fork = old_session_file;
    let rpc = PiRpc::spawn_with(&launch, &canonical, None, &options)?;
    let state = match fetch_state(&rpc) {
        Ok(state) => state,
        Err(error) => {
            rpc.shutdown();
            ctx.control.revoke_token(&session_token);
            return Err(error);
        }
    };
    let Some(new_id) = state.get("sessionId").and_then(Value::as_str).map(str::to_string) else {
        rpc.shutdown();
        ctx.control.revoke_token(&session_token);
        return Err("pi did not report a new session id for the Personal Assistant".into());
    };
    ctx.control.bind_token(&session_token, &new_id);
    let session_file = state
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(str::to_string);
    let _ = rpc.request_default(json!({"type": "set_session_name", "name": subagents::personal_display_name()}));
    // Stop the old worker: its session file stays as history, never rewritten.
    if let Some(worker) = lock_workers(&ctx.workers).remove(&previous.session_id) {
        let _ = worker.send(PiSessionCommand::Stop);
    }
    sessions::clear_personal_live(&previous.session_id);
    sessions::mark_personal_live(&new_id);
    ctx.control.revoke_session(&previous.session_id);
    // Control ownership moves; the sidebar grouping does not change.
    ctx.subagents
        .reparent_children(&previous.session_id, &new_id);
    ctx.subagents.move_pending(&previous.session_id, &new_id);
    let mut record = previous.clone();
    record.previous_session_ids.push(previous.session_id.clone());
    record.session_id = new_id.clone();
    record.session_file = session_file;
    record.cwd = canonical.to_string_lossy().into_owned();
    record.updated_at_ms = subagents::now_ms();
    projects::save_personal_at(&ctx.personal_dir, &record)?;
    if let Some(mut old_record) = ctx.subagents.get(&previous.session_id) {
        old_record.role = None;
        old_record.label = subagents::personal_previous_label();
        old_record.updated_at_ms = subagents::now_ms();
        ctx.subagents.put(old_record);
    }
    let (tx, rx) = channel();
    let ctx_thread = ctx.clone();
    let worker_id = new_id.clone();
    let worker_tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("pi-session-{new_id}"))
        .spawn(move || {
            session_worker(&worker_id, rpc, Some(state), rx, ctx_thread, None, worker_tx);
            sessions::clear_personal_live(&worker_id);
        });
    if let Err(error) = spawned {
        sessions::clear_personal_live(&new_id);
        return Err(format!("could not start session worker: {error}"));
    }
    lock_workers(&ctx.workers).insert(new_id.clone(), tx);
    // The forked session may not have a file yet; the record describes it.
    let meta = sessions::find_session(&new_id).unwrap_or_else(|| sessions::personal_meta(&record));
    let _ = ctx.updates.send(Update::PersonalRelocated {
        session: meta.info("idle"),
        previous_session_id: previous.session_id.clone(),
    });
    Ok(json!({
        "relocated": true,
        "session_id": new_id,
        "previous_session_id": previous.session_id,
    }))
}

/// The session file to fork for a directory switch, or `None` when the
/// Personal session has no file yet (pi creates it with the first message).
fn personal_fork_source(
    record: &projects::PersonalRecord,
    find: impl Fn(&str) -> Option<sessions::SessionMeta>,
) -> Option<PathBuf> {
    record
        .session_file
        .as_deref()
        .filter(|file| !file.trim().is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| find(&record.session_id).map(|meta| meta.path).filter(|path| path.is_file()))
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

/// Make sure a Personal Agent session exists and is recorded in
/// `~/.copie/personal.json`. A restart reuses the recorded session; only a
/// missing one is created (in the recorded cwd, or the home directory).
/// What to do with the recorded Personal Agent session at startup.
#[derive(Debug)]
enum PersonalSessionPlan {
    /// The recorded session still has its file on disk, so pi can resume it.
    Reuse(sessions::SessionMeta),
    /// No usable session exists: pi writes a session file only after its first
    /// message, so a recorded id without a file has nothing to resume.
    Create { cwd: PathBuf },
}

/// Decide whether the recorded Personal session can be reused. `find` looks
/// the session up on disk; a recorded id whose file is missing (for example a
/// session that was created but never received a message) is recreated.
fn plan_personal_session(
    existing: Option<&projects::PersonalRecord>,
    find: impl Fn(&str) -> Option<sessions::SessionMeta>,
    home: impl FnOnce() -> PathBuf,
    is_dir: impl Fn(&std::path::Path) -> bool,
) -> PersonalSessionPlan {
    if let Some(record) = existing
        && let Some(meta) = find(&record.session_id)
    {
        return PersonalSessionPlan::Reuse(meta);
    }
    let cwd = existing
        .map(|record| PathBuf::from(&record.cwd))
        .filter(|path| is_dir(path))
        .unwrap_or_else(home);
    PersonalSessionPlan::Create { cwd }
}

fn ensure_personal_session(ctx: &BridgeContext) -> Option<sessions::SessionMeta> {
    if !subagents::config().personal {
        return None;
    }
    let existing = projects::load_personal_at(&ctx.personal_dir);
    let cwd = match plan_personal_session(
        existing.as_ref(),
        sessions::find_session,
        sessions::home_dir,
        |path| path.is_dir(),
    ) {
        PersonalSessionPlan::Reuse(meta) => return Some(meta),
        PersonalSessionPlan::Create { cwd } => cwd,
    };
    let launch = match PiLaunch::resolve() {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("copie: could not start the Personal Assistant: {error}");
            return None;
        }
    };
    let session_token = ctx.control.issue_token();
    let env = subagents::AgentEnv {
        role: "personal".into(),
        ..Default::default()
    };
    let mut options = subagents::base_options(ctx, None, &env, &session_token);
    if let Ok(extensions) = subagents::active_extensions() {
        options.extensions = extensions;
    }
    let rpc = match PiRpc::spawn_with(&launch, &cwd, None, &options) {
        Ok(rpc) => rpc,
        Err(error) => {
            eprintln!("copie: could not start the Personal Assistant: {error}");
            ctx.control.revoke_token(&session_token);
            return None;
        }
    };
    let state = match fetch_state(&rpc) {
        Ok(state) => state,
        Err(error) => {
            eprintln!("copie: could not start the Personal Assistant: {error}");
            rpc.shutdown();
            ctx.control.revoke_token(&session_token);
            return None;
        }
    };
    let Some(session_id) = state.get("sessionId").and_then(Value::as_str).map(str::to_string)
    else {
        rpc.shutdown();
        ctx.control.revoke_token(&session_token);
        return None;
    };
    ctx.control.bind_token(&session_token, &session_id);
    let session_file = state
        .get("sessionFile")
        .and_then(Value::as_str)
        .map(str::to_string);
    let _ = rpc.request_default(json!({"type": "set_session_name", "name": subagents::personal_display_name()}));
    let now = subagents::now_ms();
    let record = projects::PersonalRecord {
        session_id: session_id.clone(),
        session_file,
        cwd: cwd.to_string_lossy().into_owned(),
        previous_session_ids: existing
            .as_ref()
            .map(|record| record.previous_session_ids.clone())
            .unwrap_or_default(),
        created_at_ms: existing.as_ref().map_or(now, |record| record.created_at_ms),
        updated_at_ms: now,
    };
    if let Err(error) = projects::save_personal_at(&ctx.personal_dir, &record) {
        eprintln!("copie: could not record the Personal Assistant session: {error}");
    }
    let (tx, rx) = channel();
    let ctx_thread = ctx.clone();
    let worker_id = session_id.clone();
    // pi has not written this session's file yet, so the catalog learns about
    // it from this marker until the first message flushes the file.
    sessions::mark_personal_live(&session_id);
    let worker_tx = tx.clone();
    if std::thread::Builder::new()
        .name(format!("pi-session-{session_id}"))
        .spawn(move || {
            session_worker(&worker_id, rpc, Some(state), rx, ctx_thread, None, worker_tx);
            sessions::clear_personal_live(&worker_id);
        })
        .is_err()
    {
        sessions::clear_personal_live(&session_id);
        ctx.control.revoke_session(&session_id);
        return None;
    }
    lock_workers(&ctx.workers).insert(session_id.clone(), tx);
    Some(sessions::personal_meta(&record))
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
            let session_token = context.control.issue_token();
            let options = subagents::base_options(
                &context,
                None,
                &subagents::AgentEnv::default(),
                &session_token,
            );
            let rpc = match PiRpc::spawn_with(&launch, &cwd, None, &options) {
                Ok(rpc) => rpc,
                Err(error) => {
                    context.control.revoke_token(&session_token);
                    return fail(error);
                }
            };
            let state = match fetch_state(&rpc) {
                Ok(state) => state,
                Err(error) => {
                    rpc.shutdown();
                    context.control.revoke_token(&session_token);
                    return fail(error);
                }
            };
            let Some(session_id) = state.get("sessionId").and_then(Value::as_str) else {
                rpc.shutdown();
                context.control.revoke_token(&session_token);
                return fail(tr("pi did not report a session id").into());
            };
            let session_id = session_id.to_string();
            context.control.bind_token(&session_token, &session_id);
            let session = session_info_from_state(&session_id, &state, Some(&cwd));
            let (tx, rx) = channel();
            let worker_tx = tx.clone();
            lock_workers(&context.workers).insert(session_id.clone(), tx);
            // Notify before the worker emits history so the panel exists first.
            let _ = updates.send(Update::SessionCreated { session, request_id });
            let thread_context = context.clone();
            let _ = std::thread::Builder::new()
                .name(format!("pi-session-{session_id}"))
                .spawn(move || {
                    session_worker(
                        &session_id,
                        rpc,
                        Some(state),
                        rx,
                        thread_context,
                        None,
                        worker_tx,
                    );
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
        role: None,
        project_id: None,
        project_origin: None,
        worker_function: None,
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

/// Drop providers and models the user disabled in Settings > Providers.
fn filter_available_models(mut models: Vec<Value>) -> Vec<Value> {
    let filter = copie_desktop_model::providers::ProviderFilter::load();
    models.retain(|model| {
        let provider = model
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("");
        let id = model.get("id").and_then(Value::as_str).unwrap_or("");
        filter.allows(provider, id)
    });
    models
}

struct WorkerState {
    session_id: String,
    updates: UpdateSender,
    subagent: Option<SubagentBinding>,
    ctx: BridgeContext,
    /// When the current turn started, to avoid reporting the same turn twice.
    turn_started_at_ms: i64,
    last_assistant: String,
    last_error: Option<String>,
    /// An assistant error message that pi reported before deciding whether to
    /// auto-retry. It is emitted to the UI only when the run really settles.
    pending_error: Option<String>,
    streaming: bool,
    started_tools: HashSet<String>,
    tool_input: HashMap<String, String>,
    content_index_calls: HashMap<i64, String>,
    partial_outputs: HashMap<String, String>,
    models: Vec<Value>,
    provider: Option<String>,
    model_id: Option<String>,
    /// Context window reported by pi's model registry for the active model.
    context_window: Option<u64>,
    /// Desktop session override that caps display and auto-compaction.
    context_window_override: Option<u64>,
    thinking_level: Option<String>,
    /// Last tier model this worker applied from `[agents]`; a manual composer
    /// model choice is respected until the configured tier model changes.
    last_tier_model: Option<String>,
    /// The model the user (or an applied tier binding) last chose. Every new
    /// prompt re-asserts it before reaching pi so the next turn cannot fall
    /// back to a stale model after a runtime reload or a mid-turn switch.
    desired_model: Option<String>,
    run_trigger: RunTrigger,
    /// Prompts pi refused while its own compaction was running. They are
    /// delivered once compaction ends instead of surfacing a send failure.
    deferred_prompts: Vec<DeferredPrompt>,
    /// Whether pi reported `compaction_start` without a matching end.
    compacting: bool,
    /// The worker's own command sender. `/clear` moves the worker to the new
    /// session id pi reports, and the bridge routes by that key, so the worker
    /// has to re-register itself to keep receiving commands.
    self_tx: Option<Sender<PiSessionCommand>>,
}

/// A prompt held back because pi refuses submissions during compaction.
struct DeferredPrompt {
    command: PiSessionCommand,
    deferred_at: Instant,
}

fn model_routes(
    models: &[Value],
    usage: &sessions::ModelUsageSummary,
) -> Vec<ModelRouteInfo> {
    models
        .iter()
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?;
            let provider = model.get("provider").and_then(Value::as_str).unwrap_or("");
            let api = model.get("api").and_then(Value::as_str).unwrap_or("");
            Some(ModelRouteInfo {
                model: WorkerState::model_key(provider, id),
                provider: provider.to_string(),
                api_method: api.to_string(),
                available: true,
                detail: model
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                usage: Some(usage.usage(provider, id, api)),
            })
        })
        .collect()
}

impl WorkerState {
    fn new(
        session_id: String,
        updates: UpdateSender,
        subagent: Option<SubagentBinding>,
        ctx: BridgeContext,
    ) -> Self {
        let override_window = copie_desktop_model::context_settings::load_at(
            &copie_desktop_model::providers::agent_dir(),
            &session_id,
        )
        .context_window;
        Self {
            session_id,
            updates,
            subagent,
            ctx,
            turn_started_at_ms: subagents::now_ms(),
            last_assistant: String::new(),
            last_error: None,
            pending_error: None,
            streaming: false,
            started_tools: HashSet::new(),
            tool_input: HashMap::new(),
            content_index_calls: HashMap::new(),
            partial_outputs: HashMap::new(),
            models: Vec::new(),
            provider: None,
            model_id: None,
            context_window: None,
            context_window_override: override_window,
            thinking_level: None,
            last_tier_model: None,
            desired_model: None,
            run_trigger: RunTrigger::Resume,
            deferred_prompts: Vec::new(),
            compacting: false,
            self_tx: None,
        }
    }

    fn emit(&self, event: ApiEvent) {
        let _ = self.updates.send(Update::Event {
            session_id: self.session_id.clone(),
            event,
        });
    }

    /// Hold a prompt pi refused during compaction and deliver it afterwards.
    fn defer_prompt(&mut self, command: PiSessionCommand) {
        self.compacting = true;
        // The transcript says why the echo is still pending, and further
        // prompts queue behind it instead of racing compaction again.
        self.emit_status("compacting");
        if self.deferred_prompts.len() >= MAX_DEFERRED_PROMPTS {
            let reason = tr_fmt(
                "compaction is still running; the queue already holds {} messages",
                &[&MAX_DEFERRED_PROMPTS.to_string()],
            );
            match command {
                PiSessionCommand::Send { client_id, .. } => {
                    let _ = self.updates.send(Update::SendFailed {
                        session_id: self.session_id.clone(),
                        client_id,
                        reason,
                    });
                }
                PiSessionCommand::Inject { reply, .. } => {
                    if let Some(reply) = reply {
                        let _ = reply.send(Err(reason));
                    }
                }
                _ => {}
            }
            return;
        }
        self.deferred_prompts.push(DeferredPrompt {
            command,
            deferred_at: Instant::now(),
        });
    }

    /// Whether a held prompt may be offered to pi again: compaction ended, or
    /// it ran long enough that a missed `compaction_end` must not strand it.
    fn deferred_prompt_ready(&self, now: Instant) -> bool {
        !self.deferred_prompts.is_empty()
            && (!self.compacting
                || self
                    .deferred_prompts
                    .iter()
                    .any(|prompt| now.duration_since(prompt.deferred_at) >= DEFERRED_PROMPT_RETRY))
    }

    /// Deliver held prompts once compaction is over. Returns true when the
    /// worker must stop.
    fn flush_deferred_prompts(&mut self, rpc: &PiRpc) -> bool {
        if !self.deferred_prompt_ready(Instant::now()) {
            return false;
        }
        for prompt in std::mem::take(&mut self.deferred_prompts) {
            if self.handle_command(prompt.command, rpc) {
                return true;
            }
        }
        false
    }

    fn apply_state(&mut self, state: &Value) {
        if let Some(model) = state.get("model").filter(|model| model.is_object()) {
            self.provider = model.get("provider").and_then(Value::as_str).map(str::to_string);
            self.model_id = model.get("id").and_then(Value::as_str).map(str::to_string);
            self.context_window = model
                .get("contextWindow")
                .and_then(Value::as_u64)
                .filter(|window| *window > 0);
        }
        self.thinking_level = state
            .get("thinkingLevel")
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    fn effective_context_window(&self) -> Option<u64> {
        self.context_window_override.or(self.context_window)
    }

    fn emit_context_cap(&self) {
        let Some(effective) = self.effective_context_window() else {
            return;
        };
        self.emit(ApiEvent::ContextCapChanged {
            session_id: self.session_id.clone(),
            max_context_tokens: self
                .context_window_override
                .map(|window| window as usize),
            effective_budget: effective as usize,
        });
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

    /// Apply the model bound to this session's agent tier when the user has
    /// configured one. An unset tier keeps the session's current model.
    fn apply_tier_model(&mut self, rpc: &PiRpc) {
        if self.streaming {
            return;
        }
        let role = subagents::resolve_caller(&self.ctx, &self.session_id).role;
        let configured = subagents::tier_model_for_role(&role);
        match (configured.as_deref(), self.last_tier_model.as_deref()) {
            (None, _) => {
                self.last_tier_model = None;
                return;
            }
            // The configured model has not changed since it was applied; keep
            // a manual per-session model choice from the composer.
            (Some(model), Some(applied)) if model == applied => return,
            (Some(model), _) => {
                if self.current_model_key().as_deref() != Some(model)
                    && !self.set_model(model, rpc, false)
                {
                    return;
                }
                self.last_tier_model = Some(model.to_string());
            }
        }
    }

    /// Re-assert the selected model before a new prompt. A switch made while a
    /// turn was running must win over whatever pi reports on the next request,
    /// and a failed switch must fail the prompt instead of silently using the
    /// old model.
    fn ensure_desired_model(&mut self, rpc: &PiRpc) -> Result<(), String> {
        let Some(desired) = self.desired_model.clone() else {
            return Ok(());
        };
        if self.current_model_key().as_deref() == Some(desired.as_str()) {
            return Ok(());
        }
        if self.set_model(&desired, rpc, false) {
            return Ok(());
        }
        Err(tr_fmt(
            "pi could not switch to the selected model {}",
            &[&desired],
        ))
    }

    fn resolve_model(&self, model: &str) -> Option<(String, String)> {
        self.models.iter().find_map(|candidate| {
            let id = candidate.get("id").and_then(Value::as_str)?;
            let provider = candidate.get("provider").and_then(Value::as_str).unwrap_or("");
            let key = Self::model_key(provider, id);
            (key == model || id == model).then(|| (provider.to_string(), id.to_string()))
        })
    }

    fn set_model(&mut self, model: &str, rpc: &PiRpc, report_error: bool) -> bool {
        let Some((provider, model_id)) = self.resolve_model(model) else {
            if report_error {
                let _ = self.updates.send(Update::CommandFailed {
                    session_id: self.session_id.clone(),
                    reason: tr_fmt("pi has no model named {}", &[model]),
                });
            }
            return false;
        };
        let context_window = self
            .models
            .iter()
            .find(|candidate| {
                candidate.get("id").and_then(Value::as_str) == Some(model_id.as_str())
                    && candidate
                        .get("provider")
                        .and_then(Value::as_str)
                        .is_none_or(|value| value == provider)
            })
            .and_then(|candidate| candidate.get("contextWindow"))
            .and_then(Value::as_u64)
            .filter(|window| *window > 0);
        match rpc.request_default(json!({
            "type": "set_model",
            "provider": provider,
            "modelId": model_id,
        })) {
            Ok(_) => {
                self.provider = Some(provider);
                self.model_id = Some(model_id);
                self.desired_model = self.current_model_key();
                if context_window.is_some() {
                    self.context_window = context_window;
                }
                self.emit_identity();
                true
            }
            Err(error) => {
                if report_error {
                    let _ = self.updates.send(Update::CommandFailed {
                        session_id: self.session_id.clone(),
                        reason: error,
                    });
                }
                false
            }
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
        let usage = if self.models.is_empty() {
            sessions::ModelUsageSummary::default()
        } else {
            sessions::model_usage()
        };
        let routes = model_routes(&self.models, &usage);
        self.emit(ApiEvent::RuntimeInfo {
            session_id: self.session_id.clone(),
            provider: self.provider.clone(),
            model,
            reasoning_effort: self.thinking_level.clone(),
            auth_method: None,
            account_label: None,
            routes,
        });
        self.emit_context_cap();
    }

    fn emit_history(&self, rpc: &PiRpc) {
        match rpc.request_default(json!({"type": "get_messages"})) {
            Ok(data) => {
                let messages = data
                    .get("messages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                // `get_messages` returns bare agent messages, which carry no
                // send time. The session entries do, so read them for the
                // prompt timestamps; a failure here only costs the times.
                let stamps = rpc
                    .request_default(json!({ "type": "get_entries" }))
                    .ok()
                    .and_then(|data| data.get("entries").and_then(Value::as_array).cloned())
                    .map(|entries| sessions::user_prompt_stamps(&entries))
                    .unwrap_or_default();
                let (rows, images) = sessions::history_from_messages(&messages, &stamps);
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
                self.apply_tier_model(rpc);
                if let Err(reason) = self.ensure_desired_model(rpc) {
                    let _ = self.updates.send(Update::SendFailed {
                        session_id: self.session_id.clone(),
                        client_id,
                        reason,
                    });
                    return false;
                }
                let mut prompt = json!({"type": "prompt", "message": &content});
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
                match request_prompt(rpc, prompt, "steer") {
                    Ok(_) => {
                        self.run_trigger = RunTrigger::Resume;
                        self.turn_started_at_ms = subagents::now_ms();
                        self.emit(ApiEvent::MessageAccepted {
                            session_id: self.session_id.clone(),
                        });
                    }
                    // pi holds a compaction lock, so the prompt is refused
                    // rather than queued. Keep it: a send during compaction
                    // is backpressure, not a failure.
                    Err(reason) if is_compaction_conflict(&reason) => {
                        self.defer_prompt(PiSessionCommand::Send {
                            client_id,
                            content,
                            images,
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
                trigger,
            } => {
                self.apply_tier_model(rpc);
                if let Err(reason) = self.ensure_desired_model(rpc) {
                    if let Some(reply) = reply {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    if let Some(binding) = self.subagent.clone() {
                        binding.set_status("error", Some(reason.clone()));
                        binding.deliver_report("error", &reason);
                    } else {
                        let _ = self.updates.send(Update::SendFailed {
                            session_id: self.session_id.clone(),
                            client_id: None,
                            reason,
                        });
                    }
                    return false;
                }
                let mut prompt = json!({"type": "prompt", "message": content});
                let behavior = match mode {
                    InjectMode::FollowUp => "followUp",
                    InjectMode::Steer | InjectMode::Auto => "steer",
                };
                if self.streaming {
                    prompt["streamingBehavior"] = json!(behavior);
                }
                match request_prompt(rpc, prompt, behavior) {
                    Ok(_) => {
                        self.run_trigger = trigger;
                        self.turn_started_at_ms = subagents::now_ms();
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
                            binding.deliver_report("error", &reason);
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
                // A cancel drops prompts still waiting for compaction.
                self.deferred_prompts.clear();
                if let Err(error) = rpc.request(json!({"type": "abort"}), Duration::from_secs(15)) {
                    let _ = self.updates.send(Update::CommandFailed {
                        session_id: self.session_id.clone(),
                        reason: error,
                    });
                }
                false
            }
            PiSessionCommand::SetModel(model) => {
                if self.set_model(&model, rpc, true) {
                    // A manual choice wins over an unchanged tier binding, but
                    // a later tier setting change must still be able to apply.
                    let role = subagents::resolve_caller(&self.ctx, &self.session_id).role;
                    self.last_tier_model = subagents::tier_model_for_role(&role);
                }
                false
            }
            PiSessionCommand::RefreshRuntime => {
                let _ = rpc.request_default(json!({
                    "type": "prompt",
                    "message": "/copie-reload-runtime",
                }));
                std::thread::sleep(Duration::from_millis(150));
                for attempt in 0..5 {
                    match rpc.request_default(json!({"type": "get_available_models"})) {
                        Ok(data) => {
                            let models = data
                                .get("models")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            self.models = filter_available_models(models);
                            if let Ok(state) = rpc.request_default(json!({"type": "get_state"})) {
                                self.apply_state(&state);
                            }
                            if let Some(desired) = self.desired_model.clone() {
                                if self.resolve_model(&desired).is_none() {
                                    // The selected model was removed from the
                                    // provider catalog; stop forcing it.
                                    self.desired_model = None;
                                } else if !self.streaming {
                                    let _ = self.ensure_desired_model(rpc);
                                }
                            }
                            self.emit_identity();
                            break;
                        }
                        Err(error) if attempt == 4 => {
                            let _ = self.updates.send(Update::CommandFailed {
                                session_id: self.session_id.clone(),
                                reason: error,
                            });
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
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
            SessionOperation::SetContextWindow(window) => {
                let window = window.filter(|window| *window > 0);
                self.context_window_override = window;
                let dir = copie_desktop_model::providers::agent_dir();
                if let Err(error) = copie_desktop_model::context_settings::update_at(
                    &dir,
                    &self.session_id,
                    |settings| settings.context_window = window,
                ) {
                    let _ = self.updates.send(Update::CommandFailed {
                        session_id: self.session_id.clone(),
                        reason: error,
                    });
                }
                self.emit_context_cap();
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
            SessionOperation::Clear => match self.clear_session(rpc) {
                ClearOutcome::Failed(reason) => {
                    let _ = self.updates.send(Update::ClearFailed {
                        session_id: self.session_id.clone(),
                        reason,
                    });
                    false
                }
                // A fresh pi session has a new id; let the workspace heal the
                // panel into a new draft instead of silently swapping ids.
                ClearOutcome::Replaced { previous_id } => {
                    let _ = self.updates.send(Update::SessionMissing {
                        session_id: previous_id,
                        reason: "session cleared".into(),
                    });
                    true
                }
                // The Personal Agent keeps its worker: the panel is swapped in
                // place, so the conversation stays one Personal session.
                ClearOutcome::Personal => false,
            },
            SessionOperation::Rewind(ordinal) => {
                if self.streaming {
                    let _ = self.updates.send(Update::CommandFailed {
                        session_id: self.session_id.clone(),
                        reason: tr("wait for the current answer to finish before resending").into(),
                    });
                    return false;
                }
                match self.rewind_before_prompt(rpc, ordinal) {
                    Ok(()) => {}
                    Err(error) => {
                        let _ = self.updates.send(Update::CommandFailed {
                            session_id: self.session_id.clone(),
                            reason: error,
                        });
                    }
                }
                false
            }
            SessionOperation::RewindUndo
            | SessionOperation::AppletAction { .. }
            | SessionOperation::CloseApplet(_) => false,
        }
    }

    /// Start a fresh pi session for `/clear`. A plain session keeps the existing
    /// heal path; the Personal Agent must keep its ownership, directory and
    /// role, so its record moves to the new id and the panel is replaced in
    /// place instead of healing into an unrelated draft.
    fn clear_session(&mut self, rpc: &PiRpc) -> ClearOutcome {
        if let Err(reason) = rpc.request(json!({"type": "new_session"}), Duration::from_secs(15)) {
            return ClearOutcome::Failed(tr_fmt("Could not clear the context: {}", &[&reason]));
        }
        let previous_id = self.session_id.clone();
        let state = rpc.request_default(json!({ "type": "get_state" })).ok();
        let new_id = state
            .as_ref()
            .and_then(|state| state.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|id| *id != previous_id);
        let personal = projects::load_personal_at(&self.ctx.personal_dir)
            .filter(|record| record.session_id == previous_id);
        // Without the replacement id the session cannot be followed, so a plain
        // panel heals instead of staying on a session pi has left. The Personal
        // Agent must not heal: that would recreate it as a plain session in the
        // default directory instead of keeping its own identity.
        let Some(new_id) = new_id else {
            return match personal {
                Some(_) => ClearOutcome::Failed(
                    tr("pi started a new session but did not report its id").into(),
                ),
                None => ClearOutcome::Replaced { previous_id },
            };
        };
        let Some(previous) = personal else {
            return ClearOutcome::Replaced { previous_id };
        };
        let session_file = state
            .as_ref()
            .and_then(|state| state.get("sessionFile"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let (meta, warning) =
            match move_personal_after_clear(&self.ctx, &previous, &new_id, session_file) {
                Ok(moved) => moved,
                Err(reason) => return ClearOutcome::Failed(reason),
            };
        // Register the new id before the panel can ask to watch it, so the swap
        // never races a resume of a session pi has not written yet.
        if let Some(tx) = &self.self_tx {
            rekey_worker(&self.ctx, &previous_id, &new_id, tx);
        }
        self.session_id = new_id;
        self.streaming = false;
        let _ = self.updates.send(Update::PersonalRelocated {
            session: meta.info("idle"),
            previous_session_id: previous_id,
        });
        if let Some(reason) = warning {
            // The panel has already moved to the new id, so this is the only
            // place a record problem can still reach it.
            let _ = self.updates.send(Update::CommandFailed {
                session_id: self.session_id.clone(),
                reason,
            });
        }
        ClearOutcome::Personal
    }

    /// Truncate pi's context so it ends just before user prompt `ordinal`
    /// (0-based, counting every user prompt the session recorded).
    ///
    /// pi has no RPC for tree navigation, but its extension API does
    /// (`ctx.navigateTree`) and the bundled extension exposes it as the
    /// `copie-rewind` command. Navigating to a user message moves the leaf to
    /// that message's parent, so the prompt and everything after it leave the
    /// context while the session file and id stay the same.
    fn rewind_before_prompt(&mut self, rpc: &PiRpc, ordinal: usize) -> Result<(), String> {
        let data = rpc.request_default(json!({ "type": "get_entries" }))?;
        let prompts = active_user_prompts(&data);
        let target = prompts
            .get(ordinal)
            .ok_or_else(|| tr("could not find that message in the pi session"))?;
        let entry_id = target
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| tr("could not find that message in the pi session"))?
            .to_string();
        let parent_id = target
            .get("parentId")
            .and_then(Value::as_str)
            .map(str::to_string);
        rpc.request(
            json!({
                "type": "prompt",
                "message": format!("/copie-rewind {entry_id}"),
            }),
            Duration::from_secs(15),
        )?;
        // `prompt` answers on preflight, before the command handler finishes,
        // so wait for the leaf to actually move before the resend lands.
        for _ in 0..REWIND_POLL_ATTEMPTS {
            let entries = rpc.request_default(json!({ "type": "get_entries" }))?;
            if entries.get("leafId").and_then(Value::as_str) == parent_id.as_deref() {
                return Ok(());
            }
            std::thread::sleep(REWIND_POLL_INTERVAL);
        }
        Err(tr("pi did not rewind the session").into())
    }

    fn handle_event(&mut self, record: Value) {
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "agent_start" => {
                self.streaming = true;
                self.last_assistant.clear();
                self.last_error = None;
                self.pending_error = None;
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
                let result = record.get("result").unwrap_or(&Value::Null);
                let output = tool_result_text(result);
                let is_error = record
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.partial_outputs.remove(&call_id);
                self.emit(ApiEvent::ToolDone {
                    session_id: self.session_id.clone(),
                    call_id: call_id.clone(),
                    name: name.clone(),
                    output,
                    error: is_error.then(|| tr("Tool failed").to_string()),
                });
                let images = tool_result_images(result, &name, &call_id);
                if !images.is_empty() {
                    self.emit(ApiEvent::SidePaneImages {
                        session_id: self.session_id.clone(),
                        images,
                    });
                }
                if self.streaming {
                    self.emit_status("generating");
                }
            }
            "agent_end" => {
                if record.get("willRetry").and_then(Value::as_bool) == Some(true) {
                    // pi reported a retryable error, but it owns the retry. Do
                    // not leave an error card in the transcript for it.
                    self.pending_error = None;
                    self.emit(ApiEvent::ConnectionPhase {
                        session_id: self.session_id.clone(),
                        phase: "retrying".into(),
                    });
                } else if let Some(error) = self.pending_error.take() {
                    self.emit(ApiEvent::Error {
                        code: ErrorCode::Internal,
                        message: error,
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
                // Refresh picker usage after a completed turn so the label and
                // ordering reflect the response just persisted in the session.
                self.emit_identity();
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
                    // A Project Lead reports every turn to Personal; an
                    // explicit `result` report from the same turn wins.
                    let caller = subagents::resolve_caller(&binding.ctx, &self.session_id);
                    let explicit = binding
                        .ctx
                        .explicit_results
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .get(&self.session_id)
                        .copied()
                        .unwrap_or(0);
                    let already_reported =
                        explicit > 0 && explicit >= self.turn_started_at_ms;
                    if (self.run_trigger == RunTrigger::Task || caller.role == "project")
                        && !already_reported
                    {
                        binding.deliver_report(status, &detail);
                    }
                    if caller.role == "project" {
                        subagents::on_project_settled(
                            &binding.ctx,
                            &self.session_id,
                            status,
                            &detail,
                        );
                    }
                }
                // Personal settling is the checkpoint for questions it still
                // owes a decision on.
                subagents::remind_personal_questions(&self.ctx, &self.session_id);
                self.run_trigger = RunTrigger::Resume;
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
            "compaction_start" => {
                self.compacting = true;
                self.emit_status("compacting")
            }
            "compaction_end" => {
                self.compacting = false;
                let reason = record
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("manual");
                if let Some(result) = record.get("result").filter(|result| result.is_object()) {
                    self.emit(ApiEvent::Compaction {
                        session_id: self.session_id.clone(),
                        trigger: reason.to_string(),
                        pre_tokens: result.get("tokensBefore").and_then(Value::as_u64),
                        post_tokens: result.get("estimatedTokensAfter").and_then(Value::as_u64),
                    });
                }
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
            "extension_ui_cancelled" => {
                // The desktop refused pi's dialog the moment it arrived (it
                // has no dialog surface). Tell the transcript what pi asked,
                // so the agent does not look like it gave up for no reason.
                let _ = self.updates.send(Update::ExtensionDialogCancelled {
                    session_id: self.session_id.clone(),
                    method: text_field(&record, "method"),
                    title: text_field(&record, "title"),
                    detail: text_field(&record, "detail"),
                });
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
                // pi emits the failing message before it decides to auto-retry.
                // Hold it until agent_end reports whether a retry will follow.
                self.pending_error = Some(error.to_string());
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
                    effective_budget: self
                        .effective_context_window()
                        .map(|window| window as usize),
                });
                // Keep the full split (cache read/write, reasoning, provider
                // cost) so the budget meter can tell raw throughput from
                // billable-equivalent spend.
                let reasoning = usage
                    .get("reasoning")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let cost_usd = usage
                    .get("cost")
                    .and_then(|cost| cost.get("total"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                subagents::record_message_usage(
                    &self.ctx,
                    &self.session_id,
                    usage::UsageSample {
                        input,
                        output,
                        cache_read,
                        cache_write,
                        reasoning,
                        cost_usd,
                    },
                );
            }
        }
    }
}

/// Split a pi tool result into display text and inline image payloads.
fn tool_result_parts(value: &Value) -> (String, Vec<(String, String)>) {
    match value {
        Value::String(text) => (text.clone(), Vec::new()),
        Value::Object(object) => {
            if let Some(content) = object.get("content") {
                return sessions::content_text_and_images(content);
            }
            if let Some(text) = object.get("text").and_then(Value::as_str) {
                return (text.to_string(), Vec::new());
            }
            (serde_json::to_string(value).unwrap_or_default(), Vec::new())
        }
        Value::Null => (String::new(), Vec::new()),
        other => (other.to_string(), Vec::new()),
    }
}

/// Flatten a pi tool result (or partial result) into display text.
fn tool_result_text(value: &Value) -> String {
    tool_result_parts(value).0
}

/// Tool-result images must reach the transcript live, not only after reload.
fn tool_result_images(
    value: &Value,
    tool_name: &str,
    call_id: &str,
) -> Vec<jcode_sdk::RenderedImage> {
    tool_result_parts(value)
        .1
        .into_iter()
        .map(|(media_type, data)| jcode_sdk::RenderedImage {
            media_type,
            data,
            label: None,
            source: jcode_sdk::RenderedImageSource::ToolResult {
                tool_name: tool_name.to_string(),
            },
            anchor: Some(jcode_sdk::RenderedImageAnchor::ToolCall {
                id: call_id.to_string(),
            }),
            history_message_index: None,
        })
        .collect()
}

const WORKER_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const WORKER_INACTIVITY_TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn worker_timing() -> (Duration, Duration) {
    let Ok(value) = std::env::var("COPIE_WORKER_INACTIVITY_MS") else {
        return (WORKER_HEARTBEAT_INTERVAL, WORKER_INACTIVITY_TIMEOUT);
    };
    let Ok(milliseconds) = value.trim().parse::<u64>() else {
        return (WORKER_HEARTBEAT_INTERVAL, WORKER_INACTIVITY_TIMEOUT);
    };
    let inactivity = Duration::from_millis(milliseconds.max(100));
    let heartbeat = (inactivity / 2).clamp(Duration::from_millis(50), WORKER_HEARTBEAT_INTERVAL);
    (heartbeat, inactivity)
}

struct WorkerActivity {
    last_event: Instant,
    next_check: Instant,
    heartbeat: Duration,
    inactivity: Duration,
}

impl WorkerActivity {
    fn new(now: Instant) -> Self {
        Self::with_timing(
            now,
            WORKER_HEARTBEAT_INTERVAL,
            WORKER_INACTIVITY_TIMEOUT,
        )
    }

    fn with_timing(now: Instant, heartbeat: Duration, inactivity: Duration) -> Self {
        Self {
            last_event: now,
            next_check: now + heartbeat,
            heartbeat,
            inactivity,
        }
    }

    fn note_event(&mut self, now: Instant) {
        self.last_event = now;
    }

    fn timed_out(&mut self, now: Instant) -> bool {
        if now < self.next_check {
            return false;
        }
        self.next_check = now + self.heartbeat;
        now.checked_duration_since(self.last_event)
            .is_some_and(|elapsed| elapsed >= self.inactivity)
    }
}

/// What `/clear` did to the session that asked for it.
enum ClearOutcome {
    /// The runtime refused to start a fresh session.
    Failed(String),
    /// A plain session: pi moved to a new id and the panel heals into a draft.
    Replaced { previous_id: String },
    /// The Personal Agent: its record moved to the new id and the panel is
    /// replaced in place, so the conversation never leaves the Personal slot.
    Personal,
}

/// Move the Personal Agent's ownership to the session `/clear` left behind.
///
/// `personal.json` is the only place that records which id is the Personal
/// Agent, so leaving it on the cleared id is what dropped the panel into a
/// plain session in the home directory on the next heal.
fn move_personal_after_clear(
    ctx: &BridgeContext,
    previous: &projects::PersonalRecord,
    new_id: &str,
    session_file: Option<String>,
) -> Result<(sessions::SessionMeta, Option<String>), String> {
    let mut record = previous.clone();
    record.previous_session_ids.push(previous.session_id.clone());
    record.session_id = new_id.to_string();
    record.session_file = session_file;
    record.updated_at_ms = subagents::now_ms();
    // pi has already left the old session, so a record that cannot be written
    // must not abort the move: the panel would stay on the old id while the
    // runtime runs the new one. Retry once, then carry the failure to the UI.
    let mut saved = projects::save_personal_at(&ctx.personal_dir, &record);
    if saved.is_err() {
        saved = projects::save_personal_at(&ctx.personal_dir, &record);
    }
    let warning = saved.err().map(|error| {
        tr_fmt(
            "Cleared the context but could not save the Personal Assistant record: {}",
            &[&error],
        )
    });
    if let Some(mut old_record) = ctx.subagents.get(&previous.session_id) {
        old_record.role = None;
        old_record.label = subagents::personal_previous_label();
        old_record.updated_at_ms = subagents::now_ms();
        ctx.subagents.put(old_record);
    }
    sessions::clear_personal_live(&previous.session_id);
    sessions::mark_personal_live(new_id);
    // The control token still authorizes the same agent under its new id.
    ctx.control
        .reparent_session(&previous.session_id, new_id);
    ctx.subagents
        .reparent_children(&previous.session_id, new_id);
    ctx.subagents.move_pending(&previous.session_id, new_id);
    Ok((
        sessions::find_session(new_id).unwrap_or_else(|| sessions::personal_meta(&record)),
        warning,
    ))
}

/// Route the live worker under the id its pi process now reports. The bridge
/// only holds the sender registered at creation and the receiver still belongs
/// to this worker, so the worker re-registers its own sender under the new key.
fn rekey_worker(
    ctx: &BridgeContext,
    previous_id: &str,
    new_id: &str,
    self_tx: &Sender<PiSessionCommand>,
) {
    let mut map = lock_workers(&ctx.workers);
    map.remove(previous_id);
    map.insert(new_id.to_string(), self_tx.clone());
}

fn session_worker(
    session_id: &str,
    rpc: PiRpc,
    initial: Option<Value>,
    commands: Receiver<PiSessionCommand>,
    context: BridgeContext,
    subagent: Option<SubagentBinding>,
    self_tx: Sender<PiSessionCommand>,
) {
    let updates = context.updates.clone();
    let mut state = WorkerState::new(
        session_id.to_string(),
        updates.clone(),
        subagent,
        context.clone(),
    );
    state.self_tx = Some(self_tx);
    // A cleared session moves to the id pi reports; keep the cleanup paths on
    // whichever id this worker currently owns.
    let mut current = session_id.to_string();
    let initial_state = match initial {
        Some(state) => state,
        None => match fetch_state(&rpc) {
            Ok(state) => state,
            Err(error) => {
                if let Some(binding) = state.subagent.clone() {
                    binding.set_status("crashed", Some(error.clone()));
                    binding.deliver_report("crashed", &error);
                }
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
        let models = data
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        state.models = filter_available_models(models);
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
    flush_pending(&context, session_id);

    let mut detached = false;
    let (heartbeat, inactivity) = worker_timing();
    let mut activity = WorkerActivity::with_timing(Instant::now(), heartbeat, inactivity);
    loop {
        let mut stop = false;
        while let Ok(command) = commands.try_recv() {
            activity.note_event(Instant::now());
            if state.handle_command(command, &rpc) {
                stop = true;
                break;
            }
            current.clone_from(&state.session_id);
        }
        if stop {
            detached = true;
            break;
        }
        if rpc.is_closed() {
            break;
        }
        if let Some(record) = rpc.next_event(EVENT_POLL) {
            activity.note_event(Instant::now());
            state.handle_event(record);
        }
        if state.flush_deferred_prompts(&rpc) {
            detached = true;
            break;
        }
        if activity.timed_out(Instant::now())
            && !state.streaming
            && !lock_watched(&context.watched).contains(&current)
            && !sessions::is_live_personal(&current)
        {
            // A command routed while we were deciding must be handled, not
            // dropped. Holding the workers lock keeps routing out until the
            // channel check and removal are atomic.
            let pending = {
                let mut map = lock_workers(&context.workers);
                match commands.try_recv() {
                    Ok(command) => Some(command),
                    Err(_) => {
                        map.remove(&current);
                        None
                    }
                }
            };
            if let Some(command) = pending {
                activity.note_event(Instant::now());
                if state.handle_command(command, &rpc) {
                    detached = true;
                    break;
                }
                current.clone_from(&state.session_id);
                continue;
            }
            let reason = format!(
                "terminated after {} without activity",
                if inactivity == WORKER_INACTIVITY_TIMEOUT {
                    "30 minutes".to_string()
                } else {
                    format!("{}ms", inactivity.as_millis())
                }
            );
            if let Some(binding) = state.subagent.clone() {
                binding.set_status("stopped", Some(reason.to_string()));
                binding.deliver_report("stopped", &reason);
            }
            detached = true;
            break;
        }
    }

    if !detached && rpc.is_closed() {
        let reason = rpc.exit_message();
        if let Some(binding) = state.subagent.clone() {
            binding.set_status("crashed", Some(reason.clone()));
            binding.deliver_report("crashed", &reason);
        }
        let _ = updates.send(Update::SessionLost {
            session_id: current.clone(),
            reason,
        });
        lock_workers(&context.workers).remove(&current);
    }
    rpc.shutdown();
    // The worker may have moved to a cleared session's id, so forget whichever
    // id it actually owns. The creation closures only know the id they were
    // handed, which leaves `live_personal` pointing at a dead worker.
    sessions::clear_personal_live(&current);
    // A worker that dies mid-write or mid-wait must not keep a lease, its
    // stale-read marks, or a queue slot alive for the rest of the TTL.
    context.coordination.clear_session(&current);
    context.leases.clear_session(&current);
}

/// A string field of a pi record, empty when absent.
fn text_field(record: &Value, field: &str) -> String {
    record
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn stored_personal_meta(id: &str) -> sessions::SessionMeta {
        sessions::SessionMeta {
            id: id.into(),
            path: std::env::temp_dir().join(format!("{id}.jsonl")),
            cwd: Some("/home/user".into()),
            name: Some(subagents::personal_display_name().into()),
            first_user: None,
            parent_session_id: None,
            updated_at_ms: 7,
            bytes: 12,
        }
    }

    #[test]
    fn clearing_the_personal_session_moves_its_record_to_the_new_id() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = subagents::test_context_with(directory.path());
        let previous = projects::PersonalRecord {
            session_id: "personal-old".into(),
            session_file: Some("/tmp/personal-old.jsonl".into()),
            cwd: "/home/user".into(),
            previous_session_ids: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        projects::save_personal_at(&ctx.personal_dir, &previous).unwrap();

        let (meta, warning) = move_personal_after_clear(
            &ctx,
            &previous,
            "personal-new",
            Some("/tmp/personal-new.jsonl".into()),
        )
        .expect("moving the record must succeed");
        assert!(warning.is_none(), "the record is writable in this fixture");

        let record = projects::load_personal_at(&ctx.personal_dir).unwrap();
        assert_eq!(record.session_id, "personal-new");
        assert_eq!(record.previous_session_ids, vec!["personal-old"]);
        assert_eq!(record.session_file.as_deref(), Some("/tmp/personal-new.jsonl"));
        assert_eq!(record.cwd, "/home/user", "the directory must not move");
        assert_eq!(record.created_at_ms, 1, "the agent keeps its creation time");
        assert!(record.updated_at_ms >= 2);
        assert_eq!(meta.id, "personal-new");
        assert_eq!(meta.cwd.as_deref(), Some("/home/user"));
    }

    #[test]
    fn personal_session_plan_recreates_a_record_whose_file_is_missing() {
        let record = projects::PersonalRecord {
            session_id: "personal-old".into(),
            session_file: Some("/nonexistent/personal-old.jsonl".into()),
            cwd: "/home/user".into(),
            previous_session_ids: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        // The recorded session has no file on disk: nothing to resume, so a
        // fresh session is created in the recorded directory.
        match plan_personal_session(Some(&record), |_| None, || PathBuf::from("/"), |_| true) {
            PersonalSessionPlan::Create { cwd } => assert_eq!(cwd, PathBuf::from("/home/user")),
            other => panic!("expected a fresh session, got {other:?}"),
        }
        // A directory that no longer exists falls back to the home directory.
        match plan_personal_session(Some(&record), |_| None, || PathBuf::from("/home"), |_| false)
        {
            PersonalSessionPlan::Create { cwd } => assert_eq!(cwd, PathBuf::from("/home")),
            other => panic!("expected a fresh session, got {other:?}"),
        }
        // No record at all: create in the home directory.
        match plan_personal_session(None, |_| None, || PathBuf::from("/home"), |_| true) {
            PersonalSessionPlan::Create { cwd } => assert_eq!(cwd, PathBuf::from("/home")),
            other => panic!("expected a fresh session, got {other:?}"),
        }
        // The file is still on disk: reuse the recorded session.
        let meta = stored_personal_meta("personal-old");
        match plan_personal_session(
            Some(&record),
            |id| (id == "personal-old").then(|| meta.clone()),
            || PathBuf::from("/home"),
            |_| true,
        ) {
            PersonalSessionPlan::Reuse(found) => assert_eq!(found.id, "personal-old"),
            other => panic!("expected the recorded session, got {other:?}"),
        }
    }

    #[test]
    fn personal_fork_source_ignores_a_session_file_that_was_never_written() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("never-written.jsonl");
        let record = projects::PersonalRecord {
            session_id: "personal-1".into(),
            session_file: Some(missing.to_string_lossy().into_owned()),
            cwd: "/home/user".into(),
            previous_session_ids: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        assert_eq!(
            personal_fork_source(&record, |_| None),
            None,
            "a Personal session with no conversation has no file to fork"
        );
        // Once the file exists, relocating forks from it.
        std::fs::write(&missing, "{}\n").unwrap();
        assert_eq!(
            personal_fork_source(&record, |_| None),
            Some(missing.clone())
        );
        // A record without a path falls back to the on-disk session lookup.
        let mut no_path = record.clone();
        no_path.session_file = None;
        assert_eq!(
            personal_fork_source(&no_path, |_| None),
            None,
            "a lookup that finds no file yields no fork source"
        );
        assert_eq!(
            personal_fork_source(&no_path, |id| (id == "personal-1").then(|| stored_personal_meta(id))),
            None,
            "the synthesized meta path does not exist on disk"
        );
        let existing = stored_personal_meta("personal-1");
        let mut with_path = existing.clone();
        with_path.path = missing.clone();
        assert_eq!(
            personal_fork_source(&no_path, |_| Some(with_path.clone())),
            Some(missing)
        );
    }

    #[test]
    fn processing_conflict_detection_matches_pi_message() {
        assert!(is_processing_conflict(
            "Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message."
        ));
        assert!(is_processing_conflict(
            "streamingBehavior is required while processing"
        ));
        assert!(!is_processing_conflict("connection error"));
    }

    #[test]
    fn compaction_conflict_detection_matches_pi_message() {
        assert!(is_compaction_conflict(
            "Cannot submit a prompt while compaction is in progress. Wait for compaction to finish and retry."
        ));
        assert!(!is_compaction_conflict(
            "Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message."
        ));
        assert!(!is_compaction_conflict("session file not found"));
    }

    #[test]
    fn a_prompt_sent_during_compaction_waits_for_it_to_end() {
        let (mut state, _updates) = worker_for_test();
        state.defer_prompt(PiSessionCommand::Send {
            client_id: None,
            content: "follow up".into(),
            images: Vec::new(),
        });
        let now = Instant::now();
        assert!(
            !state.deferred_prompt_ready(now),
            "compaction still holds the prompt"
        );
        state.compacting = false;
        assert!(state.deferred_prompt_ready(now));
    }

    #[test]
    fn a_held_prompt_is_retried_when_compaction_end_never_arrives() {
        let (mut state, _updates) = worker_for_test();
        state.defer_prompt(PiSessionCommand::Send {
            client_id: None,
            content: "follow up".into(),
            images: Vec::new(),
        });
        assert!(state.deferred_prompt_ready(Instant::now() + DEFERRED_PROMPT_RETRY));
        assert_eq!(state.deferred_prompts.len(), 1, "the prompt is kept, not dropped");
    }

    #[test]
    fn a_full_deferred_queue_refuses_new_prompts_instead_of_growing() {
        let (mut state, updates) = worker_for_test();
        for _ in 0..MAX_DEFERRED_PROMPTS {
            state.defer_prompt(PiSessionCommand::Send {
                client_id: None,
                content: "queued".into(),
                images: Vec::new(),
            });
        }
        let _ = updates.take_pending_for_test();
        state.defer_prompt(PiSessionCommand::Send {
            client_id: Some("overflow".into()),
            content: "one too many".into(),
            images: Vec::new(),
        });
        assert_eq!(state.deferred_prompts.len(), MAX_DEFERRED_PROMPTS);
        let pending = updates.take_pending_for_test();
        assert!(
            pending.iter().any(|update| matches!(
                update,
                Update::SendFailed { client_id: Some(id), reason, .. }
                    if id == "overflow" && reason.contains(&MAX_DEFERRED_PROMPTS.to_string())
            )),
            "the refused prompt is reported, not silently dropped"
        );
    }

    fn subagent_test_context(directory: &std::path::Path) -> BridgeContext {
        subagents::test_context_with(directory)
    }

    #[test]
    fn subagent_settle_only_auto_relays_task_runs() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = subagent_test_context(directory.path());
        ctx.subagents.put(subagents::SubagentRecord {
            session_id: "child".into(),
            parent_session_id: "parent-a".into(),
            label: "probe".into(),
            task: "work".into(),
            status: "running".into(),
            last_output: String::new(),
            session_file: None,
            cwd: None,
            updated_at_ms: 1,
            swarm_id: None,
            task_id: None,
            ..Default::default()
        });
        let (parent_tx, parent_rx) = channel();
        lock_workers(&ctx.workers).insert("parent-a".into(), parent_tx);
        let binding = SubagentBinding {
            parent_session_id: "parent-a".into(),
            label: "probe".into(),
            child_id: "child".into(),
            workers: ctx.workers.clone(),
            updates: ctx.updates.clone(),
            store: ctx.subagents.clone(),
            ctx: ctx.clone(),
        };
        let mut state = WorkerState::new(
            "child".into(),
            ctx.updates.clone(),
            Some(binding),
            ctx.clone(),
        );
        state.last_assistant = format!("HEAD{}TAIL", "x".repeat(5000));
        state.run_trigger = RunTrigger::ParentMessage;
        state.handle_event(json!({"type": "agent_settled"}));
        assert!(
            parent_rx.try_recv().is_err(),
            "parent-message runs must not echo a report back"
        );
        assert_eq!(ctx.subagents.get("child").unwrap().status, "done");
        state.run_trigger = RunTrigger::Task;
        state.handle_event(json!({"type": "agent_settled"}));
        let PiSessionCommand::Inject { content, .. } = parent_rx.recv().unwrap() else {
            panic!("expected an auto report");
        };
        assert!(content.contains("HEAD"), "{content}");
        assert!(content.contains("TAIL"), "{content}");
        assert!(content.contains("omitted"), "{content}");
        assert!(content.contains("subagent_status"), "{content}");
    }

    #[test]
    fn a_project_lead_reports_every_settle_and_updates_the_registry() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = subagent_test_context(directory.path());
        let now = subagents::now_ms();
        ctx.projects
            .put(projects::ProjectRecord {
                project_id: "proj-1".into(),
                name: "Payments".into(),
                root: projects::canonical_root(directory.path()),
                agent_session_id: "lead-1".into(),
                status: projects::STATUS_WORKING.into(),
                created_at_ms: now,
                updated_at_ms: now,
                ..Default::default()
            })
            .unwrap();
        ctx.subagents.put(subagents::SubagentRecord {
            session_id: "lead-1".into(),
            parent_session_id: "personal-1".into(),
            label: "Payments".into(),
            task: "work".into(),
            status: "running".into(),
            updated_at_ms: 1,
            role: Some("project".into()),
            project_id: Some("proj-1".into()),
            ..Default::default()
        });
        let (personal_tx, personal_rx) = channel();
        lock_workers(&ctx.workers).insert("personal-1".into(), personal_tx);
        let binding = SubagentBinding {
            parent_session_id: "personal-1".into(),
            label: "Payments".into(),
            child_id: "lead-1".into(),
            workers: ctx.workers.clone(),
            updates: ctx.updates.clone(),
            store: ctx.subagents.clone(),
            ctx: ctx.clone(),
        };
        let mut state = WorkerState::new(
            "lead-1".into(),
            ctx.updates.clone(),
            Some(binding),
            ctx.clone(),
        );
        state.last_assistant = "Integrated the migration.".into();
        // Even a ParentMessage run reports: a Project Lead always closes its
        // turn with a result to Personal.
        state.run_trigger = RunTrigger::ParentMessage;
        state.handle_event(json!({"type": "agent_settled"}));
        let PiSessionCommand::Inject { content, .. } = personal_rx.try_recv().unwrap() else {
            panic!("expected the project lead to report to Personal");
        };
        assert!(content.contains("[subagent \"Payments\" done]"), "{content}");
        let project = ctx.projects.get("proj-1").unwrap();
        assert_eq!(project.status, projects::STATUS_DONE);
        assert_eq!(project.last_summary, "Integrated the migration.");
    }

    #[test]
    fn an_explicit_result_report_is_not_repeated_at_settle() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = subagent_test_context(directory.path());
        ctx.subagents.put(subagents::SubagentRecord {
            session_id: "lead-1".into(),
            parent_session_id: "personal-1".into(),
            label: "Payments".into(),
            status: "running".into(),
            updated_at_ms: 1,
            role: Some("project".into()),
            ..Default::default()
        });
        let (personal_tx, personal_rx) = channel();
        lock_workers(&ctx.workers).insert("personal-1".into(), personal_tx);
        let binding = SubagentBinding {
            parent_session_id: "personal-1".into(),
            label: "Payments".into(),
            child_id: "lead-1".into(),
            workers: ctx.workers.clone(),
            updates: ctx.updates.clone(),
            store: ctx.subagents.clone(),
            ctx: ctx.clone(),
        };
        let mut state = WorkerState::new(
            "lead-1".into(),
            ctx.updates.clone(),
            Some(binding),
            ctx.clone(),
        );
        state.turn_started_at_ms = subagents::now_ms() - 5;
        subagents::handle_rpc(
            &ctx,
            "lead-1",
            "report",
            &json!({"kind": "result", "message": "explicit result"}),
        )
        .unwrap();
        let first = personal_rx.try_recv().unwrap();
        let PiSessionCommand::Inject { content, .. } = first else {
            panic!("expected the explicit report");
        };
        assert!(content.contains("explicit result"), "{content}");
        state.handle_event(json!({"type": "agent_settled"}));
        assert!(
            personal_rx.try_recv().is_err(),
            "the same turn must not be reported twice"
        );
    }

    #[test]
    fn a_personal_settle_reminds_once_about_open_questions() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = subagent_test_context(directory.path());
        projects::save_personal_at(
            &ctx.personal_dir,
            &projects::PersonalRecord {
                session_id: "personal-1".into(),
                cwd: directory.path().to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .unwrap();
        let record = ctx.questions.record_question(
            "proj-1",
            "lead-1",
            "Which token format?",
            "",
            vec![],
            "",
            true,
            subagents::now_ms(),
        );
        let (personal_tx, personal_rx) = channel();
        lock_workers(&ctx.workers).insert("personal-1".into(), personal_tx);
        let mut state = WorkerState::new(
            "personal-1".into(),
            ctx.updates.clone(),
            None,
            ctx.clone(),
        );
        state.handle_event(json!({"type": "agent_settled"}));
        assert!(
            personal_rx.try_recv().is_err(),
            "a reminder notice waits in pending instead of waking Personal"
        );
        let pending = ctx.subagents.take_pending("personal-1");
        assert_eq!(pending.len(), 1);
        assert!(pending[0].contains(&record.question_id), "{:?}", pending);
        assert!(pending[0].contains("Which token format?"), "{:?}", pending);
        // The same question is never reminded twice.
        state.handle_event(json!({"type": "agent_settled"}));
        assert!(personal_rx.try_recv().is_err());
        assert!(ctx.subagents.take_pending("personal-1").is_empty());
        // Answering closes it; nothing is reminded afterwards.
        ctx.questions
            .answer(&record.question_id, "B", "personal", None, subagents::now_ms())
            .unwrap();
        ctx.questions.close(&record.question_id, subagents::now_ms());
        assert!(ctx.questions.take_unreminded().is_empty());
    }

    #[test]
    fn worker_activity_reaps_only_after_inactivity_timeout() {
        let t0 = Instant::now();
        let mut activity = WorkerActivity::new(t0);
        assert!(!activity.timed_out(t0 + WORKER_HEARTBEAT_INTERVAL));
        activity.note_event(t0 + Duration::from_secs(60));
        assert!(!activity.timed_out(t0 + Duration::from_secs(60)));
        assert!(!activity.timed_out(
            t0 + Duration::from_secs(60) + WORKER_INACTIVITY_TIMEOUT - Duration::from_secs(1)
        ));
        assert!(activity.timed_out(
            t0 + Duration::from_secs(60)
                + WORKER_INACTIVITY_TIMEOUT
                + WORKER_HEARTBEAT_INTERVAL
        ));
    }

    #[test]
    fn route_command_returns_command_when_worker_is_missing_or_closed() {
        let workers: SharedWorkers = Arc::new(Mutex::new(HashMap::new()));
        assert!(matches!(
            route_command(&workers, "missing", PiSessionCommand::Cancel),
            Err(PiSessionCommand::Cancel)
        ));
        let (tx, rx) = channel();
        lock_workers(&workers).insert("closed".into(), tx);
        drop(rx);
        assert!(matches!(
            route_command(&workers, "closed", PiSessionCommand::Cancel),
            Err(PiSessionCommand::Cancel)
        ));
        assert!(!lock_workers(&workers).contains_key("closed"));
    }

    #[test]
    fn resume_and_route_reports_missing_session() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = subagent_test_context(directory.path());
        assert!(matches!(
            resume_and_route(&ctx, "no-such-session-id", PiSessionCommand::Cancel),
            Err(ResumeRouteError::Missing)
        ));
    }

    #[test]
    fn unwatch_detaches_without_stopping_the_worker() {
        let workers: SharedWorkers = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = channel();
        lock_workers(&workers).insert("session-a".into(), tx);
        unwatch_session(&workers, "session-a");
        assert!(lock_workers(&workers).contains_key("session-a"));
        assert!(rx.try_recv().is_err());
    }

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
    /// `cargo test -p copie-desktop-harness live_subagent_roundtrip -- --ignored --nocapture`
    #[test]
    #[ignore = "requires a local pi install and model credentials"]
    #[allow(unsafe_code)]
    fn live_subagent_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[agents]\nsubagents = true\nswarm = false\n").unwrap();
        // SAFETY: this ignored test runs alone against a dedicated temp config.
        unsafe {
            std::env::set_var("COPIE_CONFIG", &config);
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
                .is_some_and(|record| subagents::is_terminal_status(&record.status));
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
            std::env::remove_var("COPIE_CONFIG");
        }
    }

    /// Opt-in end-to-end check: with Swarm mode on and Subagents off, a real
    /// parent session starts two workers with one swarm call and receives both
    /// results. Run with:
    /// `cargo test -p copie-desktop-harness live_swarm_roundtrip -- --ignored --nocapture`
    #[test]
    #[ignore = "requires a local pi install and model credentials"]
    #[allow(unsafe_code)]
    fn live_swarm_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[agents]\nsubagents = false\nswarm = true\n").unwrap();
        // SAFETY: this ignored test runs alone against a dedicated temp config.
        unsafe {
            std::env::set_var("COPIE_CONFIG", &config);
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
                subagents::is_terminal_status(&record.status)
                    && record.last_output.contains("ALPHA_OK")
            });
            let beta_done = beta.is_some_and(|record| {
                subagents::is_terminal_status(&record.status)
                    && record.last_output.contains("BETA_OK")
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
        let boards = SubagentStore::default().swarms_for(&session_id);
        assert!(!boards.is_empty(), "swarm did not persist a board");
        assert!(
            boards.iter().any(|board| {
                board.tasks.len() == 2
                    && board
                        .tasks
                        .iter()
                        .all(|task| subagents::is_terminal_status(&task.status))
            }),
            "swarm board did not record both workers as finished: {boards:#?}"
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
            std::env::remove_var("COPIE_CONFIG");
        }
    }

    #[test]
    fn auto_cancelled_extension_dialog_reaches_the_transcript() {
        let (mut state, updates) = worker_for_test();
        state.handle_event(json!({
            "type": "extension_ui_cancelled",
            "method": "confirm",
            "title": "Clear session?",
            "detail": "All messages will be lost.",
        }));
        let pending = updates.take_pending_for_test();
        assert!(
            pending.iter().any(|update| matches!(
                update,
                Update::ExtensionDialogCancelled { method, title, detail, .. }
                    if method == "confirm"
                        && title == "Clear session?"
                        && detail == "All messages will be lost."
            )),
            "the refused dialog must be reported so the transcript can explain it"
        );
        // A cancellation is a notice, never a failed turn: no error event and
        // no stop notice may be manufactured from it.
        assert!(!pending.iter().any(|update| matches!(
            update,
            Update::Event { event: ApiEvent::Error { .. }, .. }
        )));
    }

    #[test]
    fn live_tool_images_reach_the_transcript_anchored_to_the_call() {
        let (mut state, updates) = worker_for_test();
        state.handle_event(json!({
            "type": "tool_execution_start",
            "toolCallId": "read-1",
            "toolName": "read",
            "args": {"path": "C:/tmp/chart.png"},
        }));
        state.handle_event(json!({
            "type": "tool_execution_end",
            "toolCallId": "read-1",
            "toolName": "read",
            "result": {
                "content": [
                    {"type": "text", "text": "Read image file C:/tmp/chart.png [image/png]"},
                    {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
                ]
            },
            "isError": false,
        }));
        let pending = updates.take_pending_for_test();
        assert!(pending.iter().any(|update| matches!(
            update,
            Update::Event { event: ApiEvent::SidePaneImages { images, .. }, .. }
                if images.len() == 1
                    && images[0].media_type == "image/png"
                    && images[0].data == "iVBORw0KGgo="
                    && images[0].anchor == Some(jcode_sdk::RenderedImageAnchor::ToolCall { id: "read-1".into() })
                    && images[0].source == jcode_sdk::RenderedImageSource::ToolResult { tool_name: "read".into() }
        )), "live tool image was not emitted: {pending:?}");
        assert!(pending.iter().any(|update| matches!(
            update,
            Update::Event { event: ApiEvent::ToolDone { output, .. }, .. }
                if output == "Read image file C:/tmp/chart.png [image/png]"
        )), "tool output must keep only its text, not the image payload");
    }

    fn worker_for_test() -> (WorkerState, UpdateSender) {
        let updates = crate::harness::test_update_sender();
        let directory = std::env::temp_dir().join(format!(
            "copie-worker-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let ctx = subagents::test_context_with(&directory);
        (
            WorkerState::new("retry-test".into(), updates.clone(), None, ctx),
            updates,
        )
    }

    fn assistant_error(message: &str) -> Value {
        json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [],
                "usage": {},
                "stopReason": "error",
                "errorMessage": message,
            }
        })
    }

    fn emitted_errors(updates: &[Update]) -> Vec<String> {
        updates
            .iter()
            .filter_map(|update| match update {
                Update::Event {
                    event: ApiEvent::Error { message, .. },
                    ..
                } => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn retryable_provider_error_is_not_shown_before_pi_retries() {
        let (mut state, updates) = worker_for_test();
        state.handle_event(assistant_error("429 rate limit exceeded"));
        assert!(
            emitted_errors(&updates.take_pending_for_test()).is_empty(),
            "an error that pi may retry must not paint an error card yet"
        );
        state.handle_event(json!({"type": "agent_end", "willRetry": true}));
        let events = updates.take_pending_for_test();
        assert!(
            emitted_errors(&events).is_empty(),
            "pi owns the retry, so the UI must not receive the intermediate error"
        );
        assert!(events.iter().any(|update| matches!(
            update,
            Update::Event {
                event: ApiEvent::ConnectionPhase { phase, .. },
                ..
            } if phase == "retrying"
        )));

        // A successful retried attempt clears any stale error state too.
        state.handle_event(json!({"type": "agent_start"}));
        state.handle_event(json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "ok"}],
                "usage": {},
                "stopReason": "stop",
            }
        }));
        state.handle_event(json!({"type": "agent_end", "willRetry": false}));
        assert!(emitted_errors(&updates.take_pending_for_test()).is_empty());
        assert!(state.last_error.is_none());
    }

    #[test]
    fn final_provider_error_is_shown_once_when_no_retry_follows() {
        let (mut state, updates) = worker_for_test();
        state.handle_event(assistant_error("401 Unauthorized: invalid API key"));
        assert!(emitted_errors(&updates.take_pending_for_test()).is_empty());
        state.handle_event(json!({"type": "agent_end", "willRetry": false}));
        assert_eq!(
            emitted_errors(&updates.take_pending_for_test()),
            vec!["401 Unauthorized: invalid API key".to_string()]
        );
        // A later settle or unrelated event cannot replay the same error.
        state.handle_event(json!({"type": "agent_settled", "aborted": false}));
        assert!(emitted_errors(&updates.take_pending_for_test()).is_empty());
    }

    #[test]
    fn runtime_routes_carry_available_model_usage_for_every_route() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("session.jsonl");
        let entries = [
            json!({"type":"session","id":"s1"}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:01.000Z","message":{"role":"user","content":"hi"}}),
            json!({"type":"message","timestamp":"2026-12-31T00:00:02.000Z","message":{"role":"assistant","provider":"magpie","model":"m1","api":"openai-completions","stopReason":"stop","usage":{"input":1}}}),
        ];
        std::fs::write(
            &file,
            entries
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let usage = sessions::model_usage_at(directory.path());
        let models = vec![
            json!({"id":"m1","provider":"magpie","api":"openai-completions","name":"M1"}),
            json!({"id":"m2","provider":"magpie","api":"openai-completions","name":"M2"}),
        ];
        let routes = model_routes(&models, &usage);
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0].model, "magpie/m1");
        assert_eq!(routes[0].usage.as_ref().unwrap().count, 1);
        let unused = routes[1].usage.as_ref().expect("usage history is available");
        assert_eq!(unused.count, 0);
        assert!(unused.tracking_started_unix_secs.is_some());
    }

    #[test]
    fn active_user_prompts_follow_the_branch_through_compaction() {
        let data = json!({
            "leafId": "change",
            "entries": [
                {"type": "message", "id": "first", "parentId": null,
                 "message": {"role": "user", "content": "one"}},
                {"type": "message", "id": "kept", "parentId": "first",
                 "message": {"role": "assistant", "content": []}},
                {"type": "compaction", "id": "compact", "parentId": "kept",
                 "firstKeptEntryId": "kept", "summary": "old"},
                {"type": "message", "id": "failed", "parentId": "compact",
                 "message": {"role": "user", "content": "two"}},
                {"type": "message", "id": "err", "parentId": "failed",
                 "message": {"role": "assistant", "content": [], "stopReason": "error"}},
                {"type": "context_edit", "id": "edit", "parentId": "err",
                 "targetId": "err", "replacement": null},
                {"type": "model_change", "id": "change", "parentId": "edit"},
                // Abandoned branch from an earlier rewind must not shift the
                // numbering.
                {"type": "message", "id": "stale", "parentId": "compact",
                 "message": {"role": "user", "content": "abandoned"}},
            ]
        });
        let prompts = active_user_prompts(&data);
        let ids: Vec<&str> = prompts
            .iter()
            .filter_map(|entry| entry.get("id").and_then(Value::as_str))
            .collect();
        assert_eq!(ids, vec!["first", "failed"]);
        assert_eq!(prompts[1].get("parentId").and_then(Value::as_str), Some("compact"));
    }
}
