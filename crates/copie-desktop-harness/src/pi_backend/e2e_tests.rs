//! Opt-in end-to-end tests for subagent and swarm safety.
//!
//! These tests run real `pi --mode rpc` parent and child processes against a
//! deterministic local OpenAI-compatible provider. They are ignored by default
//! because they spawn several Node processes and require a local `pi` install.
//! Run them with:
//!
//! `cargo test -p copie-desktop-harness live_subagent_safety_e2e -- --ignored --nocapture`

#![allow(unsafe_code)]

use super::subagents::{self, SubagentRecord, SubagentStore};
use super::*;
use crate::harness::{Bridge, Command, Update};
use jcode_sdk::ApiEvent;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const E2E_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug)]
struct MockToolCall {
    name: String,
    arguments: Value,
}

#[derive(Clone, Debug)]
enum MockReply {
    Text(String),
    ToolCalls {
        calls: Vec<MockToolCall>,
        text: Option<String>,
    },
    SlowText {
        chunks: Vec<String>,
        delay: Duration,
    },
    Hold {
        text: String,
        max: Duration,
    },
}

#[derive(Clone, Debug)]
struct MockRequest {
    body: Value,
    pid: Option<u32>,
}

impl MockRequest {
    fn messages(&self) -> &[Value] {
        self.body
            .get("messages")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn last_message(&self) -> Option<&Value> {
        self.messages().last()
    }

    fn last_role(&self) -> &str {
        self.last_message()
            .and_then(|message| message.get("role"))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    fn last_text(&self) -> String {
        self.last_message()
            .map(message_text)
            .unwrap_or_default()
    }

    fn all_text(&self) -> String {
        self.messages()
            .iter()
            .map(message_text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn tools(&self) -> Vec<String> {
        self.body
            .get("tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| {
                        tool.get("function")
                            .and_then(|function| function.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn has_tool_call_argument(&self, needle: &str) -> bool {
        self.messages().iter().any(|message| {
            let in_tool_calls = message
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|calls| {
                    calls.iter().any(|call| {
                        call.get("function")
                            .and_then(|function| function.get("arguments"))
                            .and_then(Value::as_str)
                            .is_some_and(|arguments| arguments.contains(needle))
                    })
                });
            let in_content = message
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(|blocks| {
                    blocks.iter().any(|block| {
                        block
                            .get("arguments")
                            .is_some_and(|arguments| arguments.to_string().contains(needle))
                    })
                });
            in_tool_calls || in_content
        })
    }
}

fn message_text(message: &Value) -> String {
    let content = message.get("content").unwrap_or(&Value::Null);
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| {
                if block.get("type").and_then(Value::as_str) == Some("text") {
                    block.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(""),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

struct MockServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<MockRequest>>>,
    listener: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(
        behavior: impl Fn(&MockRequest) -> MockReply + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock provider");
        let addr = listener.local_addr().expect("mock provider address");
        listener
            .set_nonblocking(true)
            .expect("nonblocking mock provider");
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let requests: Arc<Mutex<Vec<MockRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let thread_requests = requests.clone();
        let behavior: Arc<dyn Fn(&MockRequest) -> MockReply + Send + Sync> =
            Arc::new(behavior);
        let next_call = Arc::new(AtomicU64::new(1));
        let handle = std::thread::Builder::new()
            .name("mock-pi-provider".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let stop = thread_stop.clone();
                            let requests = thread_requests.clone();
                            let behavior = behavior.clone();
                            let next_call = next_call.clone();
                            let _ = std::thread::Builder::new()
                                .name("mock-pi-request".into())
                                .spawn(move || {
                                    let _ = handle_mock_connection(
                                        stream,
                                        stop,
                                        requests,
                                        behavior,
                                        next_call,
                                    );
                                });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })
            .expect("start mock provider");
        Self {
            addr,
            stop,
            requests,
            listener: Some(handle),
        }
    }

    fn port(&self) -> u16 {
        self.addr.port()
    }

    fn requests(&self) -> Vec<MockRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.listener.take() {
            let _ = handle.join();
        }
    }
}

fn handle_mock_connection(
    mut stream: TcpStream,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<MockRequest>>>,
    behavior: Arc<dyn Fn(&MockRequest) -> MockReply + Send + Sync>,
    next_call: Arc<AtomicU64>,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let peer_port = stream.peer_addr().map(|addr| addr.port()).unwrap_or(0);
    let Some((method, path, body)) = read_http_request(&mut stream) else {
        return Ok(());
    };
    if method == "GET" && path.ends_with("/models") {
        let body = json!({
            "object": "list",
            "data": [{
                "id": "mock-1",
                "object": "model",
                "created": 0,
                "owned_by": "mock"
            }]
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        return Ok(());
    }
    if method != "POST" || !path.ends_with("/chat/completions") {
        let body = r#"{"error":"not found"}"#;
        let response = format!(
            "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        return Ok(());
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let request = MockRequest {
        body,
        pid: pid_for_local_port(peer_port),
    };
    requests
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push(request.clone());
    let reply = behavior(&request);
    let model = request
        .body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("mock-1")
        .to_string();
    // Report usage like a real provider so context accounting and compaction
    // see the same numbers the desktop displays.
    let prompt_chars = serde_json::to_string(&request.body.get("messages").cloned().unwrap_or(Value::Null))
        .map(|text| text.len())
        .unwrap_or(0);
    let prompt_tokens = (prompt_chars / 4).max(1);
    let completion_tokens = match &reply {
        MockReply::Text(text) => (text.len() / 4).max(1),
        _ => 1,
    };
    write_sse_reply(
        &mut stream,
        &model,
        reply,
        &stop,
        &next_call,
        prompt_tokens,
        completion_tokens,
    )
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break index;
        }
        if buffer.len() > 1024 * 1024 {
            return None;
        }
    };
    let header = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = header.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut content_length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let body_start = header_end + 4;
    let mut body = buffer[body_start..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length.min(body.len()));
    Some((method, path, body))
}

fn write_sse_reply(
    stream: &mut TcpStream,
    model: &str,
    reply: MockReply,
    stop: &AtomicBool,
    next_call: &AtomicU64,
    prompt_tokens: usize,
    completion_tokens: usize,
) -> std::io::Result<()> {
    let header = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n";
    stream.write_all(header.as_bytes())?;
    let base = |delta: Value, finish: Option<&str>| {
        json!({
            "id": "chatcmpl-e2e",
            "object": "chat.completion.chunk",
            "created": 0,
            "model": model,
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish
            }]
        })
    };
    let send = |stream: &mut TcpStream, value: Value| -> std::io::Result<()> {
        stream.write_all(format!("data: {value}\n\n").as_bytes())?;
        stream.flush()
    };
    let send_done = |stream: &mut TcpStream| -> std::io::Result<()> {
        stream.write_all(b"data: [DONE]\n\n")?;
        stream.flush()
    };
    match reply {
        MockReply::Text(text) => {
            send(stream, base(json!({"role": "assistant", "content": text}), None))?;
            send(stream, base(json!({}), Some("stop")))?;
            send(
                stream,
                json!({
                    "id": "chatcmpl-e2e",
                    "object": "chat.completion.chunk",
                    "created": 0,
                    "model": model,
                    "choices": [],
                    "usage": {
                        "prompt_tokens": prompt_tokens,
                        "completion_tokens": completion_tokens,
                        "total_tokens": prompt_tokens + completion_tokens,
                    }
                }),
            )?;
        }
        MockReply::ToolCalls { calls, text } => {
            let mut delta = json!({"role": "assistant"});
            if let Some(text) = text {
                delta["content"] = json!(text);
            }
            let tool_calls = calls
                .into_iter()
                .enumerate()
                .map(|(index, call)| {
                    let id = format!("call_{}", next_call.fetch_add(1, Ordering::Relaxed));
                    json!({
                        "index": index,
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.arguments.to_string()
                        }
                    })
                })
                .collect::<Vec<_>>();
            delta["tool_calls"] = Value::Array(tool_calls);
            send(stream, base(delta, None))?;
            send(stream, base(json!({}), Some("tool_calls")))?;
        }
        MockReply::SlowText { chunks, delay } => {
            let mut iter = chunks.into_iter();
            let first = iter.next().unwrap_or_default();
            send(
                stream,
                base(json!({"role": "assistant", "content": first}), None),
            )?;
            for chunk in iter {
                if stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let deadline = Instant::now() + delay;
                while Instant::now() < deadline {
                    if stop.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                send(stream, base(json!({"content": chunk}), None))?;
            }
            send(stream, base(json!({}), Some("stop")))?;
        }
        MockReply::Hold { text, max } => {
            send(
                stream,
                base(json!({"role": "assistant", "content": text}), None),
            )?;
            let deadline = Instant::now() + max;
            while Instant::now() < deadline {
                if stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = send(stream, base(json!({}), Some("stop")));
        }
    }
    send_done(stream)
}

fn pid_for_local_port(port: u16) -> Option<u32> {
    if port == 0 {
        return None;
    }
    #[cfg(windows)]
    {
        let output = ProcessCommand::new("netstat")
            .args(["-ano", "-p", "tcp"])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let parts = line.split_whitespace().collect::<Vec<_>>();
            if parts.len() >= 5
                && parts[0].eq_ignore_ascii_case("TCP")
                && parts[1].ends_with(&format!(":{port}"))
                && parts[3].eq_ignore_ascii_case("ESTABLISHED")
            {
                return parts[4].parse().ok();
            }
        }
    }
    #[cfg(not(windows))]
    {
        let output = ProcessCommand::new("ss").args(["-tnpH"]).output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            if !line.contains(&format!(":{port}")) {
                continue;
            }
            if let Some(index) = line.find("pid=") {
                let digits = line[index + 4..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_digit())
                    .collect::<String>();
                if let Ok(pid) = digits.parse() {
                    return Some(pid);
                }
            }
        }
    }
    None
}

fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let Ok(output) = ProcessCommand::new("tasklist")
            .args(["/FI", &filter, "/NH"])
            .output()
        else {
            return false;
        };
        String::from_utf8_lossy(&output.stdout).contains(&pid.to_string())
    }
    #[cfg(not(windows))]
    {
        ProcessCommand::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

fn kill_process(pid: u32) {
    #[cfg(windows)]
    {
        let _ = ProcessCommand::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .output();
    }
    #[cfg(not(windows))]
    {
        let _ = ProcessCommand::new("kill")
            .args(["-9", &pid.to_string()])
            .output();
    }
}

struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn set(pairs: &[(&'static str, String)]) -> Self {
        let mut saved = Vec::new();
        for (key, value) in pairs {
            saved.push((*key, std::env::var_os(key)));
            unsafe {
                std::env::set_var(key, value);
            }
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..) {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

struct ScenarioEnv {
    _temp: tempfile::TempDir,
    workdir: PathBuf,
    state_home: PathBuf,
    agent_dir: PathBuf,
    _guard: EnvGuard,
}

fn scenario_env(port: u16, subagents_enabled: bool, swarm_enabled: bool) -> ScenarioEnv {
    let temp = tempfile::tempdir().expect("tempdir");
    let agent_dir = temp.path().join("agent");
    let state_home = temp.path().join("state");
    let workdir = temp.path().join("work");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::create_dir_all(&state_home).unwrap();
    std::fs::create_dir_all(&workdir).unwrap();
    let models = json!({
        "providers": {
            "mock": {
                "name": "mock",
                "baseUrl": format!("http://127.0.0.1:{port}/v1"),
                "api": "openai-completions",
                "apiKey": "mock",
                "models": [{
                    "id": "mock-1",
                    "name": "mock-1",
                    "contextWindow": 128000,
                    "maxTokens": 8192,
                    "input": ["text"]
                }]
            }
        }
    });
    std::fs::write(agent_dir.join("models.json"), models.to_string()).unwrap();
    // Keep the real `~/.pi/agent/models.json` startup sync from replacing the
    // isolated mock catalog on developer machines that have one.
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        && let Ok(bytes) = std::fs::read(home.join(".pi").join("agent").join("models.json"))
    {
        let _ = std::fs::write(agent_dir.join(".pi-models-sync"), bytes);
    }
    let settings = json!({
        "defaultProvider": "mock",
        "defaultModel": "mock-1",
        "defaultThinkingLevel": "off",
        "defaultTools": ["read", "bash", "edit", "write", "grep", "find", "ls"],
        "enableInstallTelemetry": false,
        "quietStartup": true
    });
    std::fs::write(agent_dir.join("settings.json"), settings.to_string()).unwrap();
    let config = temp.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[agents]\nsubagents = {subagents_enabled}\nswarm = {swarm_enabled}\n"
        ),
    )
    .unwrap();
    let guard = EnvGuard::set(&[
        (
            "COPIE_AGENT_DIR",
            agent_dir.to_string_lossy().into_owned(),
        ),
        ("XDG_STATE_HOME", state_home.to_string_lossy().into_owned()),
        ("COPIE_CONFIG", config.to_string_lossy().into_owned()),
        ("PI_OFFLINE", "1".into()),
    ]);
    ScenarioEnv {
        _temp: temp,
        workdir,
        state_home,
        agent_dir,
        _guard: guard,
    }
}

fn spawn_bridge() -> Bridge {
    spawn(None)
}

fn wait_updates(
    bridge: &Bridge,
    updates: &mut Vec<Update>,
    timeout: Duration,
    mut done: impl FnMut(&[Update]) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        updates.extend(bridge.drain());
        if done(updates) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn create_parent_session(bridge: &Bridge, workdir: &Path, updates: &mut Vec<Update>) -> String {
    assert!(
        wait_updates(bridge, updates, Duration::from_secs(15), |updates| {
            updates.iter().any(|update| matches!(update, Update::Connected))
        }),
        "bridge did not connect"
    );
    bridge.send(Command::CreateSession {
        working_dir: Some(workdir.to_string_lossy().into_owned()),
        request_id: Some("startup://draft/e2e".into()),
    });
    assert!(
        wait_updates(bridge, updates, Duration::from_secs(30), |updates| {
            updates
                .iter()
                .any(|update| matches!(update, Update::SessionCreated { .. }))
        }),
        "parent session was not created"
    );
    let session_id = updates
        .iter()
        .find_map(|update| match update {
            Update::SessionCreated { session, .. } => Some(session.session_id.clone()),
            _ => None,
        })
        .expect("session created");
    assert!(
        wait_updates(bridge, updates, Duration::from_secs(20), |updates| {
            updates.iter().any(|update| {
                matches!(update, Update::History { session_id: id, .. } if id == &session_id)
            })
        }),
        "parent history did not arrive"
    );
    session_id
}

fn send_prompt(bridge: &Bridge, session_id: &str, content: &str) {
    bridge.send(Command::Send {
        session_id: session_id.to_string(),
        client_id: None,
        content: content.to_string(),
        images: Vec::new(),
    });
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(jsonl_files(&path));
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
    files
}

fn peer_messages(updates: &[Update], session_id: &str) -> Vec<String> {
    updates
        .iter()
        .filter_map(|update| match update {
            Update::Event {
                session_id: id,
                event: ApiEvent::PeerUserMessage { content, .. },
            } if id == session_id => Some(content.clone()),
            _ => None,
        })
        .collect()
}

fn wait_peer_message(
    bridge: &Bridge,
    updates: &mut Vec<Update>,
    session_id: &str,
    marker: &str,
    timeout: Duration,
) -> bool {
    wait_updates(bridge, updates, timeout, |updates| {
        peer_messages(updates, session_id)
            .iter()
            .any(|content| content.contains(marker))
    })
}

fn child_records(parent: &str) -> Vec<SubagentRecord> {
    subagents::all_records()
        .into_iter()
        .filter(|record| record.parent_session_id == parent)
        .collect()
}

fn wait_child(
    bridge: &Bridge,
    updates: &mut Vec<Update>,
    parent: &str,
    label: &str,
    timeout: Duration,
    done: impl Fn(&SubagentRecord) -> bool,
) -> Option<SubagentRecord> {
    let deadline = Instant::now() + timeout;
    loop {
        updates.extend(bridge.drain());
        if let Some(record) = child_records(parent)
            .into_iter()
            .find(|record| record.label == label && done(record))
        {
            return Some(record);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_mock_request(
    server: &MockServer,
    timeout: Duration,
    done: impl Fn(&MockRequest) -> bool,
) -> Option<MockRequest> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(request) = server.requests().into_iter().find(|request| done(request)) {
            return Some(request);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn extract_session_id(text: &str) -> Option<String> {
    let marker = "started in session ";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest
        .find(|ch: char| ch == '.' || ch.is_whitespace())
        .unwrap_or(rest.len());
    let id = &rest[..end];
    (!id.is_empty()).then(|| id.to_string())
}

fn tool_result_texts(server: &MockServer) -> Vec<String> {
    server
        .requests()
        .iter()
        .filter(|request| request.last_role() == "tool")
        .map(MockRequest::last_text)
        .collect()
}

fn first_request_with_marker<'a>(
    requests: &'a [MockRequest],
    marker: &str,
) -> Option<&'a MockRequest> {
    requests
        .iter()
        .find(|request| request.all_text().contains(marker))
}

fn parent_session_prompt(marker: &str) -> String {
    format!("E2E test prompt {marker}. Follow the tool instructions exactly.")
}

fn session_diagnostics(updates: &[Update], session_id: &str) -> String {
    let mut lines = Vec::new();
    for update in updates {
        match update {
            Update::Event {
                session_id: id,
                event: ApiEvent::PeerUserMessage { content, .. },
            } if id == session_id => lines.push(format!("peer={content:?}")),
            Update::SendFailed {
                session_id: id,
                reason,
                ..
            } if id == session_id => lines.push(format!("send_failed={reason:?}")),
            Update::CommandFailed {
                session_id: id,
                reason,
            } if id == session_id => lines.push(format!("command_failed={reason:?}")),
            Update::SessionLost {
                session_id: id,
                reason,
            } if id == session_id => lines.push(format!("session_lost={reason:?}")),
            Update::SessionMissing {
                session_id: id,
                reason,
            } if id == session_id => lines.push(format!("session_missing={reason:?}")),
            _ => {}
        }
    }
    lines.join(" | ")
}

// ---------------------------------------------------------------------------
// Scenario 1: spawn -> child run -> auto report -> subagent_status
// ---------------------------------------------------------------------------

fn scenario_main_chain() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_MAIN_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "probe",
                        "task": "E2E_MAIN_CHILD: report progress then finish."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_status".into(),
                    arguments: json!({}),
                }],
                text: None,
            };
        }
        if role == "tool"
            && last.contains("probe")
            && (last.contains("[running]")
                || last.contains("[done]")
                || last.contains("[idle]")
                || last.contains("[blocked]"))
        {
            return MockReply::Text("PARENT_MAIN_DONE".into());
        }
        if role == "user" && last.contains("E2E_MAIN_CHILD") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_report".into(),
                    arguments: json!({
                        "kind": "progress",
                        "message": "child-mid-report"
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("Report delivered to the parent session") {
            return MockReply::Text("CHILD_FINAL_MAIN".into());
        }
        if role == "user" && last.contains("[subagent \"probe\"") {
            return MockReply::Text("PARENT_ACK_MAIN".into());
        }
        MockReply::Text("FALLBACK_MAIN".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_MAIN_ROOT"));

    let child = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "probe",
        E2E_TIMEOUT,
        |record| subagents::is_terminal_status(&record.status),
    )
    .ok_or("child probe never reached a terminal status")?;
    if child.status != "done" {
        return Err(format!("child status was {}, expected done", child.status));
    }
    if !child.last_output.contains("CHILD_FINAL_MAIN") {
        return Err(format!("child output missing final marker: {}", child.last_output));
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "child-mid-report",
        E2E_TIMEOUT,
    ) {
        return Err(format!(
            "parent did not receive the progress report: {}",
            session_diagnostics(&updates, &parent)
        ));
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "CHILD_FINAL_MAIN",
        E2E_TIMEOUT,
    ) {
        return Err(format!(
            "parent did not receive the automatic final report: {}",
            session_diagnostics(&updates, &parent)
        ));
    }
    let stored = jsonl_files(&env.agent_dir.join("sessions"));
    if !stored.iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(&parent))
    }) {
        return Err(format!(
            "parent session {parent} was not stored under the desktop agent dir: {stored:?}"
        ));
    }
    let requests = server.requests();
    let parent_request = first_request_with_marker(&requests, "E2E_MAIN_ROOT")
        .ok_or("parent request was not recorded")?;
    let parent_tools = parent_request.tools();
    for tool in ["subagent", "subagent_send", "subagent_status", "subagent_abort"] {
        if !parent_tools.iter().any(|name| name == tool) {
            return Err(format!("parent is missing tool {tool}: {parent_tools:?}"));
        }
    }
    if parent_tools.iter().any(|name| name == "swarm") {
        return Err(format!("parent should not have swarm tool: {parent_tools:?}"));
    }
    let child_request = first_request_with_marker(&requests, "E2E_MAIN_CHILD")
        .ok_or("child request was not recorded")?;
    let child_tools = child_request.tools();
    if !child_tools.iter().any(|name| name == "subagent_report") {
        return Err(format!("child is missing subagent_report: {child_tools:?}"));
    }
    for tool in [
        "subagent",
        "swarm",
        "subagent_send",
        "subagent_status",
        "subagent_abort",
        "swarm_post",
    ] {
        if child_tools.iter().any(|name| name == tool) {
            return Err(format!("child must not receive tool {tool}: {child_tools:?}"));
        }
    }
    let status_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool"
            && request.last_text().contains("probe")
            && request.last_text().contains(&child.session_id)
    });
    if status_request.is_none() {
        return Err(format!(
            "subagent_status did not list the child: {:?}",
            tool_result_texts(&server)
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 1b: the Rust `ls` backend answers a real model tool call
// ---------------------------------------------------------------------------

fn scenario_rust_ls_tool() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let role = request.last_role();
        let text = request.last_text();
        if role == "user" && text.contains("E2E_LS_CHAIN") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "ls".into(),
                    arguments: json!({ "path": "." }),
                }],
                text: None,
            };
        }
        if role == "tool" {
            return MockReply::Text("LS_CHAIN_DONE".into());
        }
        MockReply::Text("LS_CHAIN_FALLBACK".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let config = std::env::var("COPIE_CONFIG").map_err(|error| error.to_string())?;
    let mut config_text = std::fs::read_to_string(&config).map_err(|error| error.to_string())?;
    config_text.push_str("rust_tools = true\n");
    std::fs::write(&config, config_text).map_err(|error| error.to_string())?;
    std::fs::write(env.workdir.join("alpha.txt"), "a").map_err(|error| error.to_string())?;
    std::fs::create_dir(env.workdir.join("Beta")).map_err(|error| error.to_string())?;
    std::fs::create_dir(env.workdir.join("gamma")).map_err(|error| error.to_string())?;

    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &session, "E2E_LS_CHAIN");

    let tool_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool" && request.last_text().contains("alpha.txt")
    })
    .ok_or_else(|| {
        format!(
            "ls tool call never returned: {:?}",
            tool_result_texts(&server)
        )
    })?;
    let output = tool_request.last_text();
    if !output.contains("alpha.txt\nBeta/\ngamma/") {
        return Err(format!("unexpected ls output: {output:?}"));
    }
    let ls_tools = tool_request
        .body
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter(|tool| {
                    tool.pointer("/function/name").and_then(Value::as_str) == Some("ls")
                })
                .count()
        })
        .unwrap_or(0);
    if ls_tools != 1 {
        return Err(format!("expected exactly one ls tool, found {ls_tools}"));
    }
    if !wait_update_text(&bridge, &mut updates, "LS_CHAIN_DONE", E2E_TIMEOUT) {
        return Err(format!("final answer missing: {updates:?}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 2: parent -> child steer/followUp and echo suppression
// ---------------------------------------------------------------------------

fn scenario_send_and_echo_suppression() -> Result<(), String> {
    let state = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let behavior_state = state.clone();
    let behavior = move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_ECHO_SPAWN") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "echo",
                        "task": "E2E_ECHO_CHILD: reply with the initial marker."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            if let Some(id) = extract_session_id(&last) {
                behavior_state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert("child_id".into(), id);
            }
            return MockReply::Text("PARENT_ECHO_SPAWNED".into());
        }
        if role == "user" && last.contains("E2E_ECHO_CHILD") {
            return MockReply::Text("ECHO_CHILD_INITIAL".into());
        }
        if role == "user" && last.contains("E2E_ECHO_SEND_STEER") {
            let child = behavior_state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get("child_id")
                .cloned()
                .unwrap_or_default();
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_send".into(),
                    arguments: json!({
                        "session_id": child,
                        "message": "STEER_MARKER",
                        "mode": "steer"
                    }),
                }],
                text: None,
            };
        }
        if role == "user" && last.contains("E2E_ECHO_SEND_FOLLOWUP") {
            let child = behavior_state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get("child_id")
                .cloned()
                .unwrap_or_default();
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_send".into(),
                    arguments: json!({
                        "session_id": child,
                        "message": "FOLLOWUP_MARKER",
                        "mode": "followUp"
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("Message sent to subagent") {
            return MockReply::Text("PARENT_ECHO_SENT".into());
        }
        if role == "user" && last.contains("[subagent \"echo\"") {
            return MockReply::Text("PARENT_ACK_ECHO".into());
        }
        if role == "user" && last.contains("STEER_MARKER") {
            return MockReply::Text("CHILD_ACK_STEER".into());
        }
        if role == "user" && last.contains("FOLLOWUP_MARKER") {
            return MockReply::Text("CHILD_ACK_FOLLOWUP".into());
        }
        MockReply::Text("FALLBACK_ECHO".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_ECHO_SPAWN"));

    let initial = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "echo",
        E2E_TIMEOUT,
        |record| {
            record.status == "done" && record.last_output.contains("ECHO_CHILD_INITIAL")
        },
    )
    .ok_or("echo child did not finish its initial task")?;
    let child_id = initial.session_id.clone();
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "ECHO_CHILD_INITIAL",
        E2E_TIMEOUT,
    ) {
        return Err("parent did not receive the initial child report".into());
    }
    let reports_before = peer_messages(&updates, &parent).len();

    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_ECHO_SEND_STEER"));
    if !wait_child(
        &bridge,
        &mut updates,
        &parent,
        "echo",
        E2E_TIMEOUT,
        |record| {
            record.status == "done" && record.last_output.contains("CHILD_ACK_STEER")
        },
    )
    .is_some()
    {
        return Err("child did not receive the steer message".into());
    }
    if !wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("STEER_MARKER")
    })
    .is_some()
    {
        return Err("mock provider never saw the steer message".into());
    }
    // Give the child worker a moment to settle and potentially echo.
    std::thread::sleep(Duration::from_millis(500));
    updates.extend(bridge.drain());
    if peer_messages(&updates, &parent)
        .iter()
        .any(|content| content.contains("CHILD_ACK_STEER"))
    {
        return Err("steer-triggered run echoed back to the parent".into());
    }

    send_prompt(
        &bridge,
        &parent,
        &parent_session_prompt("E2E_ECHO_SEND_FOLLOWUP"),
    );
    if !wait_child(
        &bridge,
        &mut updates,
        &parent,
        "echo",
        E2E_TIMEOUT,
        |record| {
            record.status == "done" && record.last_output.contains("CHILD_ACK_FOLLOWUP")
        },
    )
    .is_some()
    {
        return Err("child did not receive the followUp message".into());
    }
    std::thread::sleep(Duration::from_millis(500));
    updates.extend(bridge.drain());
    if peer_messages(&updates, &parent)
        .iter()
        .any(|content| content.contains("CHILD_ACK_FOLLOWUP"))
    {
        return Err("followUp-triggered run echoed back to the parent".into());
    }
    let reports_after = peer_messages(&updates, &parent).len();
    if reports_after < reports_before {
        return Err("parent report history was lost".into());
    }
    let send_results = tool_result_texts(&server);
    if !send_results
        .iter()
        .any(|text| text.contains(&child_id) && text.contains("accepted"))
    {
        return Err("subagent_send tool result did not report acceptance".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 3: report truncation keeps the tail and full output in metadata
// ---------------------------------------------------------------------------

/// Two workers, two different jobs, two different biases. Proves the whole
/// chain the tool layer used to break: the tool argument becomes the child's
/// environment, its prompt segment, and its ability to report a result without
/// inventing test evidence for work that changed no code.
fn scenario_multi_worker_bias() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_BIAS_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![
                    MockToolCall {
                        name: "subagent".into(),
                        arguments: json!({
                            "label": "fix-login",
                            "worker_function": "dev",
                            "task": "E2E_BIAS_IMPL: keep the email when the login form re-renders."
                        }),
                    },
                    MockToolCall {
                        name: "subagent".into(),
                        arguments: json!({
                            "label": "audit-recall",
                            "worker_function": "research",
                            "task": "E2E_BIAS_RESEARCH: list which memory entries recall can surface."
                        }),
                    },
                ],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::Text("PARENT_BIAS_SPAWNED".into());
        }
        if role == "user" && last.contains("E2E_BIAS_IMPL") {
            return MockReply::Text("IMPL_DONE".into());
        }
        if role == "user" && last.contains("E2E_BIAS_RESEARCH") {
            // A read-only investigation: no files changed, so no test evidence.
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_report".into(),
                    arguments: json!({"kind": "result", "message": "RECALL_RESEARCH_DONE"}),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("Report delivered to the parent session") {
            return MockReply::Text("RESEARCH_TURN_DONE".into());
        }
        if role == "user" && last.contains("[subagent \"") {
            return MockReply::Text("PARENT_BIAS_ACK".into());
        }
        MockReply::Text("FALLBACK_BIAS".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_BIAS_ROOT"));

    let records = || {
        child_records(&parent)
            .into_iter()
            .map(|record| format!("{}={}:{}", record.label, record.status, record.worker_function.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let implementation = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "fix-login",
        E2E_TIMEOUT,
        |record| subagents::is_terminal_status(&record.status),
    )
    .ok_or_else(|| format!("the dev worker never reached a terminal status; children: {}", records()))?;
    let research = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "audit-recall",
        E2E_TIMEOUT,
        |record| subagents::is_terminal_status(&record.status),
    )
    .ok_or_else(|| format!("the research worker never reached a terminal status; children: {}", records()))?;

    if implementation.worker_function.as_deref() != Some("dev") {
        return Err(format!(
            "the dev worker reported worker_function={:?}",
            implementation.worker_function
        ));
    }
    if research.worker_function.as_deref() != Some("research") {
        return Err(format!(
            "the research worker reported worker_function={:?}",
            research.worker_function
        ));
    }
    // Each bias must reach prompt assembly, not just the record.
    for (record, expected) in [
        (&implementation, "worker.dev@"),
        (&research, "worker.research@"),
    ] {
        let version = record.prompt_version.clone().unwrap_or_default();
        if !version.contains(expected) {
            return Err(format!(
                "prompt_version {version:?} does not carry {expected}"
            ));
        }
    }
    if !implementation.last_output.contains("IMPL_DONE") {
        return Err(format!(
            "the dev worker did not do its own job: {}",
            implementation.last_output
        ));
    }
    // The research result carried no test evidence. It must still be accepted:
    // a read-only turn owes none, and a rejected report would surface as an
    // error instead of reaching the parent. A second report from the same batch
    // may wait in the parent's queue rather than wake it, so nudge the parent
    // once and then look for it.
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "RECALL_RESEARCH_DONE",
        Duration::from_secs(5),
    ) {
        send_prompt(&bridge, &parent, &parent_session_prompt("E2E_BIAS_NUDGE"));
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "RECALL_RESEARCH_DONE",
        E2E_TIMEOUT,
    ) {
        let seen = peer_messages(&updates, &parent);
        return Err(format!(
            "the research result never reached the parent; child output={:?} parent messages={seen:?}",
            research.last_output
        ));
    }
    Ok(())
}

fn scenario_report_truncation() -> Result<(), String> {
    let long_output = format!("HEAD_MARKER{}TAIL_MARKER", "x".repeat(5200));
    let behavior_output = long_output.clone();
    let behavior = move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_TRUNC_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "long",
                        "task": "E2E_TRUNC_CHILD: emit the long output."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::Text("PARENT_TRUNC_SPAWNED".into());
        }
        if role == "user" && last.contains("E2E_TRUNC_CHILD") {
            return MockReply::Text(behavior_output.clone());
        }
        if role == "user" && last.contains("[subagent \"long\"") {
            return MockReply::Text("PARENT_ACK_TRUNC".into());
        }
        MockReply::Text("FALLBACK_TRUNC".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_TRUNC_ROOT"));

    let child = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "long",
        E2E_TIMEOUT,
        |record| record.status == "done",
    )
    .ok_or("truncation child did not finish")?;
    if !child.last_output.contains("HEAD_MARKER") || !child.last_output.contains("TAIL_MARKER") {
        return Err("stored child output lost content before truncation".into());
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "TAIL_MARKER",
        E2E_TIMEOUT,
    ) {
        return Err("parent did not receive the truncated report tail".into());
    }
    let reports = peer_messages(&updates, &parent);
    let report = reports
        .iter()
        .find(|content| content.contains("TAIL_MARKER"))
        .ok_or("truncated report was not found")?;
    if !report.contains("HEAD_MARKER") {
        return Err("parent report lost the conclusion at the front".into());
    }
    if !report.contains("omitted ") {
        return Err("truncated report did not state the omitted character count".into());
    }
    if !report.contains("subagent_status") {
        return Err("truncated report did not point at subagent_status".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 4: subagent_abort terminates the real child process
// ---------------------------------------------------------------------------

fn scenario_abort_termination() -> Result<(), String> {
    let state = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let behavior_state = state.clone();
    let child_started = Arc::new(AtomicBool::new(false));
    let behavior_child_started = child_started.clone();
    let behavior = move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_ABORT_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "abortee",
                        "task": "E2E_ABORT_CHILD: stay busy."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline && !behavior_child_started.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(25));
            }
            let child = extract_session_id(&last).unwrap_or_default();
            behavior_state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert("child_id".into(), child.clone());
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_abort".into(),
                    arguments: json!({"session_id": child}),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("abortee") {
            return MockReply::Text("PARENT_ABORT_DONE".into());
        }
        if role == "user" && last.contains("E2E_ABORT_CHILD") {
            behavior_child_started.store(true, Ordering::SeqCst);
            return MockReply::Hold {
                text: "CHILD_ABORT_RUNNING".into(),
                max: Duration::from_secs(20),
            };
        }
        if role == "user" && last.contains("[subagent \"abortee\"") {
            return MockReply::Text("PARENT_ACK_ABORT".into());
        }
        MockReply::Text("FALLBACK_ABORT".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_ABORT_ROOT"));

    let child_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_ABORT_CHILD")
    })
    .ok_or("abort child never called the provider")?;
    let pid = child_request
        .pid
        .ok_or("could not resolve the abort child process id")?;
    let child = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "abortee",
        E2E_TIMEOUT,
        |record| subagents::is_terminal_status(&record.status),
    )
    .ok_or("aborted child never reached a terminal status")?;
    if child.status != "aborted" {
        return Err(format!(
            "aborted child status was {}, expected aborted",
            child.status
        ));
    }
    if !wait_until(Duration::from_secs(8), || !process_alive(pid)) {
        return Err(format!("child process {pid} was still alive after abort"));
    }
    let abort_results = tool_result_texts(&server);
    if !abort_results
        .iter()
        .any(|text| text.contains(&child.session_id) && text.contains("aborted"))
    {
        return Err(format!(
            "subagent_abort tool result did not report aborted: {abort_results:?}"
        ));
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "aborted",
        E2E_TIMEOUT,
    ) {
        return Err("parent was not notified that the child was aborted".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 5: child cannot spawn, forged tokens and spoofed identities fail
// ---------------------------------------------------------------------------

fn scenario_security_boundaries() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_SECURITY_ROOT") {
            let command = r#"echo ROOT_SPOOF:$(curl -s -X POST "http://127.0.0.1:$COPIE_CONTROL_PORT/rpc" -H "content-type: application/json" -H "x-copie-token: $COPIE_SESSION_TOKEN" --data-binary '{"method":"status","params":{"parent_session_id":"spoofed-session"}}')"#;
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "bash".into(),
                    arguments: json!({"command": command}),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("ROOT_SPOOF:") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "secure",
                        "task": "E2E_SECURITY_CHILD: probe the control channel."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::Text("PARENT_SECURITY_SPAWNED".into());
        }
        if role == "user" && last.contains("E2E_SECURITY_CHILD") {
            let command = r#"echo CHILD_SPAWN:$(curl -s -X POST "http://127.0.0.1:$COPIE_CONTROL_PORT/rpc" -H "content-type: application/json" -H "x-copie-token: $COPIE_SESSION_TOKEN" --data-binary '{"method":"spawn","params":{"task":"nested"}}'); echo CHILD_FORGED:$(curl -s -X POST "http://127.0.0.1:$COPIE_CONTROL_PORT/rpc" -H "content-type: application/json" -H "x-copie-token: forged-token" --data-binary '{"method":"report","params":{"message":"FORGED_SHOULD_NOT_DELIVER"}}'); echo CHILD_SPOOF:$(curl -s -X POST "http://127.0.0.1:$COPIE_CONTROL_PORT/rpc" -H "content-type: application/json" -H "x-copie-token: $COPIE_SESSION_TOKEN" --data-binary '{"method":"report","params":{"parent_session_id":"spoofed-parent","message":"SPOOFED_SHOULD_NOT_DELIVER"}}')"#;
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "bash".into(),
                    arguments: json!({"command": command}),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("CHILD_SPAWN:") {
            return MockReply::Text("CHILD_SECURITY_DONE".into());
        }
        if role == "user" && last.contains("[subagent \"secure\"") {
            return MockReply::Text("PARENT_ACK_SECURITY".into());
        }
        MockReply::Text("FALLBACK_SECURITY".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_SECURITY_ROOT"));

    let child = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "secure",
        E2E_TIMEOUT,
        |record| subagents::is_terminal_status(&record.status),
    )
    .ok_or("security child did not finish")?;
    if child.status != "done" {
        return Err(format!("security child status was {}", child.status));
    }
    let requests = server.requests();
    let child_request = first_request_with_marker(&requests, "E2E_SECURITY_CHILD")
        .ok_or("security child request was not recorded")?;
    let child_tools = child_request.tools();
    if !child_tools.iter().any(|name| name == "subagent_report") {
        return Err("security child is missing subagent_report".into());
    }
    for tool in ["subagent", "swarm", "subagent_send", "subagent_status", "subagent_abort"] {
        if child_tools.iter().any(|name| name == tool) {
            return Err(format!("security child unexpectedly has {tool}"));
        }
    }
    let results = tool_result_texts(&server);
    let root_spoof = results
        .iter()
        .find(|text| text.contains("ROOT_SPOOF:"))
        .ok_or("root spoof probe did not run")?;
    if !root_spoof.contains("does not match") {
        return Err(format!("root spoof was not rejected: {root_spoof}"));
    }
    let child_probe = results
        .iter()
        .find(|text| text.contains("CHILD_SPAWN:"))
        .ok_or("child probe did not run")?;
    if !child_probe.contains("root session") {
        return Err(format!("child spawn was not rejected as non-root: {child_probe}"));
    }
    if !child_probe.contains("unauthorized") {
        return Err(format!("forged token was not rejected: {child_probe}"));
    }
    if !child_probe.contains("does not match") {
        return Err(format!("spoofed child parent was not rejected: {child_probe}"));
    }
    if child_records(&parent).len() != 1 {
        return Err("a child spawned a nested subagent".into());
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "CHILD_SECURITY_DONE",
        E2E_TIMEOUT,
    ) {
        return Err("security child did not report its final result".into());
    }
    if peer_messages(&updates, &parent)
        .iter()
        .any(|content| content.contains("FORGED_SHOULD_NOT_DELIVER")
            || content.contains("SPOOFED_SHOULD_NOT_DELIVER"))
    {
        return Err("forged or spoofed report reached the parent".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 6: per-parent concurrency limit rejects the fifth child
// ---------------------------------------------------------------------------

fn scenario_concurrency_limit() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_LIMIT_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "limit-1",
                        "task": "E2E_LIMIT_CHILD_1: stay busy."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            let next = ["limit-2", "limit-3", "limit-4", "limit-5"]
                .into_iter()
                .find(|label| !last.contains(&format!("subagent \"{label}\"")))
                .unwrap_or("limit-5");
            let index = next.trim_start_matches("limit-");
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": next,
                        "task": format!("E2E_LIMIT_CHILD_{index}: stay busy.")
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("subagent limit reached") {
            return MockReply::Text("PARENT_LIMIT_DONE".into());
        }
        if role == "tool" && last.contains("subagent \"limit-") {
            return MockReply::Text("PARENT_LIMIT_STOP".into());
        }
        if role == "user" && last.contains("E2E_LIMIT_CHILD_") {
            return MockReply::Hold {
                text: "LIMIT_CHILD_RUNNING".into(),
                max: Duration::from_secs(20),
            };
        }
        MockReply::Text("FALLBACK_LIMIT".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_LIMIT_ROOT"));

    if !wait_until(E2E_TIMEOUT, || {
        updates.extend(bridge.drain());
        child_records(&parent).len() >= 4
    }) {
        return Err(format!(
            "expected 4 children, found {}",
            child_records(&parent).len()
        ));
    }
    if !wait_until(E2E_TIMEOUT, || {
        updates.extend(bridge.drain());
        tool_result_texts(&server)
            .iter()
            .any(|text| text.contains("subagent limit reached"))
    }) {
        return Err("fifth spawn was not rejected by the per-parent limit".into());
    }
    let records = child_records(&parent);
    if records.len() != 4 {
        return Err(format!(
            "limit should leave exactly 4 children, found {}",
            records.len()
        ));
    }
    let results = tool_result_texts(&server);
    let rejection = results
        .iter()
        .find(|text| text.contains("subagent limit reached"))
        .ok_or("missing limit rejection")?;
    if !rejection.contains("max 4") {
        return Err(format!("limit rejection did not mention max 4: {rejection}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 7: crashing child becomes error and notifies the parent
// ---------------------------------------------------------------------------

fn scenario_crash_reports_error() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_CRASH_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "crasher",
                        "task": "E2E_CRASH_CHILD: wait for a crash."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::Text("PARENT_CRASH_READY".into());
        }
        if role == "user" && last.contains("E2E_CRASH_CHILD") {
            return MockReply::Hold {
                text: "CRASH_CHILD_RUNNING".into(),
                max: Duration::from_secs(20),
            };
        }
        if role == "user" && last.contains("[subagent \"crasher\"") {
            return MockReply::Text("PARENT_ACK_CRASH".into());
        }
        MockReply::Text("FALLBACK_CRASH".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_CRASH_ROOT"));

    let child_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_CRASH_CHILD")
    })
    .ok_or("crash child never called the provider")?;
    let pid = child_request
        .pid
        .ok_or("could not resolve the crash child process id")?;
    kill_process(pid);
    if !wait_until(Duration::from_secs(8), || !process_alive(pid)) {
        return Err(format!("failed to kill crash child process {pid}"));
    }
    let child = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "crasher",
        E2E_TIMEOUT,
        |record| subagents::is_terminal_status(&record.status),
    )
    .ok_or("crashed child never reached a terminal status")?;
    if child.status != "crashed" {
        return Err(format!(
            "crashed child status was {}, expected crashed",
            child.status
        ));
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "crasher",
        E2E_TIMEOUT,
    ) {
        return Err("parent was not notified about the crashed child".into());
    }
    let notices = peer_messages(&updates, &parent);
    if !notices
        .iter()
        .any(|content| content.contains("crasher") && content.contains("crashed"))
    {
        return Err(format!("parent crash notice was not a crash notice: {notices:?}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 8: inactive worker is reaped after the timeout
// ---------------------------------------------------------------------------

fn scenario_timeout_reap() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_TIMEOUT_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "sleepy",
                        "task": "E2E_TIMEOUT_CHILD: finish immediately."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::SlowText {
                chunks: (0..14).map(|index| format!("parent-stream-{index} ")).collect(),
                delay: Duration::from_millis(500),
            };
        }
        if role == "user" && last.contains("E2E_TIMEOUT_CHILD") {
            return MockReply::Text("TIMEOUT_CHILD_DONE".into());
        }
        if role == "user" && last.contains("[subagent \"sleepy\"") {
            return MockReply::Text("PARENT_ACK_TIMEOUT".into());
        }
        MockReply::Text("FALLBACK_TIMEOUT".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let _timeout_guard = EnvGuard::set(&[("COPIE_WORKER_INACTIVITY_MS", "2000".into())]);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_TIMEOUT_ROOT"));

    let child = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "sleepy",
        E2E_TIMEOUT,
        |record| {
            record.status == "done" && record.last_output.contains("TIMEOUT_CHILD_DONE")
        },
    )
    .ok_or("timeout child did not finish")?;
    let child_id = child.session_id.clone();
    let reaped = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "sleepy",
        E2E_TIMEOUT,
        |record| record.status == "stopped",
    );
    if reaped.is_none() {
        return Err(format!("idle child {child_id} was not reaped"));
    }
    if !wait_peer_message(
        &bridge,
        &mut updates,
        &parent,
        "without activity",
        E2E_TIMEOUT,
    ) {
        return Err("parent was not notified about the reaped child".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 9: swarm spawn, board, swarm_post and blocked status
// ---------------------------------------------------------------------------

fn scenario_swarm_board() -> Result<(), String> {
    let blocked_ready = Arc::new(AtomicBool::new(false));
    let behavior_blocked = blocked_ready.clone();
    let behavior = move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_SWARM_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "swarm".into(),
                    arguments: json!({
                        "tasks": [
                            {"label": "alpha", "task": "E2E_SWARM_ALPHA: post and block."},
                            {"label": "beta", "task": "E2E_SWARM_BETA: finish."}
                        ]
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.starts_with("Swarm ") && last.contains(" started ") {
            // Wait for alpha to reach blocked before querying status.
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline && !behavior_blocked.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(25));
            }
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_status".into(),
                    arguments: json!({}),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("Swarm board") {
            return MockReply::Text("SWARM_PARENT_DONE".into());
        }
        if role == "user" && last.contains("E2E_SWARM_BETA") {
            return MockReply::Text("BETA_DONE".into());
        }
        if role == "user" && last.contains("E2E_SWARM_ALPHA") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "swarm_post".into(),
                    arguments: json!({
                        "kind": "progress",
                        "message": "alpha-progress"
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("Posted to swarm task") {
            if !request.has_tool_call_argument("alpha-needs-input") {
                return MockReply::ToolCalls {
                    calls: vec![MockToolCall {
                        name: "swarm_post".into(),
                        arguments: json!({
                            "kind": "blocked",
                            "message": "alpha-needs-input"
                        }),
                    }],
                    text: None,
                };
            }
            behavior_blocked.store(true, Ordering::SeqCst);
            return MockReply::Hold {
                text: "ALPHA_BLOCKED_WAITING".into(),
                max: Duration::from_secs(20),
            };
        }
        if role == "user" && last.contains("[subagent \"beta\"") {
            return MockReply::Text("PARENT_ACK_BETA".into());
        }
        MockReply::Text("FALLBACK_SWARM".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, true);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_SWARM_ROOT"));

    let beta = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "beta",
        E2E_TIMEOUT,
        |record| record.status == "done" && record.last_output.contains("BETA_DONE"),
    )
    .ok_or("swarm beta worker did not finish")?;
    let alpha = wait_child(
        &bridge,
        &mut updates,
        &parent,
        "alpha",
        E2E_TIMEOUT,
        |record| record.status == "blocked",
    )
    .ok_or("swarm alpha worker never became blocked")?;
    let board = SubagentStore::default()
        .swarms_for(&parent)
        .into_iter()
        .find(|board| board.swarm_id == alpha.swarm_id.clone().unwrap_or_default())
        .ok_or("swarm board was not persisted")?;
    let alpha_task = board
        .tasks
        .iter()
        .find(|task| task.id == alpha.task_id.clone().unwrap_or_default())
        .ok_or("alpha task was missing from the board")?;
    if alpha_task.status != "blocked" {
        return Err(format!("alpha board task status was {}", alpha_task.status));
    }
    if !alpha_task
        .messages
        .iter()
        .any(|message| message.kind == "progress" && message.message.contains("alpha-progress"))
    {
        return Err("alpha progress message was not on the board".into());
    }
    if !alpha_task
        .messages
        .iter()
        .any(|message| message.kind == "blocked" && message.message.contains("alpha-needs-input"))
    {
        return Err("alpha blocked message was not on the board".into());
    }
    let beta_task = board
        .tasks
        .iter()
        .find(|task| task.id == beta.task_id.clone().unwrap_or_default())
        .ok_or("beta task was missing from the board")?;
    if beta_task.status != "done" {
        return Err(format!("beta board task status was {}", beta_task.status));
    }
    if !wait_peer_message(&bridge, &mut updates, &parent, "BETA_DONE", E2E_TIMEOUT) {
        return Err("parent did not receive beta's result".into());
    }
    let status_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool" && request.last_text().contains("Swarm board")
    });
    let Some(status_request) = status_request else {
        return Err(format!(
            "subagent_status never returned the swarm board: {:?}",
            tool_result_texts(&server)
        ));
    };
    let status_text = status_request.last_text();
    if !status_text.contains("[blocked]") {
        return Err(format!(
            "subagent_status output did not show the blocked swarm board: {status_text}"
        ));
    }
    let requests = server.requests();
    let alpha_request = first_request_with_marker(&requests, "E2E_SWARM_ALPHA")
        .ok_or("alpha request was not recorded")?;
    let alpha_tools = alpha_request.tools();
    if !alpha_tools.iter().any(|name| name == "swarm_post") {
        return Err(format!("swarm worker is missing swarm_post: {alpha_tools:?}"));
    }
    if !alpha_tools.iter().any(|name| name == "subagent_report") {
        return Err("swarm worker is missing subagent_report".into());
    }
    for tool in ["subagent", "swarm", "subagent_send", "subagent_status", "subagent_abort"] {
        if alpha_tools.iter().any(|name| name == tool) {
            return Err(format!("swarm worker unexpectedly has {tool}"));
        }
    }
    let parent_request = first_request_with_marker(&requests, "E2E_SWARM_ROOT")
        .ok_or("swarm parent request was not recorded")?;
    let parent_tools = parent_request.tools();
    if !parent_tools.iter().any(|name| name == "swarm") {
        return Err("swarm parent is missing swarm tool".into());
    }
    if parent_tools.iter().any(|name| name == "subagent") {
        return Err("swarm-only parent should not have subagent tool".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario 10: pending reports persist across a bridge restart
// ---------------------------------------------------------------------------

fn handoff_marker(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("copie-e2e-{name}-{}.txt", std::process::id()))
}

fn bash_handoff_behavior(marker: PathBuf) -> impl Fn(&MockRequest) -> MockReply + Send + Sync {
    let marker = marker.to_string_lossy().replace('\\', "/");
    move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_BASH_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "bash".into(),
                    arguments: json!({"command": format!("sleep 5; echo done > {marker}")}),
                }],
                text: None,
            };
        }
        if role == "user" && last.contains("E2E_BASH_STEER") {
            return MockReply::Text("ANSWERED_WHILE_TOOL_RUNNING".into());
        }
        if last.contains("finished after") {
            return MockReply::Text("E2E_BASH_DONE".into());
        }
        if role == "tool" && last.contains("moved to the background") {
            return MockReply::Text("E2E_BASH_BACKGROUND_ACK".into());
        }
        MockReply::Text("FALLBACK_BASH".into())
    }
}

fn wait_update_text(bridge: &Bridge, updates: &mut Vec<Update>, marker: &str, timeout: Duration) -> bool {
    wait_updates(bridge, updates, timeout, |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event { event: ApiEvent::TextDelta { text, .. }, .. } if text.contains(marker)
            )
        })
    })
}


// ---------------------------------------------------------------------------
// Scenario: explicit memory save persists and is recalled by the next turn
// ---------------------------------------------------------------------------

fn memory_behavior(request: &MockRequest) -> MockReply {
    let last = request.last_text();
    let role = request.last_role();
    if role == "user" && last.contains("E2E_MEMORY_REMEMBER") {
        return MockReply::ToolCalls {
            calls: vec![MockToolCall {
                name: "memory_save".into(),
                arguments: json!({
                    "text": "回答先给结论，再给依据",
                    "scope": "global",
                    "topic": "user",
                    "title": "回答风格",
                    "kind": "preference",
                    "key": "pref-answer-style",
                    "confirmed_by": "user"
                }),
            }],
            text: None,
        };
    }
    if role == "tool" && last.contains("USER.md") {
        return MockReply::Text("E2E_MEMORY_SAVED".into());
    }
    if role == "user" && last.contains("E2E_MEMORY_RECALL") {
        return MockReply::Text("E2E_MEMORY_RECALLED".into());
    }
    if role == "user" && last.contains("E2E_MEMORY_TOPIC_SAVE") {
        return MockReply::ToolCalls {
            calls: vec![MockToolCall {
                name: "memory_save".into(),
                arguments: json!({
                    "text": "发布前必须先跑 smoke 测试",
                    "scope": "global",
                    "topic": "deployment",
                    "title": "部署约定",
                    "kind": "decision",
                    "key": "deploy-smoke"
                }),
            }],
            text: None,
        };
    }
    if role == "tool" && last.contains("topics/deployment.md") {
        return MockReply::Text("E2E_MEMORY_TOPIC_SAVED".into());
    }
    if role == "user" && last.contains("E2E_MEMORY_NO_RECALL") {
        return MockReply::Text("E2E_MEMORY_NO_RECALL_DONE".into());
    }
    if role == "user" && last.contains("E2E_MEMORY_AUTO_RECALL") {
        return MockReply::Text("E2E_MEMORY_AUTO_RECALLED".into());
    }
    if role == "user" && last.contains("E2E_MEMORY_EXPIRED_SAVE") {
        return MockReply::ToolCalls {
            calls: vec![MockToolCall {
                name: "memory_save".into(),
                arguments: json!({
                    "text": "临时发布窗口，过期后不再有效",
                    "scope": "global",
                    "topic": "temporary",
                    "title": "临时发布窗口",
                    "expires_at_ms": 1
                }),
            }],
            text: None,
        };
    }
    if role == "tool" && last.contains("topics/temporary.md") {
        return MockReply::Text("E2E_MEMORY_EXPIRED_SAVED".into());
    }
    if role == "user" && last.contains("E2E_MEMORY_CONSOLIDATE") {
        return MockReply::ToolCalls {
            calls: vec![MockToolCall {
                name: "memory_consolidate".into(),
                arguments: json!({"scope": "global", "apply": true}),
            }],
            text: None,
        };
    }
    if role == "tool" && last.contains("Applied:") {
        return MockReply::Text("E2E_MEMORY_CONSOLIDATED".into());
    }
    MockReply::Text("FALLBACK_MEMORY".into())
}

fn scenario_memory_save_and_recall() -> Result<(), String> {
    let server = MockServer::start(memory_behavior);
    let env = scenario_env(server.port(), false, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    if !wait_updates(&bridge, &mut updates, Duration::from_secs(15), |updates| {
        updates.iter().any(|update| matches!(update, Update::Connected))
    }) {
        return Err("bridge did not connect".into());
    }
    let personal_path = subagents::state_dir().join("personal.json");
    if !wait_until(Duration::from_secs(30), || personal_path.exists()) {
        return Err(format!(
            "personal session record was not created at {}",
            personal_path.display()
        ));
    }
    let personal: Value =
        serde_json::from_str(&std::fs::read_to_string(&personal_path).unwrap()).unwrap();
    let session = personal["session_id"]
        .as_str()
        .ok_or("personal.json has no session_id")?
        .to_string();

    send_prompt(&bridge, &session, "E2E_MEMORY_REMEMBER 记住回答先给结论");
    let saved = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool" && request.last_text().contains("USER.md")
    });
    if saved.is_none() {
        return Err(format!(
            "memory_save tool did not reach USER.md: {:?}",
            tool_result_texts(&server)
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_SAVED", E2E_TIMEOUT) {
        return Err("memory save turn did not finish".into());
    }
    let user_memory = subagents::state_dir().join("memory").join("USER.md");
    let stored = std::fs::read_to_string(&user_memory)
        .map_err(|error| format!("USER.md missing at {}: {error}", user_memory.display()))?;
    if !stored.contains("回答先给结论，再给依据") {
        return Err(format!("USER.md did not persist the fact: {stored}"));
    }

    // The next turn's injected memory section must recall the persisted fact.
    send_prompt(&bridge, &session, "E2E_MEMORY_RECALL");
    let recall = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_MEMORY_RECALL")
    })
    .ok_or("recall request was not recorded")?;
    if !recall.all_text().contains("回答先给结论，再给依据") {
        return Err(format!(
            "recalled request did not include the saved memory: {}",
            recall.all_text()
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_RECALLED", E2E_TIMEOUT) {
        return Err("memory recall turn did not finish".into());
    }

    // A non-core topic entry is automatically recalled for a matching prompt
    // without an explicit memory_search call.
    send_prompt(&bridge, &session, "E2E_MEMORY_TOPIC_SAVE 记住发布前要跑 smoke 测试");
    let topic_saved = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool" && request.last_text().contains("topics/deployment.md")
    });
    if topic_saved.is_none() {
        return Err(format!(
            "topic memory_save did not reach topics/deployment.md: {:?}",
            tool_result_texts(&server)
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_TOPIC_SAVED", E2E_TIMEOUT) {
        return Err("topic memory save turn did not finish".into());
    }
    let topic_memory = subagents::state_dir()
        .join("memory")
        .join("topics")
        .join("deployment.md");
    let stored_topic = std::fs::read_to_string(&topic_memory)
        .map_err(|error| format!("topics/deployment.md missing: {error}"))?;
    if !stored_topic.contains("发布前必须先跑 smoke 测试") {
        return Err(format!("topic memory was not persisted: {stored_topic}"));
    }
    send_prompt(
        &bridge,
        &session,
        "E2E_MEMORY_AUTO_RECALL 这次发布前需要做什么 smoke 检查？",
    );
    let auto_recall = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user"
            && request.last_text().contains("E2E_MEMORY_AUTO_RECALL")
    })
    .ok_or("auto recall request was not recorded")?;
    if !auto_recall.all_text().contains("自动召回")
        || !auto_recall.all_text().contains("发布前必须先跑 smoke 测试")
    {
        return Err(format!(
            "auto recall section did not include the topic memory: {}",
            auto_recall.all_text()
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_AUTO_RECALLED", E2E_TIMEOUT) {
        return Err("auto recall turn did not finish".into());
    }

    // A non-matching prompt must not inject the deployment topic. This guards
    // against over-eager recall that would silently burn tokens every turn.
    send_prompt(&bridge, &session, "E2E_MEMORY_NO_RECALL 今天天气怎么样？");
    let no_recall = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user"
            && request.last_text().contains("E2E_MEMORY_NO_RECALL")
    })
    .ok_or("negative auto recall request was not recorded")?;
    if no_recall.all_text().contains("自动召回")
        || no_recall
            .all_text()
            .contains("发布前必须先跑 smoke 测试")
    {
        return Err(format!(
            "non-matching prompt received deployment auto recall: {}",
            no_recall.all_text()
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_NO_RECALL_DONE", E2E_TIMEOUT) {
        return Err("negative auto recall turn did not finish".into());
    }

    // Deterministic consolidation marks an expired entry without deleting it.
    send_prompt(&bridge, &session, "E2E_MEMORY_EXPIRED_SAVE 记住临时发布窗口");
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_EXPIRED_SAVED", E2E_TIMEOUT) {
        return Err("expired entry save turn did not finish".into());
    }
    let temporary_file = subagents::state_dir()
        .join("memory")
        .join("topics")
        .join("temporary.md");
    let before = std::fs::read_to_string(&temporary_file)
        .map_err(|error| format!("topics/temporary.md missing: {error}"))?;
    if !before.contains("\"active\"") {
        return Err(format!("temporary entry was not active before consolidation: {before}"));
    }
    send_prompt(&bridge, &session, "E2E_MEMORY_CONSOLIDATE 清理过期记忆");
    let consolidated = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool" && request.last_text().contains("Applied:")
    });
    if consolidated.is_none() {
        return Err(format!(
            "memory_consolidate did not return an applied summary: {:?}",
            tool_result_texts(&server)
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_MEMORY_CONSOLIDATED", E2E_TIMEOUT) {
        return Err("consolidation turn did not finish".into());
    }
    let after = std::fs::read_to_string(&temporary_file)
        .map_err(|error| format!("topics/temporary.md missing after consolidation: {error}"))?;
    if !after.contains("\"expired\"") {
        return Err(format!("consolidation did not mark the entry expired: {after}"));
    }
    let _ = env;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario: the separate agent shell setting drives the real agent tools
// ---------------------------------------------------------------------------

fn agent_shell_behavior(request: &MockRequest) -> MockReply {
    let last = request.last_text();
    let role = request.last_role();
    if role == "user" && last.contains("E2E_AGENT_SHELL_GIT_BASH") {
        return MockReply::ToolCalls {
            calls: vec![MockToolCall {
                name: "bash".into(),
                arguments: json!({
                    "command": "printf 'GIT_BASH_OK:%s\\n' \"$BASH_VERSION\""
                }),
            }],
            text: None,
        };
    }
    if role == "tool" && last.contains("GIT_BASH_OK:") {
        return MockReply::Text("E2E_AGENT_SHELL_BASH_DONE".into());
    }
    if role == "user" && last.contains("E2E_AGENT_SHELL_POWERSHELL") {
        return MockReply::ToolCalls {
            calls: vec![MockToolCall {
                name: "powershell".into(),
                arguments: json!({
                    "command": "Write-Output ('PS_OK:' + $PSVersionTable.PSVersion.ToString())"
                }),
            }],
            text: None,
        };
    }
    if role == "tool" && last.contains("PS_OK:") {
        return MockReply::Text("E2E_AGENT_SHELL_PS_DONE".into());
    }
    MockReply::Text("FALLBACK_AGENT_SHELL".into())
}

fn scenario_agent_shell_selection() -> Result<(), String> {
    let server = MockServer::start(agent_shell_behavior);
    let env = scenario_env(server.port(), false, false);
    let config = env._temp.path().join("config.toml");
    std::fs::write(
        &config,
        "[terminal]\nshell = \"powershell\"\n\n[agents]\nsubagents = false\nswarm = false\nshell = \"git_bash\"\n",
    )
    .unwrap();
    // Reproduce a machine whose old settings.json points at a missing Git
    // install. The selected agent shell must still work, and both shell tools
    // are offered so the policy has to remove the unselected one.
    let settings_path = env.agent_dir.join("settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    settings["shellPath"] = json!("E:\\Missing\\Git\\bin\\bash.exe");
    settings["defaultTools"] = json!(["read", "bash", "powershell", "edit", "write", "grep", "find", "ls"]);
    std::fs::write(&settings_path, settings.to_string()).unwrap();

    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);

    send_prompt(&bridge, &session, "E2E_AGENT_SHELL_GIT_BASH");
    let bash_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_AGENT_SHELL_GIT_BASH")
    })
    .ok_or("git_bash request was not recorded")?;
    let bash_tools = bash_request.tools();
    if !bash_tools.iter().any(|name| name == "bash") {
        return Err(format!("git_bash agent request is missing bash: {bash_tools:?}"));
    }
    if bash_tools.iter().any(|name| name == "powershell") {
        return Err(format!(
            "git_bash agent request still exposes powershell: {bash_tools:?}"
        ));
    }
    if !wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool"
            && request.last_text().contains("GIT_BASH_OK:")
            && request.last_text().contains("5.")
    })
    .is_some()
    {
        return Err(format!(
            "git_bash tool did not execute through bash: {:?}",
            tool_result_texts(&server)
        ));
    }
    if !wait_update_text(
        &bridge,
        &mut updates,
        "E2E_AGENT_SHELL_BASH_DONE",
        E2E_TIMEOUT,
    ) {
        return Err("git_bash turn did not finish".into());
    }

    // Simulate the settings UI changing the agent shell in the already-open
    // session: persist config plus the state file the extension watches.
    std::fs::write(
        &config,
        "[terminal]\nshell = \"git_bash\"\n\n[agents]\nsubagents = false\nswarm = false\nshell = \"powershell\"\n",
    )
    .unwrap();
    copie_desktop_model::terminal_shell::write_agent_shell_state_for_spec("powershell")
        .expect("publish live agent shell state");

    send_prompt(&bridge, &session, "E2E_AGENT_SHELL_POWERSHELL");
    let ps_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user"
            && request.last_text().contains("E2E_AGENT_SHELL_POWERSHELL")
    })
    .ok_or("powershell request was not recorded")?;
    let ps_tools = ps_request.tools();
    if !ps_tools.iter().any(|name| name == "powershell") {
        return Err(format!(
            "powershell agent request is missing powershell: {ps_tools:?}"
        ));
    }
    if ps_tools.iter().any(|name| name == "bash") {
        return Err(format!(
            "powershell agent request still exposes bash: {ps_tools:?}"
        ));
    }
    if !wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "tool" && request.last_text().contains("PS_OK:")
    })
    .is_some()
    {
        return Err(format!(
            "powershell tool did not execute through PowerShell: {:?}",
            tool_result_texts(&server)
        ));
    }
    if !wait_update_text(
        &bridge,
        &mut updates,
        "E2E_AGENT_SHELL_PS_DONE",
        E2E_TIMEOUT,
    ) {
        return Err("powershell turn did not finish".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario: a steering message answers while the running bash keeps going
// ---------------------------------------------------------------------------

fn scenario_bash_background_handoff() -> Result<(), String> {
    let marker = handoff_marker("handoff");
    let _ = std::fs::remove_file(&marker);
    let server = MockServer::start(bash_handoff_behavior(marker.clone()));
    let env = scenario_env(server.port(), false, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &session, "E2E_BASH_ROOT");
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event { event: ApiEvent::ToolStart { name, .. }, .. } if name == "bash"
            )
        })
    }) {
        return Err("bash tool never started".into());
    }
    send_prompt(&bridge, &session, "E2E_BASH_STEER");
    let answered = wait_update_text(
        &bridge,
        &mut updates,
        "ANSWERED_WHILE_TOOL_RUNNING",
        Duration::from_secs(4),
    );
    if !answered {
        return Err("steering message was not answered while bash ran".into());
    }
    if marker.exists() {
        return Err("bash finished before the steering reply: it was awaited, not backgrounded".into());
    }
    if !wait_until(Duration::from_secs(12), || marker.exists()) {
        return Err("background bash did not finish in the running session".into());
    }
    if wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_text().contains("finished after")
    })
    .is_none()
    {
        let seen: Vec<String> = server
            .requests()
            .iter()
            .map(|request| format!("{}: {}", request.last_role(), request.last_text()))
            .collect();
        return Err(format!(
            "background result was not reported back to the model: {seen:?}"
        ));
    }
    if !wait_update_text(&bridge, &mut updates, "E2E_BASH_DONE", E2E_TIMEOUT) {
        return Err("model did not continue after the background result".into());
    }
    let _ = std::fs::remove_file(&marker);
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario: background commands follow the session; keep_running outlives it
// ---------------------------------------------------------------------------

fn scenario_bash_session_ownership() -> Result<(), String> {
    let detach_marker = handoff_marker("detach");
    let keep_marker = handoff_marker("keep");
    for marker in [&detach_marker, &keep_marker] {
        let _ = std::fs::remove_file(marker);
    }
    let detach = detach_marker.to_string_lossy().replace('\\', "/");
    let keep = keep_marker.to_string_lossy().replace('\\', "/");
    let behavior = move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_BASH_SESSION_DETACH") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "bash".into(),
                    arguments: json!({"command": format!("sleep 5; echo done > {detach}")}),
                }],
                text: None,
            };
        }
        if role == "user" && last.contains("E2E_BASH_SESSION_KEEP") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "bash".into(),
                    arguments: json!({"command": format!("sleep 5; echo done > {keep}"), "keep_running": true}),
                }],
                text: None,
            };
        }
        if role == "user" && last.contains("E2E_BASH_SESSION_STEER") {
            return MockReply::Text("E2E_BASH_SESSION_ANSWER".into());
        }
        MockReply::Text("FALLBACK_BASH_SESSION".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &session, "E2E_BASH_SESSION_KEEP");
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event { event: ApiEvent::ToolStart { name, .. }, .. } if name == "bash"
            )
        })
    }) {
        return Err("keep_running bash never started".into());
    }
    // The session ends while the keep_running command is still running.
    drop(bridge);
    if !wait_until(Duration::from_secs(12), || keep_marker.exists()) {
        return Err("keep_running command stopped with the session".into());
    }

    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &session, "E2E_BASH_SESSION_DETACH");
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event { event: ApiEvent::ToolStart { name, .. }, .. } if name == "bash"
            )
        })
    }) {
        return Err("detach bash never started".into());
    }
    send_prompt(&bridge, &session, "E2E_BASH_SESSION_STEER");
    if !wait_update_text(
        &bridge,
        &mut updates,
        "E2E_BASH_SESSION_ANSWER",
        Duration::from_secs(4),
    ) {
        return Err("steering message was not answered".into());
    }
    drop(bridge);
    std::thread::sleep(Duration::from_secs(7));
    if detach_marker.exists() {
        return Err("background bash outlived its session".into());
    }
    let _ = std::fs::remove_file(&keep_marker);
    Ok(())
}

fn scenario_pending_restart() -> Result<(), String> {
    let parent_killed = Arc::new(AtomicBool::new(false));
    let behavior_parent_killed = parent_killed.clone();
    let behavior = move |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("E2E_PENDING_ROOT") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent".into(),
                    arguments: json!({
                        "label": "pending",
                        "task": "E2E_PENDING_CHILD: report after the parent goes away."
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("started in session ") {
            return MockReply::Text("PARENT_PENDING_READY".into());
        }
        if role == "user" && last.contains("E2E_PENDING_CHILD") {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline && !behavior_parent_killed.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(25));
            }
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "subagent_report".into(),
                    arguments: json!({
                        "kind": "progress",
                        "message": "PENDING_REPORT_MARKER"
                    }),
                }],
                text: None,
            };
        }
        if role == "tool" && last.contains("Report delivered to the parent session") {
            return MockReply::Text("PENDING_CHILD_DONE".into());
        }
        if role == "user" && last.contains("PENDING_REPORT_MARKER") {
            return MockReply::Text("PARENT_GOT_PENDING".into());
        }
        MockReply::Text("FALLBACK_PENDING".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), true, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_PENDING_ROOT"));

    let parent_request = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_PENDING_ROOT")
    })
    .ok_or("parent request was not recorded")?;
    let parent_pid = parent_request
        .pid
        .ok_or("could not resolve the parent process id")?;
    if wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_PENDING_CHILD")
    })
    .is_none()
    {
        return Err("pending child never called the provider".into());
    }
    if !wait_child(
        &bridge,
        &mut updates,
        &parent,
        "pending",
        E2E_TIMEOUT,
        |record| record.status == "running",
    )
    .is_some()
    {
        return Err("pending child was not running".into());
    }
    kill_process(parent_pid);
    if !wait_until(Duration::from_secs(8), || !process_alive(parent_pid)) {
        return Err(format!("failed to kill parent process {parent_pid}"));
    }
    // Wait for the bridge to notice the parent worker is gone.
    let _ = wait_updates(&bridge, &mut updates, Duration::from_secs(8), |updates| {
        updates
            .iter()
            .any(|update| matches!(update, Update::SessionLost { session_id, .. } if session_id == &parent))
    });
    parent_killed.store(true, Ordering::SeqCst);

    let pending_path = env
        .state_home
        .join("copie")
        .join("subagents")
        .join("pending")
        .join(format!("{parent}.json"));
    if !wait_until(E2E_TIMEOUT, || {
        std::fs::read_to_string(&pending_path)
            .map(|text| text.contains("PENDING_REPORT_MARKER"))
            .unwrap_or(false)
    }) {
        return Err(format!(
            "pending report was not persisted at {}",
            pending_path.display()
        ));
    }
    drop(bridge);
    std::thread::sleep(Duration::from_millis(500));

    let bridge2 = spawn_bridge();
    let mut updates2 = Vec::new();
    assert!(
        wait_updates(&bridge2, &mut updates2, Duration::from_secs(15), |updates| {
            updates.iter().any(|update| matches!(update, Update::Connected))
        }),
        "restarted bridge did not connect"
    );
    bridge2.send(Command::Watch {
        session_id: parent.clone(),
    });
    if !wait_peer_message(
        &bridge2,
        &mut updates2,
        &parent,
        "PENDING_REPORT_MARKER",
        E2E_TIMEOUT,
    ) {
        return Err("pending report was not delivered after the restart".into());
    }
    if !wait_updates(&bridge2, &mut updates2, E2E_TIMEOUT, |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::TextDelta { text, .. },
                    ..
                } if text.contains("PARENT_GOT_PENDING")
            )
        })
    }) {
        return Err("resumed parent did not process the pending report".into());
    }
    if std::fs::read_to_string(&pending_path)
        .map(|text| text.contains("PENDING_REPORT_MARKER"))
        .unwrap_or(false)
    {
        return Err("pending report file was not cleared after delivery".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario: skill settings changes reload a live session
// ---------------------------------------------------------------------------

fn scenario_skills_reload() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        if request.last_role() == "user" && last.contains("E2E_SKILLS_ONE") {
            return MockReply::Text("SKILLS_ONE_DONE".into());
        }
        if request.last_role() == "user" && last.contains("E2E_SKILLS_TWO") {
            return MockReply::Text("SKILLS_TWO_DONE".into());
        }
        if request.last_role() == "user" && last.contains("E2E_SKILLS_THREE") {
            return MockReply::Text("SKILLS_THREE_DONE".into());
        }
        MockReply::Text("FALLBACK_SKILLS".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let write_skill = |root: &Path, name: &str, description: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n"),
        )
        .unwrap();
    };
    write_skill(
        &env.agent_dir.join("skills"),
        "desktop-skill",
        "Desktop skill for the reload test",
    );
    write_skill(
        &env.workdir.join(".pi").join("skills"),
        "project-skill",
        "Project skill for the reload test",
    );
    // Trust the project so Pi loads its project skills in this isolated run.
    let settings_path = env.agent_dir.join("settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    settings["defaultProjectTrust"] = json!("always");
    std::fs::write(&settings_path, settings.to_string()).unwrap();

    // A repository root stops the ancestor `.agents/skills` walk inside the
    // temp directory, and the fake home keeps the real user skills out.
    std::fs::create_dir_all(env.workdir.join(".git")).unwrap();
    let fake_home = env.workdir.join("fake-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let roots = copie_desktop_model::skills::SkillRoots {
        agent_dir: env.agent_dir.clone(),
        home_dir: Some(fake_home),
        working_dir: Some(env.workdir.clone()),
    };
    let find_skill = |name: &str| {
        copie_desktop_model::skills::discover(&roots)
            .skills
            .into_iter()
            .find(|skill| skill.name == name)
            .ok_or_else(|| format!("skill {name} was not discovered"))
    };

    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let parent = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_SKILLS_ONE"));
    let first = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user"
            && request.last_text().contains("E2E_SKILLS_ONE")
    })
    .ok_or("the first skills prompt never reached the provider")?;
    let system = first.all_text();
    for name in ["desktop-skill", "project-skill"] {
        if !system.contains(name) {
            return Err(format!("the session prompt is missing skill {name}"));
        }
    }
    if !wait_update_text(&bridge, &mut updates, "SKILLS_ONE_DONE", E2E_TIMEOUT) {
        return Err("the first skills turn did not finish".into());
    }

    let desktop = find_skill("desktop-skill")?;
    let project = find_skill("project-skill")?;
    copie_desktop_model::skills::set_enabled(&roots, &desktop, false)
        .map_err(|error| format!("disable desktop skill: {error}"))?;
    copie_desktop_model::skills::set_enabled(&roots, &project, false)
        .map_err(|error| format!("disable project skill: {error}"))?;
    if !desktop.target.exists() || !project.target.exists() {
        return Err("disabling a skill removed its files from disk".into());
    }
    bridge.send(Command::RefreshRuntime {
        session_id: parent.clone(),
    });
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_SKILLS_TWO"));
    let second = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user"
            && request.last_text().contains("E2E_SKILLS_TWO")
    })
    .ok_or("the second skills prompt never reached the provider")?;
    let system = second.all_text();
    for name in ["desktop-skill", "project-skill"] {
        if system.contains(name) {
            return Err(format!("disabled skill {name} is still in the session prompt"));
        }
    }
    if !wait_update_text(&bridge, &mut updates, "SKILLS_TWO_DONE", E2E_TIMEOUT) {
        return Err("the second skills turn did not finish".into());
    }

    let desktop = find_skill("desktop-skill")?;
    let project = find_skill("project-skill")?;
    copie_desktop_model::skills::set_enabled(&roots, &desktop, true)
        .map_err(|error| format!("enable desktop skill: {error}"))?;
    copie_desktop_model::skills::delete_skill(&roots, &project)
        .map_err(|error| format!("delete project skill: {error}"))?;
    if project.target.exists() {
        return Err("deleting a skill left its folder on disk".into());
    }
    bridge.send(Command::RefreshRuntime {
        session_id: parent.clone(),
    });
    send_prompt(&bridge, &parent, &parent_session_prompt("E2E_SKILLS_THREE"));
    let third = wait_mock_request(&server, E2E_TIMEOUT, |request| {
        request.last_role() == "user"
            && request.last_text().contains("E2E_SKILLS_THREE")
    })
    .ok_or("the third skills prompt never reached the provider")?;
    let system = third.all_text();
    if !system.contains("desktop-skill") {
        return Err("re-enabled desktop skill is missing from the session prompt".into());
    }
    if system.contains("project-skill") {
        return Err("deleted project skill is still in the session prompt".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario: an idle worker reaped after the timeout reattaches on send
// ---------------------------------------------------------------------------

fn scenario_idle_worker_resumes_on_send() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        if request.last_role() == "user" && request.last_text().contains("E2E_IDLE_BEFORE") {
            return MockReply::Text("IDLE_BEFORE_DONE".into());
        }
        if request.last_role() == "user" && request.last_text().contains("E2E_IDLE_RESUME") {
            return MockReply::Text("IDLE_RESUME_DONE".into());
        }
        MockReply::Text("FALLBACK_IDLE".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let _timeout_guard = EnvGuard::set(&[("COPIE_WORKER_INACTIVITY_MS", "2000".into())]);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    send_prompt(&bridge, &session, &parent_session_prompt("E2E_IDLE_BEFORE"));
    if !wait_update_text(
        &bridge,
        &mut updates,
        "IDLE_BEFORE_DONE",
        Duration::from_secs(30),
    ) {
        return Err("initial turn did not finish".into());
    }
    std::thread::sleep(Duration::from_millis(4000));
    updates.clear();
    send_prompt(&bridge, &session, &parent_session_prompt("E2E_IDLE_RESUME"));
    if wait_updates(&bridge, &mut updates, Duration::from_secs(30), |updates| {
        updates
            .iter()
            .any(|update| matches!(update, Update::SendFailed { .. }))
    }) {
        return Err(format!(
            "send after the idle reap failed as disconnected: {}",
            session_diagnostics(&updates, &session)
        ));
    }
    if !wait_update_text(
        &bridge,
        &mut updates,
        "IDLE_RESUME_DONE",
        Duration::from_secs(30),
    ) {
        return Err(format!(
            "idle worker did not resume and answer: {}",
            session_diagnostics(&updates, &session)
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scenario: an open panel keeps its pi process; a closed panel is reaped
// ---------------------------------------------------------------------------

fn scenario_watched_worker_survives_idle() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        if request.last_role() == "user" {
            for marker in ["E2E_WATCHED_ONE", "E2E_WATCHED_TWO", "E2E_WATCHED_THREE"] {
                if last.contains(marker) {
                    return MockReply::Text(format!("{marker}_DONE"));
                }
            }
        }
        MockReply::Text("FALLBACK_WATCHED".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let _timeout_guard = EnvGuard::set(&[("COPIE_WORKER_INACTIVITY_MS", "2000".into())]);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    let turn = |bridge: &Bridge,
                updates: &mut Vec<Update>,
                marker: &str|
     -> Result<Option<u32>, String> {
        send_prompt(bridge, &session, &parent_session_prompt(marker));
        let done = format!("{marker}_DONE");
        if !wait_update_text(bridge, updates, &done, Duration::from_secs(30)) {
            return Err(format!(
                "{marker} did not finish: {}",
                session_diagnostics(updates, &session)
            ));
        }
        wait_mock_request(&server, Duration::from_secs(5), |request| {
            request.last_role() == "user" && request.last_text().contains(marker)
        })
        .and_then(|request| request.pid)
        .map(Some)
        .ok_or_else(|| format!("{marker} provider request had no pi pid"))
    };

    let pid_one = turn(&bridge, &mut updates, "E2E_WATCHED_ONE")?
        .ok_or("missing pid for E2E_WATCHED_ONE")?;
    bridge.send(Command::Watch {
        session_id: session.clone(),
    });
    std::thread::sleep(Duration::from_millis(4000));
    let pid_two = turn(&bridge, &mut updates, "E2E_WATCHED_TWO")?
        .ok_or("missing pid for E2E_WATCHED_TWO")?;
    if pid_one != pid_two {
        return Err(format!(
            "watched session was reaped: pi pid changed from {pid_one} to {pid_two}"
        ));
    }

    bridge.send(Command::Unwatch {
        session_id: session.clone(),
    });
    std::thread::sleep(Duration::from_millis(4000));
    let pid_three = turn(&bridge, &mut updates, "E2E_WATCHED_THREE")?
        .ok_or("missing pid for E2E_WATCHED_THREE")?;
    if pid_three == pid_two {
        return Err(format!(
            "unwatched session was not reaped: pi pid stayed {pid_two}"
        ));
    }
    Ok(())
}


/// Context-window override persistence, image retention pruning and both
/// manual and 80%-threshold auto-compaction against a real pi process.
fn scenario_context_controls() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let last = request.last_text();
        let role = request.last_role();
        if role == "user" && last.contains("conversation to summarize") {
            return MockReply::Text("E2E_COMPACT_SUMMARY".into());
        }
        if role == "user" && last.contains("E2E_CONTEXT_IMG_ONE") {
            return MockReply::Text("CONTEXT_IMG_ONE_DONE".into());
        }
        if role == "user" && last.contains("E2E_CONTEXT_IMG_TWO") {
            return MockReply::Text("CONTEXT_IMG_TWO_DONE".into());
        }
        if role == "user" && last.contains("E2E_CONTEXT_AUTO") {
            return MockReply::Text("CONTEXT_AUTO_DONE".into());
        }
        MockReply::Text("FALLBACK_CONTEXT".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    // Accept image input on the mock model and let compaction keep a tiny tail
    // so a small context override can exercise compaction end to end.
    let models: Value = serde_json::from_str(
        &std::fs::read_to_string(env.agent_dir.join("models.json")).unwrap(),
    )
    .unwrap();
    let mut models = models;
    models["providers"]["mock"]["models"][0]["input"] = json!(["text", "image"]);
    std::fs::write(env.agent_dir.join("models.json"), models.to_string()).unwrap();
    let settings_path = env.agent_dir.join("settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    settings["compaction"] = json!({"keepRecentTokens": 100, "reserveTokens": 1000});
    std::fs::write(&settings_path, settings.to_string()).unwrap();

    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    if !wait_updates(&bridge, &mut updates, Duration::from_secs(15), |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::ContextCapChanged {
                        max_context_tokens: None,
                        effective_budget: 128_000,
                        ..
                    },
                    ..
                }
            )
        })
    }) {
        return Err(format!(
            "initial context cap did not arrive: {}",
            session_diagnostics(&updates, &session)
        ));
    }

    bridge.send(Command::SessionOperation {
        session_id: session.clone(),
        operation: SessionOperation::SetContextWindow(Some(200_000)),
    });
    if !wait_updates(&bridge, &mut updates, Duration::from_secs(10), |updates| {
        updates.iter().any(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::ContextCapChanged {
                        max_context_tokens: Some(200_000),
                        effective_budget: 200_000,
                        ..
                    },
                    ..
                }
            )
        })
    }) {
        return Err(format!(
            "override cap did not arrive: {}",
            session_diagnostics(&updates, &session)
        ));
    }
    let stored = copie_desktop_model::context_settings::load_at(&env.agent_dir, &session);
    if stored.context_window != Some(200_000) {
        return Err(format!("override was not persisted: {stored:?}"));
    }
    copie_desktop_model::context_settings::update_at(&env.agent_dir, &session, |settings| {
        settings.keep_recent_images = Some(1);
    })
    .map_err(|error| format!("persist keep_recent_images: {error}"))?;

    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    for marker in ["E2E_CONTEXT_IMG_ONE", "E2E_CONTEXT_IMG_TWO"] {
        bridge.send(Command::Send {
            session_id: session.clone(),
            client_id: None,
            content: parent_session_prompt(marker),
            images: vec![("image/png".into(), png.into())],
        });
        let done = format!("CONTEXT_IMG_{}_DONE", if marker.ends_with("ONE") { "ONE" } else { "TWO" });
        if !wait_update_text(&bridge, &mut updates, &done, E2E_TIMEOUT) {
            return Err(format!(
                "{marker} did not finish: {}",
                session_diagnostics(&updates, &session)
            ));
        }
    }
    let second = wait_mock_request(&server, Duration::from_secs(10), |request| {
        request.last_role() == "user" && request.last_text().contains("E2E_CONTEXT_IMG_TWO")
    })
    .ok_or("second image turn never reached the provider")?;
    let image_blocks = second
        .messages()
        .iter()
        .filter_map(|message| message.get("content").and_then(Value::as_array))
        .flatten()
        .filter(|block| {
            block.get("type").and_then(Value::as_str) == Some("image_url")
                || block.get("image_url").is_some()
        })
        .count();
    if image_blocks != 1 {
        return Err(format!(
            "expected only the newest image in context, found {image_blocks} image blocks"
        ));
    }
    if !second
        .all_text()
        .contains("[Earlier image omitted by copie image retention]")
    {
        return Err("older image was not replaced with the retention notice".into());
    }

    let before_manual = updates
        .iter()
        .filter(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::Compaction { .. },
                    ..
                }
            )
        })
        .count();
    bridge.send(Command::SessionOperation {
        session_id: session.clone(),
        operation: SessionOperation::Compact,
    });
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        updates
            .iter()
            .filter(|update| {
                matches!(
                    update,
                    Update::Event {
                        event: ApiEvent::Compaction { .. },
                        ..
                    }
                )
            })
            .count()
            > before_manual
    }) {
        return Err(format!(
            "manual compaction did not complete: {}",
            session_diagnostics(&updates, &session)
        ));
    }

    let before_auto = updates
        .iter()
        .filter(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::Compaction { .. },
                    ..
                }
            )
        })
        .count();
    bridge.send(Command::SessionOperation {
        session_id: session.clone(),
        operation: SessionOperation::SetContextWindow(Some(1_500)),
    });
    let long = format!(
        "E2E_CONTEXT_AUTO {}",
        "context filler sentence. ".repeat(400)
    );
    send_prompt(&bridge, &session, &long);
    if !wait_update_text(&bridge, &mut updates, "CONTEXT_AUTO_DONE", E2E_TIMEOUT) {
        return Err(format!(
            "auto-compaction turn did not finish: {}",
            session_diagnostics(&updates, &session)
        ));
    }
    if !wait_updates(&bridge, &mut updates, Duration::from_secs(30), |updates| {
        updates
            .iter()
            .filter(|update| {
                matches!(
                    update,
                    Update::Event {
                        event: ApiEvent::Compaction { .. },
                        ..
                    }
                )
            })
            .count()
            > before_auto
    }) {
        return Err(format!(
            "80% auto-compaction did not run: {}",
            session_diagnostics(&updates, &session)
        ));
    }
    Ok(())
}

fn latest_runtime_routes(updates: &[Update], session_id: &str) -> Option<Vec<ModelRouteInfo>> {
    updates.iter().rev().find_map(|update| match update {
        Update::Event {
            session_id: id,
            event: ApiEvent::RuntimeInfo { routes, .. },
        } if id == session_id => Some(routes.clone()),
        _ => None,
    })
}

fn scenario_model_usage() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        if request.last_role() == "user" {
            let text = request.last_text();
            if text.contains("E2E_MODEL_USAGE_ONE") {
                return MockReply::Text("USAGE_ONE_DONE".into());
            }
            if text.contains("E2E_MODEL_USAGE_TWO") {
                return MockReply::Text("USAGE_TWO_DONE".into());
            }
        }
        MockReply::Text("FALLBACK_USAGE".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        latest_runtime_routes(updates, &session).is_some()
    }) {
        return Err("initial RuntimeInfo did not arrive".into());
    }
    let routes = latest_runtime_routes(&updates, &session).unwrap();
    if routes.is_empty() || routes.iter().any(|route| route.usage.is_none()) {
        return Err(format!(
            "every pi route must carry usable usage metadata: {routes:?}"
        ));
    }
    let initial = routes
        .iter()
        .find(|route| route.model == "mock/mock-1")
        .and_then(|route| route.usage.clone())
        .ok_or_else(|| format!("mock/mock-1 missing from initial routes: {routes:?}"))?;
    if initial.count != 0 {
        return Err(format!("new session started with usage count {}", initial.count));
    }
    for (marker, done, expected) in [
        ("E2E_MODEL_USAGE_ONE", "USAGE_ONE_DONE", 1),
        ("E2E_MODEL_USAGE_TWO", "USAGE_TWO_DONE", 2),
    ] {
        send_prompt(&bridge, &session, &parent_session_prompt(marker));
        if !wait_update_text(&bridge, &mut updates, done, E2E_TIMEOUT) {
            return Err(format!("{marker} did not finish"));
        }
        let matched = wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
            latest_runtime_routes(updates, &session)
                .and_then(|routes| {
                    routes
                        .into_iter()
                        .find(|route| route.model == "mock/mock-1")
                })
                .and_then(|route| route.usage)
                .is_some_and(|usage| usage.count == expected)
        });
        if !matched {
            return Err(format!(
                "picker usage did not reach {expected} after {marker}: {:?}",
                latest_runtime_routes(&updates, &session)
            ));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local pi install; spawns real pi against a local mock provider"]
fn live_rust_ls_tool_e2e() {
    if let Err(error) = scenario_rust_ls_tool() {
        panic!("rust ls tool e2e failed: {error}");
    }
}

#[test]
#[ignore = "requires a local pi install; spawns real pi against a local mock provider"]
fn live_model_usage_e2e() {
    if let Err(error) = scenario_model_usage() {
        panic!("model usage e2e failed: {error}");
    }
}

#[test]
#[ignore = "requires a local pi install; spawns real pi against a local mock provider"]
fn live_context_controls_e2e() {
    if let Err(error) = scenario_context_controls() {
        panic!("context controls e2e failed: {error}");
    }
}

#[test]
#[ignore = "requires a local pi install; spawns real pi parent and child sessions against a local mock provider"]
fn live_subagent_safety_e2e() {
    let scenarios: Vec<(&str, fn() -> Result<(), String>)> = vec![
        ("main_chain_spawn_report_status", scenario_main_chain),
        (
            "send_steer_followup_echo_suppression",
            scenario_send_and_echo_suppression,
        ),
        ("report_truncation", scenario_report_truncation),
        ("multi_worker_bias", scenario_multi_worker_bias),
        ("abort_terminates_child_process", scenario_abort_termination),
        ("security_boundaries", scenario_security_boundaries),
        ("concurrency_limit", scenario_concurrency_limit),
        ("crash_reports_error", scenario_crash_reports_error),
        ("timeout_reap", scenario_timeout_reap),
        ("swarm_board_blocked", scenario_swarm_board),
        ("pending_restart", scenario_pending_restart),
        ("skills_toggle_reload", scenario_skills_reload),
        ("memory_save_and_recall", scenario_memory_save_and_recall),
        ("agent_shell_selection", scenario_agent_shell_selection),
        ("rust_ls_tool", scenario_rust_ls_tool),
        ("bash_background_handoff", scenario_bash_background_handoff),
        ("bash_session_ownership", scenario_bash_session_ownership),
        ("idle_worker_resumes_on_send", scenario_idle_worker_resumes_on_send),
        ("watched_worker_survives_idle", scenario_watched_worker_survives_idle),
    ];
    let mut failures = Vec::new();
    let filter = std::env::var("COPIE_E2E_SCENARIO").ok();
    for (name, scenario) in scenarios {
        if let Some(filter) = filter.as_deref()
            && !name.contains(filter)
        {
            continue;
        }
        eprintln!("\n=== E2E scenario: {name} ===");
        let started = Instant::now();
        match scenario() {
            Ok(()) => eprintln!(
                "PASS {name} ({:.1}s)",
                started.elapsed().as_secs_f32()
            ),
            Err(error) => {
                eprintln!(
                    "FAIL {name} ({:.1}s): {error}",
                    started.elapsed().as_secs_f32()
                );
                failures.push((name, error));
            }
        }
    }
    if !failures.is_empty() {
        panic!("end-to-end failures: {failures:#?}");
    }
}

fn scenario_model_switch_during_turn() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let role = request.last_role();
        let text = request.last_text();
        if role == "user" && text.contains("E2E_SWITCH_FIRST") {
            return MockReply::ToolCalls {
                calls: vec![MockToolCall {
                    name: "bash".into(),
                    arguments: json!({"command": "sleep 2"}),
                }],
                text: None,
            };
        }
        if role == "tool" {
            return MockReply::Text("TOOL_CONTINUATION_DONE".into());
        }
        if role == "user" && text.contains("E2E_SWITCH_NEXT") {
            return MockReply::Text("NEXT_TURN_DONE".into());
        }
        MockReply::Text("FALLBACK_SWITCH".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let models = json!({
        "providers": {
            "mock": {
                "name": "mock",
                "baseUrl": format!("http://127.0.0.1:{}/v1", server.port()),
                "api": "openai-completions",
                "apiKey": "mock",
                "models": [
                    {"id": "mock-1", "name": "mock-1", "contextWindow": 128000, "maxTokens": 8192, "input": ["text"]},
                    {"id": "mock-2", "name": "mock-2", "contextWindow": 128000, "maxTokens": 8192, "input": ["text"]}
                ]
            }
        }
    });
    std::fs::write(env.agent_dir.join("models.json"), models.to_string()).unwrap();
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        latest_runtime_routes(updates, &session).is_some()
    }) {
        return Err("initial RuntimeInfo did not arrive".into());
    }
    let settled = updates
        .iter()
        .filter(|update| matches!(update, Update::Event { event: ApiEvent::TurnDone { .. }, .. }))
        .count();
    send_prompt(&bridge, &session, "E2E_SWITCH_FIRST");
    if !wait_updates(&bridge, &mut updates, Duration::from_secs(10), |_| {
        server.requests().iter().any(|r| r.last_text().contains("E2E_SWITCH_FIRST"))
    }) {
        return Err("first request never reached mock provider".into());
    }
    eprintln!("first request model: {:?}", server.requests()[0].body.get("model"));
    // Let the tool start, then switch while it is still running.
    std::thread::sleep(Duration::from_millis(300));
    bridge.send(Command::SetModel {
        session_id: session.clone(),
        model: "mock/mock-2".into(),
    });
    let switched = wait_updates(&bridge, &mut updates, Duration::from_secs(10), |updates| {
        updates.iter().rev().any(|u| matches!(u, Update::Event { event: ApiEvent::RuntimeInfo { model: Some(m), .. }, .. } if m == "mock/mock-2"))
    });
    if !switched {
        return Err(format!("RuntimeInfo never reported mock-2: {}", session_diagnostics(&updates, &session)));
    }
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |_| {
        server.requests().iter().any(|r| r.last_role() == "tool")
    }) {
        return Err("tool continuation request never reached mock provider".into());
    }
    let second = server.requests().into_iter().find(|r| r.last_role() == "tool").unwrap();
    let model = second.body.get("model").and_then(Value::as_str).unwrap_or("");
    eprintln!("tool continuation request model: {model}");
    if model != "mock-2" {
        return Err(format!("tool continuation used {model}, expected mock-2"));
    }
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        updates
            .iter()
            .filter(|update| matches!(update, Update::Event { event: ApiEvent::TurnDone { .. }, .. }))
            .count()
            > settled
    }) {
        return Err("switched turn did not settle".into());
    }
    // The user's next prompt after the switch must also reach the new model,
    // not just the continuation of the turn that was running during the switch.
    send_prompt(&bridge, &session, "E2E_SWITCH_NEXT");
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |_| {
        server.requests().iter().any(|r| r.last_text().contains("E2E_SWITCH_NEXT"))
    }) {
        return Err("next prompt never reached mock provider".into());
    }
    let next = server
        .requests()
        .into_iter()
        .find(|r| r.last_text().contains("E2E_SWITCH_NEXT"))
        .unwrap();
    let model = next.body.get("model").and_then(Value::as_str).unwrap_or("");
    eprintln!("next prompt request model: {model}");
    if model != "mock-2" {
        return Err(format!("next prompt used {model}, expected mock-2"));
    }
    Ok(())
}

fn scenario_model_switch_steer_during_turn() -> Result<(), String> {
    let behavior = |request: &MockRequest| -> MockReply {
        let text = request.last_text();
        if request.last_role() == "user" && text.contains("E2E_STEER_FIRST") {
            return MockReply::SlowText {
                chunks: vec![
                    "part-one ".into(),
                    "part-two ".into(),
                    "part-three ".into(),
                    "part-four ".into(),
                ],
                delay: Duration::from_millis(400),
            };
        }
        if request.last_role() == "user" && text.contains("E2E_STEER_SECOND") {
            return MockReply::Text("STEER_SECOND_DONE".into());
        }
        MockReply::Text("FALLBACK_STEER".into())
    };
    let server = MockServer::start(behavior);
    let env = scenario_env(server.port(), false, false);
    let models = json!({
        "providers": {
            "mock": {
                "name": "mock",
                "baseUrl": format!("http://127.0.0.1:{}/v1", server.port()),
                "api": "openai-completions",
                "apiKey": "mock",
                "models": [
                    {"id": "mock-1", "name": "mock-1", "contextWindow": 128000, "maxTokens": 8192, "input": ["text"]},
                    {"id": "mock-2", "name": "mock-2", "contextWindow": 128000, "maxTokens": 8192, "input": ["text"]}
                ]
            }
        }
    });
    std::fs::write(env.agent_dir.join("models.json"), models.to_string()).unwrap();
    let bridge = spawn_bridge();
    let mut updates = Vec::new();
    let session = create_parent_session(&bridge, &env.workdir, &mut updates);
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |updates| {
        latest_runtime_routes(updates, &session).is_some()
    }) {
        return Err("initial RuntimeInfo did not arrive".into());
    }
    send_prompt(&bridge, &session, "E2E_STEER_FIRST");
    if !wait_updates(&bridge, &mut updates, Duration::from_secs(10), |_| {
        server.requests().iter().any(|r| r.last_text().contains("E2E_STEER_FIRST"))
    }) {
        return Err("first slow request never reached mock provider".into());
    }
    std::thread::sleep(Duration::from_millis(200));
    bridge.send(Command::SetModel {
        session_id: session.clone(),
        model: "mock/mock-2".into(),
    });
    let switched = wait_updates(&bridge, &mut updates, Duration::from_secs(10), |updates| {
        updates.iter().rev().any(|u| matches!(u, Update::Event { event: ApiEvent::RuntimeInfo { model: Some(m), .. }, .. } if m == "mock/mock-2"))
    });
    if !switched {
        return Err(format!("RuntimeInfo never reported mock-2: {}", session_diagnostics(&updates, &session)));
    }
    send_prompt(&bridge, &session, "E2E_STEER_SECOND");
    if !wait_updates(&bridge, &mut updates, E2E_TIMEOUT, |_| {
        server.requests().iter().any(|r| r.last_text().contains("E2E_STEER_SECOND"))
    }) {
        return Err("steer prompt never reached mock provider".into());
    }
    let steer = server
        .requests()
        .into_iter()
        .find(|r| r.last_text().contains("E2E_STEER_SECOND"))
        .unwrap();
    let model = steer.body.get("model").and_then(Value::as_str).unwrap_or("");
    eprintln!("steer request model: {model}");
    if model != "mock-2" {
        return Err(format!("steer prompt used {model}, expected mock-2"));
    }
    Ok(())
}


#[test]
#[ignore = "requires a local pi install; spawns real pi against a local mock provider"]
fn live_model_switch_during_turn_e2e() {
    if let Err(error) = scenario_model_switch_during_turn() {
        panic!("model switch e2e failed: {error}");
    }
    if let Err(error) = scenario_model_switch_steer_during_turn() {
        panic!("model switch steer e2e failed: {error}");
    }
}
