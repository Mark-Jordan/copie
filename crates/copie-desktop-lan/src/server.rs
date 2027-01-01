//! The gateway: pairing, HTTP routes, and the WebSocket proxy.
//!
//! One thread accepts connections and each connection gets a short thread of
//! its own. There is no async runtime and no shared session state: a WebSocket
//! is a socket pair piped into one private harness API connection, which is
//! what the desktop bridge already does for every panel.

use crate::daemon::Daemon;
use crate::http::{self, Head};
use crate::{Device, PairCode, ws};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// T9 spelling of COPIE: unassigned by IANA, outside every common service
/// block, and unlikely to collide with a development server.
pub const DEFAULT_PORT: u16 = 26743;
pub const MIN_PORT: u16 = 1024;
pub const MAX_PORT: u16 = 65535;

const MAX_CLIENTS: usize = 8;
const PAIR_BODY_LIMIT: usize = 4 * 1024;
const SESSION_CACHE: Duration = Duration::from_secs(5);
const AUTH_FAILURE_WINDOW: Duration = Duration::from_secs(60);
const AUTH_FAILURE_LIMIT: usize = 20;

/// A stored port always lands in the range the listener can actually use.
pub fn normalize_port(port: u16) -> u16 {
    match port {
        0 => DEFAULT_PORT,
        MIN_PORT..=MAX_PORT => port,
        _ => DEFAULT_PORT,
    }
}

/// Where a phone should point its browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub url: String,
}

/// Work the gateway asks the desktop to perform on its own thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiRequest {
    RemoveSessions(Vec<String>),
    RestoreSessions(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub port: u16,
    pub endpoints: Vec<Endpoint>,
    pub pairing_code: String,
    pub pairing_ttl_secs: u64,
    pub clients: usize,
    pub devices: Vec<Device>,
    pub last_error: Option<String>,
}

impl Status {
    /// The address a phone opens, pairing code included in the fragment.
    ///
    /// A fragment never reaches the server, so the code cannot land in a log
    /// or a `Referer` header on its way to the page that consumes it.
    pub fn pairing_url(&self) -> Option<String> {
        self.endpoints
            .first()
            .map(|endpoint| format!("{}#pair={}", endpoint.url, self.pairing_code))
    }
}

pub struct Server {
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Bind `port` on every interface and start accepting.
    pub fn start(port: u16, desktop: Arc<dyn crate::Desktop>) -> std::io::Result<Self> {
        Self::start_on(normalize_port(port), desktop, Daemon::local())
    }

    /// Binding is separate so tests can stand in a loopback runtime.
    pub(crate) fn start_on(
        port: u16,
        desktop: Arc<dyn crate::Desktop>,
        daemon: Daemon,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let inner = Arc::new(Inner::new(port, desktop, daemon));
        let worker = Arc::clone(&inner);
        let thread = thread::Builder::new()
            .name("copie-lan".into())
            .spawn(move || accept_loop(worker, listener))?;
        Ok(Self {
            inner,
            thread: Some(thread),
        })
    }

    /// The port actually bound, which is the configured one except in tests.
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn status(&self) -> Status {
        self.inner.status()
    }

    /// Invalidate the current pairing code and mint a new one.
    pub fn refresh_code(&self) {
        *self
            .inner
            .pairing
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = PairCode::generate();
    }

    /// Revoke one device. Its token stops working immediately.
    pub fn revoke(&self, device_id: &str) {
        self.inner.revoke(device_id);
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn accept_loop(inner: Arc<Inner>, listener: TcpListener) {
    while !inner.shutdown.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if inner.clients.load(Ordering::Relaxed) >= MAX_CLIENTS {
                    let mut stream = stream;
                    let _ = http::respond(
                        &mut stream,
                        503,
                        "text/plain",
                        b"Too many connected devices",
                        &[],
                    );
                    continue;
                }
                let worker = Arc::clone(&inner);
                let _ = thread::Builder::new()
                    .name("copie-lan-conn".into())
                    .spawn(move || worker.handle(stream));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                inner.set_error(format!("Could not accept a connection: {error}"));
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

struct Inner {
    port: u16,
    desktop: Arc<dyn crate::Desktop>,
    daemon: Daemon,
    pairing: Mutex<PairCode>,
    devices: Mutex<Vec<Device>>,
    sessions: Mutex<Option<(Instant, Vec<Value>)>>,
    /// Working directory to `(project key, project label)`.
    projects: Mutex<HashMap<String, (String, String)>>,
    failures: Mutex<HashMap<IpAddr, (Instant, usize)>>,
    clients: AtomicUsize,
    shutdown: AtomicBool,
    error: Mutex<String>,
}

impl Inner {
    fn new(port: u16, desktop: Arc<dyn crate::Desktop>, daemon: Daemon) -> Self {
        let devices = desktop.devices();
        Self {
            port,
            desktop,
            daemon,
            pairing: Mutex::new(PairCode::generate()),
            devices: Mutex::new(devices),
            sessions: Mutex::new(None),
            projects: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            clients: AtomicUsize::new(0),
            shutdown: AtomicBool::new(false),
            error: Mutex::new(String::new()),
        }
    }

    fn status(&self) -> Status {
        let pairing = self.pairing.lock().unwrap_or_else(|e| e.into_inner());
        Status {
            port: self.port,
            endpoints: endpoints(self.port),
            pairing_code: pairing.code().to_string(),
            pairing_ttl_secs: pairing.ttl_secs(),
            clients: self.clients.load(Ordering::Relaxed),
            devices: self.devices.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            last_error: {
                let error = self.error.lock().unwrap_or_else(|e| e.into_inner());
                (!error.is_empty()).then(|| error.clone())
            },
        }
    }

    fn set_error(&self, message: impl Into<String>) {
        let mut error = self.error.lock().unwrap_or_else(|e| e.into_inner());
        *error = message.into();
    }

    fn revoke(&self, device_id: &str) {
        let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        devices.retain(|device| device.id != device_id);
        let snapshot = devices.clone();
        drop(devices);
        self.desktop.save_devices(snapshot);
    }

    fn handle(&self, mut stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let peer = stream.peer_addr().ok();
        if let Some(peer) = peer
            && !is_local_network(peer.ip())
        {
            let _ = http::respond(&mut stream, 403, "text/plain", b"LAN access only", &[]);
            return;
        }
        let head = match http::read_head(&mut stream) {
            Ok(Some(head)) => head,
            Ok(None) => return,
            Err(error) => {
                let _ = http::json_error(&mut stream, 400, &error.to_string());
                return;
            }
        };
        if head.path == "/ws" {
            self.serve_websocket(stream, head, peer.map(|peer| peer.ip()));
            return;
        }
        self.serve_http(&mut stream, head, peer.map(|peer| peer.ip()));
    }

    fn serve_http(&self, stream: &mut TcpStream, head: Head, peer: Option<IpAddr>) {
        match (head.method.as_str(), head.path.as_str()) {
            ("GET", "/") => {
                serve_asset(stream, crate::assets::INDEX, "text/html; charset=utf-8")
            }
            ("GET", "/app.js") => serve_asset(
                stream,
                crate::assets::APP_JS,
                "text/javascript; charset=utf-8",
            ),
            ("GET", "/app.css") => {
                serve_asset(stream, crate::assets::APP_CSS, "text/css; charset=utf-8")
            }
            ("GET", "/manifest.webmanifest") => serve_asset(
                stream,
                crate::assets::MANIFEST,
                "application/manifest+json",
            ),
            ("GET", "/icon.svg") => {
                serve_asset(stream, crate::assets::ICON_SVG, "image/svg+xml")
            }
            ("GET", "/health") => {
                let _ = http::respond(stream, 200, "text/plain", b"ok", &[]);
            }
            ("POST", "/pair") => self.pair(stream, &head, peer),
            ("GET", "/api/sidebar") => {
                if let Err(status) = self.authenticate(&head) {
                    let _ = http::json_error(stream, status, "Pair this device first");
                    return;
                }
                match self.sidebar() {
                    Ok(body) => {
                        let _ = http::respond_json(stream, 200, &body);
                    }
                    Err(error) => {
                        let _ = http::json_error(stream, 503, &error);
                    }
                }
            }
            ("GET", "/api/files") => self.files(stream, &head),
            ("GET", "/api/file") => self.file(stream, &head),
            ("GET", "/api/image") => self.image(stream, &head),            ("POST", "/api/session/remove") => self.change_sessions(stream, &head, true),
            ("POST", "/api/session/restore") => self.change_sessions(stream, &head, false),
            _ => {
                let _ = http::json_error(stream, 404, "Not found");
            }
        }
    }

    // --- Pairing and authentication ---------------------------------------

    fn authenticate(&self, head: &Head) -> Result<usize, u16> {
        let Some(token) = head
            .header("authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
        else {
            return Err(401);
        };
        self.authenticate_token(token.trim())
    }

    /// Browsers cannot attach an Authorization header to an `<img>` request,
    /// so image URLs carry the device token in their query string instead.
    fn authenticate_image(&self, head: &Head) -> Result<usize, u16> {
        if let Ok(index) = self.authenticate(head) {
            return Ok(index);
        }
        match head.query_param("t") {
            Some(token) => self.authenticate_token(&token),
            None => Err(401),
        }
    }

    fn authenticate_token(&self, token: &str) -> Result<usize, u16> {
        let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        match crate::verify_token(&devices, token) {
            Some(index) => {
                devices[index].last_seen_ms = crate::now_ms();
                Ok(index)
            }
            None => Err(401),
        }
    }

    fn pair(&self, stream: &mut TcpStream, head: &Head, peer: Option<IpAddr>) {
        if peer.is_some_and(|ip| self.rate_limited(ip)) {
            let _ = http::json_error(stream, 429, "Too many attempts. Try again in a minute.");
            return;
        }
        let body = match http::read_body(stream, head, PAIR_BODY_LIMIT) {
            Ok(body) => body,
            Err(error) => {
                let _ = http::json_error(stream, 400, &error.to_string());
                return;
            }
        };
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => {
                let _ = http::json_error(stream, 400, "Invalid pairing request");
                return;
            }
        };
        let code = value["code"].as_str().unwrap_or_default();
        let name = value["name"].as_str().unwrap_or_default();
        let matches = self
            .pairing
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .matches(code);
        if !matches {
            if let Some(ip) = peer {
                self.record_failure(ip);
            }
            let _ = http::json_error(
                stream,
                403,
                "That pairing code is not valid or has expired",
            );
            return;
        }
        let (device, token) = match crate::new_device(name) {
            Ok(pair) => pair,
            Err(error) => {
                let _ = http::json_error(stream, 500, &error.to_string());
                return;
            }
        };
        let saved = {
            let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
            devices.push(device.clone());
            devices.clone()
        };
        self.desktop.save_devices(saved);
        // A pairing code is single use: the QR image someone photographed in a
        // cafe has to stop working as soon as it has been used.
        *self
            .pairing
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = PairCode::generate();
        if let Some(ip) = peer {
            self.failures
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&ip);
        }
        let _ = http::respond_json(
            stream,
            200,
            &json!({"token": token, "device": device}),
        );
    }

    fn rate_limited(&self, ip: IpAddr) -> bool {
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        match failures.get(&ip) {
            Some((at, count)) if at.elapsed() < AUTH_FAILURE_WINDOW => {
                *count >= AUTH_FAILURE_LIMIT
            }
            Some(_) => {
                failures.remove(&ip);
                false
            }
            None => false,
        }
    }

    fn record_failure(&self, ip: IpAddr) {
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let entry = failures.entry(ip).or_insert((Instant::now(), 0));
        if entry.0.elapsed() >= AUTH_FAILURE_WINDOW {
            *entry = (Instant::now(), 0);
        }
        entry.1 += 1;
    }

    // --- Sidebar and sandbox ---------------------------------------------

    fn sessions(&self) -> Result<Vec<Value>, String> {
        {
            let cache = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, list)) = cache.as_ref()
                && at.elapsed() < SESSION_CACHE
            {
                return Ok(list.clone());
            }
        }
        let list = self.daemon.list_sessions()?;
        *self.sessions.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((Instant::now(), list.clone()));
        Ok(list)
    }

    fn working_dir(&self, session_id: &str) -> Option<String> {
        self.sessions().ok()?.into_iter().find_map(|session| {
            (session["session_id"].as_str() == Some(session_id))
                .then(|| session["working_dir"].as_str().unwrap_or_default().to_string())
        })
    }

    /// One project per Git repository, falling back to the working directory,
    /// exactly like the desktop sidebar groups sessions.
    fn project(&self, directory: &str) -> (String, String) {
        if directory.trim().is_empty() {
            return (String::new(), "Other".to_string());
        }
        if let Some(cached) = self
            .projects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(directory)
        {
            return cached.clone();
        }
        let root = git_root(Path::new(directory)).unwrap_or_else(|| PathBuf::from(directory));
        let label = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| directory.to_string());
        let key = root.to_string_lossy().into_owned();
        self.projects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(directory.to_string(), (key.clone(), label.clone()));
        (key, label)
    }

    fn sidebar(&self) -> Result<Value, String> {
        let hidden = self.desktop.hidden();
        let sessions = self.sessions()?;
        let mut projects: Vec<Value> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for session in sessions {
            let Some(id) = session["session_id"].as_str() else {
                continue;
            };
            if hidden.sessions.iter().any(|hidden| hidden == id) {
                continue;
            }
            let directory = session["working_dir"].as_str().unwrap_or_default();
            let (key, label) = self.project(directory);
            if !key.is_empty() && hidden.projects.contains(&key) {
                continue;
            }
            let title = session["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("Untitled");
            let row = json!({
                "session_id": id,
                "title": title,
                "status": session["status"].as_str().unwrap_or("idle"),
                "working_dir": directory,
                "updated_at_ms": session["updated_at_ms"],
                "saved": session["saved"].as_bool().unwrap_or(false),
                "user_connected": session["user_connected"].as_bool().unwrap_or(false),
            });
            let position = match index.get(&key) {
                Some(position) => *position,
                None => {
                    projects.push(json!({
                        "key": key,
                        "label": if key.is_empty() { "Other".to_string() } else { label },
                        "location": if key.is_empty() { Value::Null } else { json!(key) },
                        "sessions": Vec::<Value>::new(),
                    }));
                    let position = projects.len() - 1;
                    index.insert(key.clone(), position);
                    position
                }
            };
            if let Some(rows) = projects[position]["sessions"].as_array_mut() {
                rows.push(row);
            }
        }
        Ok(json!({ "projects": projects }))
    }

    fn session_root(&self, head: &Head) -> Result<(String, PathBuf), (u16, String)> {
        let session_id = head.query_param("session").unwrap_or_default();
        let directory = self
            .working_dir(&session_id)
            .ok_or((404, "Unknown session".to_string()))?;
        if directory.trim().is_empty() {
            return Err((404, "This session has no working folder".to_string()));
        }
        let root = crate::sandbox::canonical_root(&directory)
            .map_err(|error| (error.status(), error.message().to_string()))?;
        Ok((directory, root))
    }

    fn files(&self, stream: &mut TcpStream, head: &Head) {
        if let Err(status) = self.authenticate(head) {
            let _ = http::json_error(stream, status, "Pair this device first");
            return;
        }
        let (directory, root) = match self.session_root(head) {
            Ok(root) => root,
            Err((status, message)) => {
                let _ = http::json_error(stream, status, &message);
                return;
            }
        };
        let path = head.query_param("path").unwrap_or_default();
        match crate::sandbox::list(&root, &path) {
            Ok(entries) => {
                let _ = http::respond_json(
                    stream,
                    200,
                    &json!({ "root": directory, "path": path, "entries": entries }),
                );
            }
            Err(error) => {
                let _ = http::json_error(stream, error.status(), error.message());
            }
        }
    }

    fn file(&self, stream: &mut TcpStream, head: &Head) {
        if let Err(status) = self.authenticate(head) {
            let _ = http::json_error(stream, status, "Pair this device first");
            return;
        }
        let (_, root) = match self.session_root(head) {
            Ok(root) => root,
            Err((status, message)) => {
                let _ = http::json_error(stream, status, &message);
                return;
            }
        };
        let path = head.query_param("path").unwrap_or_default();
        match crate::sandbox::read_text(&root, &path, crate::sandbox::MAX_TEXT_BYTES) {
            Ok((text, truncated)) => {
                let _ = http::respond_json(
                    stream,
                    200,
                    &json!({ "path": path, "text": text, "truncated": truncated }),
                );
            }
            Err(error) => {
                let _ = http::json_error(stream, error.status(), error.message());
            }
        }
    }

    fn image(&self, stream: &mut TcpStream, head: &Head) {
        if let Err(status) = self.authenticate_image(head) {
            let _ = http::json_error(stream, status, "Pair this device first");
            return;
        }
        let (_, root) = match self.session_root(head) {
            Ok(root) => root,
            Err((status, message)) => {
                let _ = http::json_error(stream, status, &message);
                return;
            }
        };
        let path = head.query_param("path").unwrap_or_default();
        match crate::sandbox::read_image(&root, &path) {
            Ok((bytes, mime)) => {
                let extra: &[(&str, &str)] = if mime == "image/svg+xml" {
                    &[("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'")]
                } else {
                    &[]
                };
                let _ = http::respond(stream, 200, mime, &bytes, extra);
            }
            Err(error) => {
                let _ = http::json_error(stream, error.status(), error.message());
            }
        }
    }

    fn change_sessions(&self, stream: &mut TcpStream, head: &Head, remove: bool) {
        if let Err(status) = self.authenticate(head) {
            let _ = http::json_error(stream, status, "Pair this device first");
            return;
        }
        let body = match http::read_body(stream, head, PAIR_BODY_LIMIT) {
            Ok(body) => body,
            Err(error) => {
                let _ = http::json_error(stream, 400, &error.to_string());
                return;
            }
        };
        let Ok(value) = serde_json::from_slice::<Value>(&body) else {
            let _ = http::json_error(stream, 400, "Invalid request");
            return;
        };
        let ids: Vec<String> = value["ids"]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(str::to_string))
                    .filter(|id| !id.is_empty() && !id.contains("://"))
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            let _ = http::json_error(stream, 400, "No sessions selected");
            return;
        }
        self.desktop.request(if remove {
            UiRequest::RemoveSessions(ids.clone())
        } else {
            UiRequest::RestoreSessions(ids.clone())
        });
        let _ = http::respond_json(stream, 200, &json!({ "ok": true, "ids": ids }));
    }

    // --- WebSocket proxy --------------------------------------------------

    fn serve_websocket(&self, mut stream: TcpStream, head: Head, peer: Option<IpAddr>) {
        let Some(token) = head.query_param("t") else {
            let _ = http::json_error(&mut stream, 401, "Pair this device first");
            return;
        };
        let device = {
            let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
            match crate::verify_token(&devices, &token) {
                Some(index) => {
                    devices[index].last_seen_ms = crate::now_ms();
                    devices[index].clone()
                }
                None => {
                    if let Some(ip) = peer {
                        self.record_failure(ip);
                    }
                    let _ = http::json_error(&mut stream, 401, "Pair this device first");
                    return;
                }
            }
        };
        let Some(key) = head.header("sec-websocket-key") else {
            let _ = http::json_error(&mut stream, 400, "Missing Sec-WebSocket-Key");
            return;
        };
        if !head.tokens("upgrade").iter().any(|token| token == "websocket") {
            let _ = http::json_error(&mut stream, 400, "Expected a WebSocket upgrade");
            return;
        }
        let mut response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n",
            ws::accept_key(key)
        );
        if let Some(protocol) = head.tokens("sec-websocket-protocol").first() {
            response.push_str(&format!("Sec-WebSocket-Protocol: {protocol}\r\n"));
        }
        response.push_str("\r\n");
        if stream.write_all(response.as_bytes()).is_err() {
            return;
        }

        let connection = match self.daemon.connect_raw() {
            Ok(connection) => connection,
            Err(error) => {
                self.set_error(format!("Local runtime unavailable: {error}"));
                let frame = ws::text_frame(
                    &json!({"v":1,"ev":"error","code":"unavailable","message":"The local runtime is not running"})
                        .to_string(),
                );
                let _ = stream.write_all(&frame);
                let _ = stream.write_all(&ws::close_frame());
                return;
            }
        };
        // The proxy never waits on a read here; its own threads block instead.
        connection.set_deadline(None);
        let daemon_writer_half = match connection.duplicate() {
            Ok(half) => half,
            Err(_) => return,
        };
        let mut daemon_writer = connection;
        let (tx, rx) = channel::<String>();
        let reader = thread::Builder::new()
            .name("copie-lan-daemon".into())
            .spawn(move || {
                let mut reader = BufReader::new(daemon_writer_half);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            let line = line.trim_end_matches(['\r', '\n']).to_string();
                            if line.is_empty() {
                                continue;
                            }
                            if tx.send(line).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        self.clients.fetch_add(1, Ordering::Relaxed);
        let mut decoder = ws::Decoder::new();
        if decoder.push(&head.leftover).is_err() {
            self.clients.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        let client_name = format!(
            "copie-lan/{}/{}",
            env!("CARGO_PKG_VERSION"),
            crate::auth::device_name(&device.name)
        );
        let mut hello_seen = false;
        let mut chunk = [0u8; 32 * 1024];
        'session: loop {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            loop {
                match rx.try_recv() {
                    Ok(line) => {
                        if stream.write_all(&ws::text_frame(&line)).is_err() {
                            break 'session;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break 'session,
                }
            }
            match std::io::Read::read(&mut stream, &mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if decoder.push(&chunk[..read]).is_err() {
                        break;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
            loop {
                let frame = match decoder.next() {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(_) => {
                        let _ = stream.write_all(&ws::close_frame());
                        break 'session;
                    }
                };
                match frame {
                    ws::Frame::Text(text) => {
                        match forward(&text, &client_name, &mut hello_seen) {
                            Ok(value) => {
                                let mut line = value.to_string();
                                line.push('\n');
                                if daemon_writer.write_all(line.as_bytes()).is_err()
                                    || daemon_writer.flush().is_err()
                                {
                                    break 'session;
                                }
                            }
                            Err(message) => {
                                let id = serde_json::from_str::<Value>(&text)
                                    .ok()
                                    .and_then(|value| value.get("id").cloned())
                                    .unwrap_or(Value::Null);
                                let error = json!({
                                    "v": 1,
                                    "reply_to": id,
                                    "ev": "error",
                                    "code": "unsupported",
                                    "message": message,
                                });
                                if stream.write_all(&ws::text_frame(&error.to_string())).is_err() {
                                    break 'session;
                                }
                            }
                        }
                    }
                    ws::Frame::Ping(payload) => {
                        if stream.write_all(&ws::pong_frame(&payload)).is_err() {
                            break;
                        }
                    }
                    ws::Frame::Pong(_) => {}
                    ws::Frame::Close => {
                        let _ = stream.write_all(&ws::close_frame());
                        break;
                    }
                }
            }
        }
        self.clients.fetch_sub(1, Ordering::Relaxed);
        let _ = stream.shutdown(std::net::Shutdown::Both);
        // Closing the shared pipe is what ends the daemon reader thread; a
        // silent runtime would otherwise leave it parked on a read forever.
        daemon_writer.close();
        drop(daemon_writer);
        if let Ok(reader) = reader {
            let _ = reader.join();
        }
    }
}

/// Validate one browser frame and rewrite the handshake identity.
fn forward(text: &str, client_name: &str, hello_seen: &mut bool) -> Result<Value, String> {
    let mut frame: Value =
        serde_json::from_str(text).map_err(|_| "That request was not valid JSON".to_string())?;
    if !frame.is_object() {
        return Err("That request was not a JSON object".to_string());
    }
    let request = frame["req"].as_str().unwrap_or_default().to_string();
    if !*hello_seen {
        if request != "hello" {
            return Err("The first request must be hello".to_string());
        }
        *hello_seen = true;
    } else if request == "hello" {
        return Err("Already connected".to_string());
    }
    if !crate::request_allowed(&request) {
        return Err(format!("This device may not use {request}"));
    }
    if request == "hello" {
        frame["client"] = json!(client_name);
        // A browser has no inline renderer and cannot answer desktop dialogs.
        frame["supports_user_response"] = json!(false);
        frame["supports_inline_html"] = json!(false);
    }
    Ok(frame)
}

fn serve_asset(stream: &mut TcpStream, body: &'static str, content_type: &str) {
    let _ = http::respond(stream, 200, content_type, body.as_bytes(), &[]);
}

/// The nearest ancestor containing `.git`, without running a process per row.
fn git_root(directory: &Path) -> Option<PathBuf> {
    let mut current = Some(directory);
    while let Some(path) = current {
        if path.join(".git").exists() {
            return PathBuf::from(path).canonicalize().ok().or(Some(path.to_path_buf()));
        }
        current = path.parent();
    }
    None
}

/// Only the local network may reach a gateway that can run commands here.
pub(crate) fn is_local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            address.is_loopback() || address.is_private() || address.is_link_local()
        }
        IpAddr::V6(address) => {
            if let Some(mapped) = address.to_ipv4_mapped() {
                return is_local_network(IpAddr::V4(mapped));
            }
            let segments = address.segments();
            address.is_loopback()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Where a phone should point its browser, primary interface first.
pub fn endpoints(port: u16) -> Vec<Endpoint> {
    let mut hosts = Vec::new();
    if let Ok(explicit) = std::env::var("COPIE_LAN_HOST") {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            hosts.push(explicit.to_string());
        }
    }
    if let Some(primary) = primary_address() {
        let primary = primary.to_string();
        if !hosts.contains(&primary) {
            hosts.push(primary);
        }
    }
    hosts
        .into_iter()
        .map(|host| Endpoint {
            url: format!("http://{host}:{port}/"),
            host,
            port,
        })
        .collect()
}

/// The address of the interface holding the default route.
///
/// `UdpSocket::connect` only selects a route; it sends no packet, and the
/// address it reports is the one this machine reaches the LAN with.
pub fn primary_address() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_loopback() && !address.is_unspecified()).then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pairing_url_carries_the_code_in_its_fragment() {
        let status = Status {
            port: 26743,
            endpoints: vec![Endpoint {
                host: "192.168.1.23".into(),
                port: 26743,
                url: "http://192.168.1.23:26743/".into(),
            }],
            pairing_code: "K7M2Q9".into(),
            ..Status::default()
        };
        assert_eq!(
            status.pairing_url().as_deref(),
            Some("http://192.168.1.23:26743/#pair=K7M2Q9")
        );
        assert_eq!(Status::default().pairing_url(), None);
    }

    #[test]
    fn ports_outside_the_listener_range_fall_back_to_the_default() {
        assert_eq!(normalize_port(0), DEFAULT_PORT);
        assert_eq!(normalize_port(80), DEFAULT_PORT);
        assert_eq!(normalize_port(MIN_PORT), MIN_PORT);
        assert_eq!(normalize_port(26743), 26743);
        assert_eq!(normalize_port(MAX_PORT), MAX_PORT);
    }

    #[test]
    fn only_private_addresses_may_connect() {
        for allowed in ["127.0.0.1", "192.168.1.4", "10.0.0.9", "172.16.5.5", "169.254.1.1"] {
            assert!(is_local_network(allowed.parse().unwrap()), "{allowed}");
        }
        for refused in ["8.8.8.8", "1.1.1.1", "172.32.0.1"] {
            assert!(!is_local_network(refused.parse().unwrap()), "{refused}");
        }
        assert!(is_local_network("::1".parse().unwrap()));
        assert!(!is_local_network("2001:4860:4860::8888".parse().unwrap()));
    }

    #[test]
    fn a_websocket_must_handshake_before_sending_requests() {
        let mut seen = false;
        assert!(forward("{\"v\":1,\"id\":1,\"req\":\"list_sessions\"}", "c", &mut seen).is_err());
        let hello = forward(
            "{\"v\":1,\"id\":1,\"req\":\"hello\",\"min_version\":1,\"max_version\":1,\"client\":\"x\"}",
            "copie-lan/1/Phone",
            &mut seen,
        )
        .unwrap();
        assert_eq!(hello["client"], "copie-lan/1/Phone");
        assert!(seen);
        assert!(forward("{\"v\":1,\"id\":2,\"req\":\"hello\"}", "c", &mut seen).is_err());
    }

    #[test]
    fn forbidden_requests_never_reach_the_runtime() {
        let mut seen = true;
        let error = forward(
            "{\"v\":1,\"id\":9,\"req\":\"read_file\",\"path\":\"/etc/passwd\"}",
            "c",
            &mut seen,
        )
        .unwrap_err();
        assert!(error.contains("read_file"), "{error}");
    }

#[cfg(test)]
mod gateway_tests {
    use super::*;
    use crate::daemon::Stream as DaemonStream;
    use crate::{Desktop, HiddenRows};
    use std::io::Read;

    #[derive(Default)]
    struct TestDesktop {
        devices: Mutex<Vec<Device>>,
        requests: Mutex<Vec<UiRequest>>,
        hidden: Mutex<HiddenRows>,
    }

    impl Desktop for TestDesktop {
        fn hidden(&self) -> HiddenRows {
            self.hidden.lock().unwrap().clone()
        }

        fn devices(&self) -> Vec<Device> {
            self.devices.lock().unwrap().clone()
        }

        fn save_devices(&self, devices: Vec<Device>) {
            *self.devices.lock().unwrap() = devices;
        }

        fn request(&self, request: UiRequest) {
            self.requests.lock().unwrap().push(request);
        }
    }

    /// A loopback runtime that answers hello, lists `sessions`, and echoes
    /// every other request.
    fn fake_runtime(sessions: Value) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                let _ = tx.send(line.clone());
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let (event, event_name) = match frame["req"].as_str() {
                    Some("hello") => (json!({}), "hello_ok"),
                    Some("list_sessions") => (
                        json!({ "sessions": sessions.clone() }),
                        "sessions",
                    ),
                    _ => (json!({}), "pong"),
                };
                let mut reply = json!({
                    "v": 1,
                    "reply_to": frame["id"],
                    "ev": event_name,
                });
                if let (Some(object), Some(extra)) = (reply.as_object_mut(), event.as_object()) {
                    object.extend(extra.clone());
                }
                if frame["req"] == "hello" {
                    reply["version"] = json!(1);
                    reply["server"] = json!("fake");
                }
                let _ = writer.write_all(format!("{reply}\n").as_bytes());
                let _ = writer.flush();
            }
        });
        (address, rx)
    }

    fn http_request(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        // Image responses are binary, so the reply is decoded leniently.
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        String::from_utf8_lossy(&response).into_owned()
    }

    fn pair(port: u16, code: &str) -> String {
        let body = json!({"code": code, "name": "Test phone"}).to_string();
        http_request(
            port,
            &format!(
                "POST /pair HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            ),
        )
    }

    fn body_of(response: &str) -> Value {
        serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap_or("{}")).unwrap()
    }

    fn client_text(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let mut frame = vec![0x81];
        match payload.len() {
            len if len < 126 => frame.push(0x80 | len as u8),
            len if len <= usize::from(u16::MAX) => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(len as u16).to_be_bytes());
            }
            len => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(len as u64).to_be_bytes());
            }
        }
        let mask = [0x11u8, 0x22, 0x33, 0x44];
        frame.extend_from_slice(&mask);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        frame
    }

    fn read_server_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let mut header = [0u8; 2];
        stream.read_exact(&mut header).ok()?;
        let opcode = header[0] & 0x0f;
        let mut length = u64::from(header[1] & 0x7f);
        if length == 126 {
            let mut extended = [0u8; 2];
            stream.read_exact(&mut extended).ok()?;
            length = u64::from(u16::from_be_bytes(extended));
        } else if length == 127 {
            let mut extended = [0u8; 8];
            stream.read_exact(&mut extended).ok()?;
            length = u64::from_be_bytes(extended);
        }
        let mut payload = vec![0u8; usize::try_from(length).ok()?];
        stream.read_exact(&mut payload).ok()?;
        Some((opcode, payload))
    }

    fn wait_for_text(stream: &mut TcpStream, needle: &str) -> String {
        for _ in 0..20 {
            let Some((opcode, payload)) = read_server_frame(stream) else {
                panic!("the gateway closed before {needle}");
            };
            if opcode != 0x1 {
                continue;
            }
            let text = String::from_utf8(payload).unwrap();
            if text.contains(needle) {
                return text;
            }
        }
        panic!("never saw {needle}");
    }

    fn connect_websocket(port: u16, token: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let request = format!(
            "GET /ws?t={token} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        assert!(
            String::from_utf8(head).unwrap().starts_with("HTTP/1.1 101"),
            "the upgrade was refused"
        );
        stream
    }

    #[test]
    fn a_paired_browser_streams_through_the_gateway_and_cannot_read_files() {
        let (daemon_address, seen) = fake_runtime(json!([]));
        let desktop = Arc::new(TestDesktop::default());
        let connector = {
            let address = daemon_address.clone();
            Arc::new(move || {
                Ok(Box::new(TcpStream::connect(&address)?) as Box<dyn DaemonStream>)
            })
        };
        let server = Server::start_on(0, desktop.clone(), Daemon::with(connector)).unwrap();
        let port = server.port();

        let index = http_request(port, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(index.starts_with("HTTP/1.1 200 OK"), "{index}");
        assert!(index.contains("Pair this device"));
        assert!(
            http_request(port, "GET /api/sidebar HTTP/1.1\r\nHost: x\r\n\r\n")
                .starts_with("HTTP/1.1 401")
        );

        let code = server.status().pairing_code;
        let response = pair(port, &code);
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        let token = body_of(&response)["token"].as_str().unwrap().to_string();
        assert_eq!(desktop.devices().len(), 1);
        assert_eq!(desktop.devices()[0].name, "Test phone");

        // A photographed code must die after its first use.
        assert!(pair(port, &code).starts_with("HTTP/1.1 403"));

        let mut ws = connect_websocket(port, &token);
        ws.write_all(&client_text(
            r#"{"v":1,"id":1,"req":"hello","min_version":1,"max_version":1,"client":"test"}"#,
        ))
        .unwrap();
        assert!(wait_for_text(&mut ws, "hello_ok").contains("hello_ok"));

        ws.write_all(&client_text(
            r#"{"v":1,"id":2,"req":"list_sessions","include_archived":false}"#,
        ))
        .unwrap();
        assert!(wait_for_text(&mut ws, "\"ev\":\"sessions\"").contains("\"reply_to\":2"));

        // The runtime never sees a request the browser is not allowed to make.
        ws.write_all(&client_text(
            r#"{"v":1,"id":3,"req":"read_file","session_id":"s","path":"/etc/passwd"}"#,
        ))
        .unwrap();
        let refusal = wait_for_text(&mut ws, "read_file");
        assert!(refusal.contains("unsupported"), "{refusal}");

        let first = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(first.contains("copie-lan/"), "{first}");
        assert!(first.contains("Test phone"), "the device name is the client identity");
        assert_eq!(seen.try_recv().unwrap().contains("list_sessions"), true);
        assert!(seen.try_recv().is_err(), "read_file must never reach the runtime");

        drop(ws);
        drop(server);
        assert!(
            TcpStream::connect(("127.0.0.1", port)).is_err(),
            "stopping the gateway must release the port"
        );
    }

    /// The user-facing path: a paired browser lists sessions grouped like the
    /// desktop sidebar, opens a file and an image, and removes a row.
    #[test]
    fn a_paired_browser_lists_groups_and_previews_the_session_folder() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join("src")).unwrap();
        std::fs::create_dir_all(project.path().join(".git/objects")).unwrap();
        std::fs::write(project.path().join("notes.md"), "# notes\n").unwrap();
        std::fs::write(project.path().join("pixel.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let directory = project.path().to_string_lossy().into_owned();
        let sessions = json!([
            {
                "session_id": "s1",
                "title": "Alpha",
                "status": "idle",
                "working_dir": directory,
                "saved": true,
                "updated_at_ms": 1_700_000_000_000u64,
            },
            {
                "session_id": "s2",
                "title": "Beta",
                "status": "idle",
                "working_dir": directory,
            },
        ]);
        let (daemon_address, _seen) = fake_runtime(sessions);
        let desktop = Arc::new(TestDesktop::default());
        let connector = {
            let address = daemon_address.clone();
            Arc::new(move || {
                Ok(Box::new(TcpStream::connect(&address)?) as Box<dyn DaemonStream>)
            })
        };
        let server = Server::start_on(0, desktop.clone(), Daemon::with(connector)).unwrap();
        let port = server.port();
        let token = body_of(&pair(port, &server.status().pairing_code))["token"]
            .as_str()
            .unwrap()
            .to_string();

        let get = |target: &str| {
            http_request(
                port,
                &format!("GET {target} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n\r\n"),
            )
        };

        let sidebar = body_of(&get("/api/sidebar"));
        let projects = sidebar["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 1, "one git checkout is one project");
        let rows = projects[0]["sessions"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["title"], "Alpha");
        assert_eq!(rows[1]["title"], "Beta");

        // A row the desktop hid disappears from the phone's list too.
        *desktop.hidden.lock().unwrap() = HiddenRows {
            sessions: vec!["s2".into()],
            projects: Vec::new(),
        };
        let sidebar = body_of(&get("/api/sidebar"));
        assert_eq!(sidebar["projects"][0]["sessions"].as_array().unwrap().len(), 1);

        let files = body_of(&get("/api/files?session=s1"));
        let names: Vec<&str> = files["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"src"));
        assert!(names.contains(&"notes.md"));
        assert!(
            !names.contains(&".git"),
            "the repository internals are hidden"
        );
        assert_eq!(files["entries"][0]["dir"], true, "folders sort first");

        let text = body_of(&get("/api/file?session=s1&path=notes.md"));
        assert_eq!(text["text"], "# notes\n");
        assert_eq!(text["truncated"], false);

        let image = get("/api/image?session=s1&path=pixel.png");
        assert!(image.starts_with("HTTP/1.1 200"), "{image}");
        assert!(image.contains("Content-Type: image/png"));
        // The body is the file verbatim; compare through the same lenient
        // decoding the test helper used.
        let png = String::from_utf8_lossy(b"\x89PNG\r\n\x1a\n").into_owned();
        assert!(image.ends_with(png.as_str()));

        // The sandbox stops at the session folder.
        assert!(get("/api/files?session=s1&path=../").starts_with("HTTP/1.1 403"));
        assert!(
            get("/api/file?session=s1&path=../../secret").starts_with("HTTP/1.1 403")
        );
        assert!(get("/api/files?session=nope").starts_with("HTTP/1.1 404"));

        // Removing a row is the desktop's decision, made on the UI thread.
        let body = json!({"ids": ["s1"]}).to_string();
        let removed = http_request(
            port,
            &format!(
                "POST /api/session/remove HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(removed.starts_with("HTTP/1.1 200"), "{removed}");
        assert_eq!(
            desktop.requests.lock().unwrap().as_slice(),
            &[UiRequest::RemoveSessions(vec!["s1".into()])]
        );
    }

    #[test]
    fn an_unpaired_device_cannot_open_the_socket() {
        let (daemon_address, _seen) = fake_runtime(json!([]));
        let desktop = Arc::new(TestDesktop::default());
        let connector = {
            let address = daemon_address.clone();
            Arc::new(move || {
                Ok(Box::new(TcpStream::connect(&address)?) as Box<dyn DaemonStream>)
            })
        };
        let server = Server::start_on(0, desktop, Daemon::with(connector)).unwrap();
        let response = http_request(
            server.port(),
            "GET /ws?t=not-a-real-token HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        );
        assert!(response.starts_with("HTTP/1.1 401"), "{response}");
    }
}

    #[test]
    fn git_roots_are_found_without_running_git() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("repo/.git")).unwrap();
        std::fs::create_dir_all(directory.path().join("repo/src/deep")).unwrap();
        let root = git_root(&directory.path().join("repo/src/deep")).unwrap();
        assert_eq!(
            root,
            directory.path().join("repo").canonicalize().unwrap_or_else(|_| directory.path().join("repo"))
        );
        assert!(git_root(directory.path()).is_none());
    }
}
