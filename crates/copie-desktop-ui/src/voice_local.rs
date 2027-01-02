//! On-device speech-to-text for copie.
//!
//! copie has no Jcode account, so voice input runs entirely on this machine:
//! the open-source `sherpa-onnx` CLI plus one small model, both downloaded on
//! demand into `<state dir>/voice`. Voice input is off until the user enables
//! it in Settings.

use std::collections::{HashMap, VecDeque};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use jcode_voice::{NariEvent, VoiceError};

pub(crate) const ENGINE_VERSION: &str = "1.12.14";
const MODEL_BASE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models";

/// The upstream engine archive for this build's platform, named from
/// `ENGINE_VERSION` so a version bump cannot leave a stale asset behind.
fn engine_asset() -> Result<String, String> {
    let platform = if cfg!(target_os = "windows") {
        "win-x64-shared"
    } else if cfg!(target_os = "macos") {
        "osx-universal2-shared"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-aarch64-shared-cpu"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x64-shared"
    } else {
        return Err(crate::i18n::tr("Local voice input is not available on this platform").to_string());
    };
    Ok(format!("sherpa-onnx-v{ENGINE_VERSION}-{platform}.tar.bz2"))
}

/// Engine tools are `.exe` only on Windows.
fn engine_binary(name: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Streaming zipformer2 CTC model. Runs through the warm
    /// `sherpa-onnx-online-websocket-server` process so text streams live.
    StreamingCtc,
    /// Streaming zipformer transducer. Its encoder chunk decides how often new
    /// words can appear, so a short-chunk model feels much quicker to dictate
    /// into even when both kinds decode at the same speed on CPU.
    StreamingTransducer,
    Paraformer,
    SenseVoice,
    Whisper,
}

impl Kind {
    /// Streaming kinds keep a warm server alive and show text while speaking.
    fn streams(self) -> bool {
        matches!(self, Self::StreamingCtc | Self::StreamingTransducer)
    }
}

pub(crate) struct VoiceModel {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    /// "仅中文" or the multilingual set, shown next to the model name.
    pub(crate) languages: &'static str,
    pub(crate) size: &'static str,
    /// One line explaining how this model differs from the others.
    pub(crate) detail: &'static str,
    archive: &'static str,
    kind: Kind,
    /// File names (searched recursively inside the extracted model directory).
    files: &'static [&'static str],
}

/// Open-source local transcription models, smallest first. The first entry is
/// the default: a 25 MB 2025 Chinese-only model that runs in real time on CPU.
pub(crate) const MODELS: &[VoiceModel] = &[
    VoiceModel {
        id: "zipformer-small-ctc-zh",
        name: "Zipformer Small CTC (Chinese)",
        languages: "Chinese only",
        size: "25 MB",
        detail: "Newest tiny Chinese model from 2025: starts fastest, uses the least memory, recognizes Mandarin only. Good for everyday Chinese dictation.",
        archive: "sherpa-onnx-streaming-zipformer-small-ctc-zh-int8-2025-04-01.tar.bz2",
        kind: Kind::StreamingCtc,
        files: &["model.int8.onnx", "tokens.txt"],
    },
    VoiceModel {
        id: "paraformer-zh-small",
        name: "Paraformer Small (Chinese)",
        languages: "Chinese only",
        size: "74 MB",
        detail: "Non-streaming small Chinese model with punctuation. More accurate than the tiny model, a little slower.",
        archive: "sherpa-onnx-paraformer-zh-small-2024-03-09.tar.bz2",
        kind: Kind::Paraformer,
        files: &["model.int8.onnx", "tokens.txt"],
    },
    VoiceModel {
        id: "sensevoice-zh-en",
        name: "SenseVoice Small (zh/en/yue/ja/ko)",
        languages: "Chinese and English (plus Cantonese, Japanese, Korean)",
        size: "155 MB",
        detail: "Multilingual model, most stable for mixed Chinese and English, with punctuation and inverse text normalization, and still fast.",
        archive: "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2",
        kind: Kind::SenseVoice,
        files: &["model.int8.onnx", "tokens.txt"],
    },
    VoiceModel {
        id: "whisper-tiny-multi",
        name: "Whisper Tiny (multilingual)",
        languages: "Chinese, English and other languages",
        size: "111 MB",
        detail: "Multilingual version of OpenAI Whisper tiny. Detects the language automatically, but Chinese accuracy is lower than the three Chinese models.",
        archive: "sherpa-onnx-whisper-tiny.tar.bz2",
        kind: Kind::Whisper,
        files: &["tiny-encoder.onnx", "tiny-decoder.onnx", "tiny-tokens.txt"],
    },
    VoiceModel {
        id: "zipformer-160ms-zh-en",
        name: "Zipformer 160 ms (Chinese and English)",
        languages: "Chinese and English",
        size: "134 MB",
        detail: "Low-latency streaming model. Its 160 ms audio chunk makes words appear about four times faster while you speak, and it adds punctuation. Bigger download and a heavier CPU load than the tiny model.",
        archive: "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05.tar.bz2",
        kind: Kind::StreamingTransducer,
        files: &[
            "encoder.int8.onnx",
            "decoder.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ],
    },
];

pub(crate) fn default_model() -> &'static VoiceModel {
    &MODELS[0]
}

impl VoiceModel {
    /// The `(flag, filename)` pairs this kind loads. Kept separate from
    /// `file_args` so a test can check every referenced file is one the
    /// download actually ships.
    fn file_specs(&self) -> Vec<(&'static str, &'static str)> {
        match self.kind {
            Kind::StreamingCtc => vec![
                ("--tokens", "tokens.txt"),
                ("--zipformer2-ctc-model", "model.int8.onnx"),
            ],
            Kind::StreamingTransducer => vec![
                ("--tokens", "tokens.txt"),
                ("--encoder", "encoder.int8.onnx"),
                ("--decoder", "decoder.onnx"),
                ("--joiner", "joiner.int8.onnx"),
            ],
            Kind::Paraformer => vec![
                ("--tokens", "tokens.txt"),
                ("--paraformer", "model.int8.onnx"),
            ],
            Kind::SenseVoice => vec![
                ("--tokens", "tokens.txt"),
                ("--sense-voice-model", "model.int8.onnx"),
            ],
            Kind::Whisper => vec![
                ("--tokens", "tiny-tokens.txt"),
                ("--whisper-encoder", "tiny-encoder.onnx"),
                ("--whisper-decoder", "tiny-decoder.onnx"),
            ],
        }
    }

    /// Every file the engine may load: the declared download files plus any
    /// name a flag references, so `model_installed` and `file_args` cannot
    /// disagree about whether a model is usable.
    fn required_files(&self) -> Vec<&'static str> {
        let mut files = self.files.to_vec();
        for (_, name) in self.file_specs() {
            if !files.contains(&name) {
                files.push(name);
            }
        }
        files
    }

    /// `--flag=path` pairs for the files this model loads. The warm streaming
    /// server and the one-shot CLI accept the same names, so keeping them in
    /// one place stops the two paths from drifting apart.
    fn file_args(&self) -> Result<Vec<String>, String> {
        let file = |name: &str| -> Result<String, String> {
            find_file(&model_dir(self), name)
                .map(|path| path.to_string_lossy().into_owned())
                .ok_or_else(|| crate::i18n::tr_fmt("Model file missing: {}", &[name]))
        };
        let mut args = Vec::new();
        for (flag, name) in self.file_specs() {
            args.push(format!("{flag}={}", file(name)?));
        }
        if self.kind == Kind::SenseVoice {
            args.push("--sense-voice-use-itn=1".to_string());
        }
        Ok(args)
    }

    /// The streaming server needs the architecture named, or it loads the
    /// model twice before it starts listening. Every kind is listed so adding
    /// one cannot silently pass an empty model type.
    fn server_model_type(&self) -> &'static str {
        match self.kind {
            // Both streaming kinds use the zipformer2 loader. A 2026 transducer
            // stores its attention layout in metadata that only that loader
            // reads; the older loader rejects it outright.
            Kind::StreamingCtc | Kind::StreamingTransducer => "zipformer2",
            Kind::Paraformer | Kind::SenseVoice | Kind::Whisper => "",
        }
    }
}

/// The model chosen in Settings, falling back to the default small model.
pub(crate) fn selected_model() -> &'static VoiceModel {
    let chosen = crate::config::voice().model;
    MODELS
        .iter()
        .find(|model| model.id == chosen)
        .unwrap_or_else(default_model)
}

pub(crate) fn root_dir() -> PathBuf {
    crate::platform_dirs::state_dir()
        .unwrap_or_else(|| PathBuf::from(".copie"))
        .join("voice")
}

fn engine_dir() -> PathBuf {
    root_dir().join("engine")
}

fn model_dir(model: &VoiceModel) -> PathBuf {
    root_dir().join("models").join(model.id)
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                return Some(path);
            }
        }
    }
    None
}

/// `sherpa-onnx` (streaming) or `sherpa-onnx-offline`, once installed.
fn engine_exe(streaming: bool) -> Option<PathBuf> {
    let name = if streaming {
        engine_binary("sherpa-onnx")
    } else {
        engine_binary("sherpa-onnx-offline")
    };
    find_file(&engine_dir(), &name)
}

pub(crate) fn engine_installed() -> bool {
    engine_exe(false).is_some() && engine_exe(true).is_some()
}

pub(crate) fn model_installed(model: &VoiceModel) -> bool {
    let dir = model_dir(model);
    model
        .required_files()
        .iter()
        .all(|file| find_file(&dir, file).is_some())
}

fn download(url: &str, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let response = reqwest::blocking::Client::builder()
        .user_agent("copie")
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|error| error.to_string())?
        .get(url)
        .send()
        .map_err(|error| crate::i18n::tr_fmt("Download failed: {}", &[&error.to_string()]))?;
    if !response.status().is_success() {
        return Err(crate::i18n::tr_fmt(
            "Download failed: HTTP {}",
            &[&response.status().to_string()],
        ));
    }
    let mut file = std::fs::File::create(target).map_err(|error| error.to_string())?;
    let mut reader = response;
    std::io::copy(&mut reader, &mut file).map_err(|error| crate::i18n::tr_fmt("Write failed: {}", &[&error.to_string()]))?;
    Ok(())
}

/// `tar.exe` ships with Windows and reads .tar.bz2 archives.
fn extract(archive: &Path, destination: &Path) -> Result<(), String> {
    std::fs::create_dir_all(destination).map_err(|error| error.to_string())?;
    let mut command = Command::new("tar");
    command.arg("-xjf").arg(archive).arg("-C").arg(destination);
    crate::platform::no_console_window(&mut command);
    let status = command
        .status()
        .map_err(|error| crate::i18n::tr_fmt("Could not run tar: {}", &[&error.to_string()]))?;
    if !status.success() {
        return Err(crate::i18n::tr_fmt(
            "Extraction failed: {}",
            &[&archive.display().to_string()],
        ));
    }
    Ok(())
}

/// Download and unpack the engine and the model if either is missing.
pub(crate) fn ensure_installed(model: &VoiceModel) -> Result<(), String> {
    if !engine_installed() {
        let archive = root_dir().join("engine.tar.bz2");
        let url = format!(
            "https://github.com/k2-fsa/sherpa-onnx/releases/download/v{ENGINE_VERSION}/{}",
            engine_asset()?
        );
        download(&url, &archive)?;
        extract(&archive, &engine_dir())?;
        let _ = std::fs::remove_file(&archive);
        if !engine_installed() {
            return Err(
            crate::i18n::tr("The speech engine is missing its executable after extraction").into(),
        );
        }
    }
    if !model_installed(model) {
        let archive = root_dir().join(format!("{}.tar.bz2", model.id));
        let url = format!("{MODEL_BASE_URL}/{}", model.archive);
        download(&url, &archive)?;
        extract(&archive, &model_dir(model))?;
        let _ = std::fs::remove_file(&archive);
        if !model_installed(model) {
            return Err(
            crate::i18n::tr("The speech model is missing its files after extraction").into(),
        );
        }
    }
    Ok(())
}

/// Per-model download state shown next to the Download button.
static DOWNLOADS: OnceLock<Mutex<HashMap<&'static str, String>>> = OnceLock::new();

const DOWNLOADING: &str = "downloading";

fn downloads() -> &'static Mutex<HashMap<&'static str, String>> {
    DOWNLOADS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `None` until the user starts a download, then "downloading", "ready" or
/// "failed: <reason>".
pub(crate) fn status(model: &VoiceModel) -> Option<String> {
    downloads()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(model.id)
        .cloned()
}

pub(crate) fn downloading() -> bool {
    downloads()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .any(|state| state == DOWNLOADING)
}

/// Whether the engine and this model are both on disk.
pub(crate) fn model_ready(model: &VoiceModel) -> bool {
    engine_installed() && model_installed(model)
}

/// Start a background download of the engine and the model. Returns false when
/// that model is already downloading.
pub(crate) fn start_download(model: &'static VoiceModel) -> bool {
    let mut states = downloads()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if states.get(model.id).is_some_and(|state| state == DOWNLOADING) {
        return false;
    }
    states.insert(model.id, DOWNLOADING.to_string());
    drop(states);
    std::thread::spawn(move || {
        let outcome = ensure_installed(model);
        let mut states = downloads()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match outcome {
            Ok(()) => {
                states.insert(model.id, "ready".to_string());
            }
            Err(error) => {
                states.insert(model.id, format!("failed: {error}"));
            }
        }
    });
    true
}

/// Pull the transcript out of sherpa-onnx's stderr: it prints one JSON line per
/// file, `{ "text": "...", "tokens": [...] }`.
fn parse_transcript(stderr: &str) -> Option<String> {
    for line in stderr.lines().rev() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(text) = value.get("text").and_then(|text| text.as_str())
        {
            return Some(text.trim().to_string());
        }
    }
    None
}

fn transcribe_wav(wav: &[u8], model: &VoiceModel) -> Result<String, String> {
    let mut command = if model.kind.streams() {
        Command::new(engine_exe(true).ok_or_else(|| {
            crate::i18n::tr("Speech engine is not installed").to_string()
        })?)
    } else {
        Command::new(engine_exe(false).ok_or_else(|| {
            crate::i18n::tr("Speech engine is not installed").to_string()
        })?)
    };
    crate::platform::no_console_window(&mut command);
    command.args(model.file_args()?);
    let wav_path = root_dir().join("capture.wav");
    std::fs::create_dir_all(root_dir()).map_err(|error| error.to_string())?;
    std::fs::write(&wav_path, wav).map_err(|error| error.to_string())?;
    command.arg(&wav_path);
    let output = command
        .output()
        .map_err(|error| crate::i18n::tr_fmt("Could not run the speech engine: {}", &[&error.to_string()]))?;
    let _ = std::fs::remove_file(&wav_path);
    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_transcript(&stderr)
        .map(|text| normalize_spacing(&text))
        .ok_or_else(|| {
            crate::i18n::tr_fmt(
                "Transcription failed: the engine returned no text (exit code {})",
                &[&format!("{:?}", output.status.code())],
            )
        })
}


#[derive(Default)]
struct LocalEvents {
    queue: VecDeque<NariEvent>,
    finished: bool,
    ready: Arc<tokio::sync::Notify>,
}

impl LocalEvents {
    fn lock(events: &Mutex<Self>) -> std::sync::MutexGuard<'_, Self> {
        events.lock().unwrap_or_else(|poisoned| {
            events.clear_poison();
            poisoned.into_inner()
        })
    }

    fn push(&mut self, event: NariEvent) {
        self.ready.notify_one();
        if matches!(event, NariEvent::Finished(_)) {
            self.finished = true;
        }
        if matches!(event, NariEvent::Transcript(_)) {
            self.queue
                .retain(|queued| !matches!(queued, NariEvent::Transcript(_)));
        }
        self.queue.push_back(event);
    }
}

fn publish(events: &Mutex<LocalEvents>, event: NariEvent) {
    LocalEvents::lock(events).push(event);
}

/// One `sherpa-onnx-online-websocket-server` process, kept alive while copie
/// runs so a recording streams partial text without reloading the model.
struct EngineServer {
    child: std::process::Child,
    port: u16,
    model: &'static str,
}

static ENGINE: OnceLock<Mutex<Option<EngineServer>>> = OnceLock::new();

fn lock_engine() -> std::sync::MutexGuard<'static, Option<EngineServer>> {
    let mutex = ENGINE.get_or_init(|| Mutex::new(None));
    mutex.lock().unwrap_or_else(|poisoned| {
        mutex.clear_poison();
        poisoned.into_inner()
    })
}

/// Stop the local streaming engine. Called when copie quits and when voice
/// input is turned off, so no helper process outlives the app.
pub(crate) fn shutdown_engine() {
    let mut slot = lock_engine();
    if let Some(mut server) = slot.take() {
        let _ = server.child.kill();
        let _ = server.child.wait();
        clear_server_pid(server.child.id());
    }
}

/// A hot reload drops the old UI generation without running its quit hook, so
/// the engine server's pid is recorded on disk and the next generation stops
/// it before starting its own. Without this every reload leaves another
/// ~400 MB model process running.
fn server_pid_path() -> PathBuf {
    engine_dir().join("server.pid")
}

fn record_server_pid(pid: u32, port: u16) {
    let path = server_pid_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format!("{pid} {port}"));
}

fn clear_server_pid(pid: u32) {
    let path = server_pid_path();
    let recorded = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse::<u32>().ok());
    if recorded == Some(pid) {
        let _ = std::fs::remove_file(path);
    }
}

fn stop_previous_server() {
    let Ok(text) = std::fs::read_to_string(server_pid_path()) else {
        return;
    };
    let mut parts = text.split_whitespace();
    let pid = parts.next().and_then(|value| value.parse::<u32>().ok());
    let port = parts.next().and_then(|value| value.parse::<u16>().ok());
    let (Some(pid), Some(port)) = (pid, port) else {
        return;
    };
    if pid == std::process::id() {
        return;
    }
    // Only stop a process that still answers on the engine port recorded with
    // it; a recycled pid must never be touched.
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    if std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err() {
        return;
    }
    #[cfg(windows)]
    let _ = copie_desktop_sys::windows::terminate_process(pid, 0);
    #[cfg(unix)]
    let _ = copie_desktop_sys::kill(pid as i32, libc::SIGTERM);
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .unwrap_or(6016)
}

/// Start the streaming engine for `model` unless it is already running, and
/// return the localhost port it listens on.
fn ensure_server(model: &'static VoiceModel) -> Result<u16, String> {
    let mut slot = lock_engine();
    if let Some(server) = slot.as_mut() {
        let running = server.child.try_wait().ok().flatten().is_none();
        if running && server.model == model.id {
            return Ok(server.port);
        }
    }
    if let Some(mut old) = slot.take() {
        let _ = old.child.kill();
        let _ = old.child.wait();
        clear_server_pid(old.child.id());
    }
    stop_previous_server();
    ensure_installed(model)?;
    let exe = find_file(
        &engine_dir(),
        &engine_binary("sherpa-onnx-online-websocket-server"),
    )
        .ok_or_else(|| crate::i18n::tr("Speech engine is not installed").to_string())?;
    let port = free_port();
    // Measured on this 6-core class of CPU: one thread already runs the model
    // at RTF 0.29 and two at 0.25, while four or six threads are slower because
    // they contend with the app itself. Half the cores, never more than four,
    // leaves the UI thread headroom.
    let threads = std::thread::available_parallelism()
        .map(|count| (count.get() / 2).clamp(1, 4))
        .unwrap_or(2);
    // The engine is a console binary; warming it on startup must not open a
    // console window beside the app.
    let mut command = Command::new(exe);
    command
        .args(model.file_args()?)
        .arg(format!("--num-threads={threads}"))
        // Without --model-type the engine loads the model twice. Naming the
        // architecture cuts the startup wait before the first recording.
        .arg(format!("--model-type={}", model.server_model_type()))
        .arg(format!("--port={port}"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::platform::no_console_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| crate::i18n::tr_fmt("Could not start the speech engine: {}", &[&error.to_string()]))?;
    // The server loads the model before it accepts connections.
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut ready = false;
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(crate::i18n::tr("The speech engine did not start").into());
    }
    record_server_pid(child.id(), port);
    *slot = Some(EngineServer {
        child,
        port,
        model: model.id,
    });
    Ok(port)
}

/// Pre-load the streaming engine so the first recording streams text right
/// away instead of waiting for the model to load.
pub(crate) fn warm_engine() {
    if !crate::config::voice().enabled {
        return;
    }
    let model = selected_model();
    if !model.kind.streams() || !model_ready(model) {
        return;
    }
    std::thread::spawn(|| {
        if let Err(error) = ensure_server(selected_model()) {
            eprintln!("voice: engine warm-up failed: {error}");
        }
    });
}

fn mask_key() -> [u8; 4] {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos ^ 0x9E37_79B9_7F4A_7C15;
    let mut key = [0u8; 4];
    for byte in &mut key {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    key
}

/// `(opcode, payload, consumed)` for the first complete frame in `data`.
fn parse_frame(data: &[u8]) -> Option<(u8, Vec<u8>, usize)> {
    if data.len() < 2 {
        return None;
    }
    let opcode = data[0] & 0x0f;
    let masked = data[1] & 0x80 != 0;
    let mut length = (data[1] & 0x7f) as usize;
    let mut offset = 2;
    if length == 126 {
        if data.len() < 4 {
            return None;
        }
        length = u16::from_be_bytes([data[2], data[3]]) as usize;
        offset = 4;
    } else if length == 127 {
        if data.len() < 10 {
            return None;
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&data[2..10]);
        length = u64::from_be_bytes(bytes) as usize;
        offset = 10;
    }
    if masked {
        if data.len() < offset + 4 {
            return None;
        }
        let key = [data[offset], data[offset + 1], data[offset + 2], data[offset + 3]];
        offset += 4;
        if data.len() < offset + length {
            return None;
        }
        let payload = data[offset..offset + length]
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ key[index % 4])
            .collect();
        return Some((opcode, payload, offset + length));
    }
    if data.len() < offset + length {
        return None;
    }
    Some((opcode, data[offset..offset + length].to_vec(), offset + length))
}

/// Minimal blocking WebSocket client for the local sherpa-onnx server. Only
/// loopback text and binary frames are needed, so there is no TLS or extension
/// negotiation here.
struct LocalSocket {
    stream: std::net::TcpStream,
    inbox: Vec<u8>,
}

impl LocalSocket {
    fn connect(port: u16) -> Result<Self, String> {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(5))
            .map_err(|error| crate::i18n::tr_fmt("Could not connect to the speech engine: {}", &[&error.to_string()]))?;
        let _ = stream.set_nodelay(true);
        let mut socket = Self {
            stream,
            inbox: Vec::new(),
        };
        socket.handshake()?;
        socket
            .stream
            .set_nonblocking(true)
            .map_err(|error| crate::i18n::tr_fmt("Speech engine connection failed: {}", &[&error.to_string()]))?;
        Ok(socket)
    }

    fn handshake(&mut self) -> Result<(), String> {
        use base64::Engine as _;
        let key = base64::engine::general_purpose::STANDARD.encode(mask_key());
        let request = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        self.stream
            .set_nonblocking(false)
            .map_err(|error| error.to_string())?;
        self.stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|error| error.to_string())?;
        self.stream
            .write_all(request.as_bytes())
            .map_err(|error| crate::i18n::tr_fmt("Speech engine handshake failed: {}", &[&error.to_string()]))?;
        let mut response = Vec::new();
        let mut byte = [0u8; 1];
        while !response.ends_with(b"\r\n\r\n") {
            let read = self
                .stream
                .read(&mut byte)
                .map_err(|error| crate::i18n::tr_fmt("Speech engine handshake failed: {}", &[&error.to_string()]))?;
            if read == 0 {
                return Err(crate::i18n::tr("The speech engine connection was closed").into());
            }
            response.push(byte[0]);
            if response.len() > 8192 {
                return Err(crate::i18n::tr("Speech engine handshake response is too long").into());
            }
        }
        let _ = self.stream.set_read_timeout(None);
        if !response.starts_with(b"HTTP/1.1 101") {
            return Err(crate::i18n::tr_fmt(
                "Speech engine handshake failed: {}",
                &[String::from_utf8_lossy(&response)
                    .lines()
                    .next()
                    .unwrap_or_default()],
            ));
        }
        Ok(())
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        let length = payload.len();
        if length < 126 {
            frame.push(0x80 | length as u8);
        } else if length <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(length as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(length as u64).to_be_bytes());
        }
        let key = mask_key();
        frame.extend_from_slice(&key);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ key[index % 4]),
        );
        // Writes stay blocking so a large frame is never half sent.
        let _ = self.stream.set_nonblocking(false);
        let result = self
            .stream
            .write_all(&frame)
            .map_err(|error| crate::i18n::tr_fmt("Speech engine send failed: {}", &[&error.to_string()]));
        let _ = self.stream.set_nonblocking(true);
        result
    }

    /// The engine reads mono 16 kHz float samples from binary frames.
    fn send_audio(&mut self, samples: &[i16]) -> Result<(), String> {
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for sample in samples {
            bytes.extend_from_slice(&(*sample as f32 / 32768.0).to_le_bytes());
        }
        self.send_frame(0x2, &bytes)
    }

    fn send_done(&mut self) -> Result<(), String> {
        self.send_frame(0x1, b"Done")
    }

    /// Collect every text message the server has sent so far.
    fn poll_text(&mut self) -> Result<Vec<String>, String> {
        let mut chunk = [0u8; 16384];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => self.inbox.extend_from_slice(&chunk[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    return Err(crate::i18n::tr_fmt(
                        "Speech engine read failed: {}",
                        &[&error.to_string()],
                    ));
                }
            }
        }
        let mut texts = Vec::new();
        while let Some((opcode, payload, used)) = parse_frame(&self.inbox) {
            self.inbox.drain(..used);
            match opcode {
                0x1 => texts.push(String::from_utf8_lossy(&payload).into_owned()),
                0x9 => self.send_frame(0xA, &payload)?,
                0x8 => break,
                _ => {}
            }
        }
        Ok(texts)
    }
}

/// Partial transcripts arrive per utterance: after a pause the engine resets
/// its stream and starts a new segment. Keep finished segments and show the
/// current one as the live tail.
#[derive(Default)]
struct Transcript {
    committed: String,
    current: String,
}

fn needs_space(head: &str, tail: &str) -> bool {
    let last = head.chars().last();
    let first = tail.chars().next();
    match (last, first) {
        (Some(a), Some(b)) => {
            (a.is_ascii_alphanumeric() || matches!(a, '.' | ',' | '?' | '!' | ';' | ':'))
                && b.is_ascii_alphanumeric()
        }
        _ => false,
    }
}

/// The word-piece models mark every token with a leading space, which would
/// leave a gap between every Chinese character. Drop a space only when the
/// characters on both sides are non-ASCII, so English keeps its word breaks.
fn normalize_spacing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut previous: Option<char> = None;
    while let Some(character) = chars.next() {
        if character == ' '
            && previous.is_some_and(|last| !last.is_ascii())
            && chars.peek().is_some_and(|next| !next.is_ascii())
        {
            continue;
        }
        out.push(character);
        previous = Some(character);
    }
    out
}

impl Transcript {
    fn text(&self) -> String {
        let mut text = self.committed.clone();
        if !self.current.is_empty() {
            if needs_space(&text, &self.current) {
                text.push(' ');
            }
            text.push_str(&self.current);
        }
        text
    }

    /// Feed one engine message. Returns true when the visible text changed.
    fn apply(&mut self, message: &str) -> bool {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(message) else {
            return false;
        };
        let segment = normalize_spacing(
            value
                .get("text")
                .and_then(|text| text.as_str())
                .unwrap_or_default()
                .trim(),
        );
        let is_final = value
            .get("is_final")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false);
        let is_eof = value
            .get("is_eof")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false);
        let before = self.text();
        if is_final && !is_eof {
            if !segment.is_empty() {
                if needs_space(&self.committed, &segment) {
                    self.committed.push(' ');
                }
                self.committed.push_str(&segment);
            }
            self.current.clear();
        } else {
            self.current = segment;
        }
        self.text() != before
    }
}

fn wav_from_samples(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(&(16000u32 * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

fn wav_samples(wav: &[u8]) -> Vec<i16> {
    let start = wav
        .windows(4)
        .position(|window| window == b"data")
        .map(|index| index + 8)
        .unwrap_or(44)
        .min(wav.len());
    wav[start..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// Recent input loudness for the composer's level meter.
fn level_bits(samples: &[i16]) -> u32 {
    let recent = &samples[samples.len().saturating_sub(1600)..];
    if recent.is_empty() {
        return 0f32.to_bits();
    }
    let sum: f64 = recent
        .iter()
        .map(|sample| {
            let value = *sample as f64;
            value * value
        })
        .sum();
    let rms = (sum / recent.len() as f64).sqrt() / 32768.0;
    ((rms * 4.0).min(1.0) as f32).to_bits()
}

/// One local dictation attempt: microphone capture on a worker thread, streamed
/// to the on-device engine so text appears in the composer while speaking.
/// Mirrors `NariRecording`'s interface so the composer keeps its push-to-talk
/// flow.
pub(crate) struct LocalRecording {
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    events: Arc<Mutex<LocalEvents>>,
    level: Arc<AtomicU32>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LocalRecording {
    pub(crate) fn start_cancellable(cancel: Arc<AtomicBool>) -> Result<Self, VoiceError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(VoiceError::Cancelled);
        }
        let events = Arc::new(Mutex::new(LocalEvents::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU32::new(0));
        let worker_stop = stop.clone();
        let worker_cancel = cancel.clone();
        let worker_events = events.clone();
        let worker_level = level.clone();
        let worker = std::thread::Builder::new()
            .name("pi-voice".into())
            .spawn(move || {
                run_worker(worker_cancel, worker_stop, worker_events, worker_level);
            })
            .map_err(|_| VoiceError::CaptureFailed)?;
        Ok(Self {
            stop,
            cancel,
            events,
            level,
            worker: Some(worker),
        })
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub(crate) fn try_event(&self) -> Option<NariEvent> {
        LocalEvents::lock(&self.events).queue.pop_front()
    }

    pub(crate) fn event_ready(
        &self,
    ) -> impl std::future::Future<Output = ()> + Send + 'static + use<> {
        let ready = self.event_notify();
        async move {
            ready.notified().await;
        }
    }

    pub(crate) fn event_notify(&self) -> Arc<tokio::sync::Notify> {
        LocalEvents::lock(&self.events).ready.clone()
    }

    pub(crate) fn audio_level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::SeqCst))
    }

    pub(crate) fn is_finished(&self) -> bool {
        LocalEvents::lock(&self.events).finished
    }
}

impl Drop for LocalRecording {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn run_worker(
    cancel: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    events: Arc<Mutex<LocalEvents>>,
    level: Arc<AtomicU32>,
) {
    let model = selected_model();
    let (pcm, mut rx) = match jcode_voice::MicrophoneRecording::start_pcm_cancellable(cancel.clone())
    {
        Ok(pair) => pair,
        Err(error) => {
            publish(&events, NariEvent::Finished(Err(error)));
            return;
        }
    };
    let mut pcm = Some(pcm);
    // The streaming model talks to the warm engine server; the other models
    // still transcribe the finished recording in one shot.
    let mut socket = if model.kind.streams() && model_ready(model) {
        match ensure_server(model) {
            Ok(port) => match LocalSocket::connect(port) {
                Ok(socket) => Some(socket),
                Err(error) => {
                    eprintln!("voice: streaming engine connect failed: {error}");
                    None
                }
            },
            Err(error) => {
                eprintln!("voice: streaming engine unavailable: {error}");
                None
            }
        }
    } else {
        None
    };
    let mut samples: Vec<i16> = Vec::new();
    let mut transcript = Transcript::default();
    let mut draining = false;
    let mut drain_deadline: Option<Instant> = None;
    loop {
        let mut captured = false;
        while let Ok(chunk) = rx.try_recv() {
            captured = true;
            if let Some(active) = socket.as_mut()
                && active.send_audio(&chunk).is_err()
            {
                // Fall back to the one-shot path for the finished recording.
                socket = None;
            }
            samples.extend_from_slice(&chunk);
        }
        if captured {
            level.store(level_bits(&samples), Ordering::SeqCst);
        }
        if let Some(active) = socket.as_mut() {
            match active.poll_text() {
                Ok(texts) => {
                    for text in texts {
                        if transcript.apply(&text) {
                            publish(&events, NariEvent::Transcript(transcript.text()));
                        }
                    }
                }
                Err(_) => socket = None,
            }
        }
        if cancel.load(Ordering::SeqCst) {
            publish(&events, NariEvent::Finished(Err(VoiceError::Cancelled)));
            return;
        }
        if stop.load(Ordering::SeqCst) && !draining {
            draining = true;
            // A microphone that never releases its sender must not leave the
            // composer stuck on "Transcribing…".
            drain_deadline = Some(Instant::now() + Duration::from_secs(3));
            // Releasing the microphone drops the sender, so the next pass
            // drains the last buffered chunks and then reports disconnection.
            if let Some(pcm) = pcm.take() {
                let _ = pcm.finish();
            }
            continue;
        }
        if draining
            && (matches!(
                rx.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
            ) || drain_deadline.is_some_and(|deadline| Instant::now() >= deadline))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if cancel.load(Ordering::SeqCst) {
        publish(&events, NariEvent::Finished(Err(VoiceError::Cancelled)));
        return;
    }
    if let Some(mut active) = socket.take() {
        let _ = active.send_done();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut done = false;
        while Instant::now() < deadline && !done {
            match active.poll_text() {
                Ok(texts) => {
                    for text in texts {
                        if text == "Done!" {
                            done = true;
                        } else if transcript.apply(&text) {
                            publish(&events, NariEvent::Transcript(transcript.text()));
                        }
                    }
                }
                Err(_) => break,
            }
            if !done {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let text = transcript.text();
        if !text.trim().is_empty() {
            publish(&events, NariEvent::Transcript(text.clone()));
            publish(&events, NariEvent::Finished(Ok(text)));
            return;
        }
    }
    let wav = wav_from_samples(&samples);
    let result = ensure_installed(model).and_then(|_| transcribe_wav(&wav, model));
    match &result {
        Ok(text) => publish(&events, NariEvent::Transcript(text.clone())),
        Err(error) => eprintln!("voice: transcription failed: {error}"),
    }
    publish(
        &events,
        NariEvent::Finished(result.map_err(|_| VoiceError::CaptureFailed)),
    );
}

#[cfg(test)]
mod tests {
    /// Real end-to-end check: download the engine and the 25 MB Chinese model,
    /// then transcribe a wav shipped inside the model archive.
    #[test]
    #[ignore = "downloads the sherpa-onnx engine and model from GitHub"]
    fn smallest_chinese_model_transcribes_end_to_end() {
        let model = super::default_model();
        super::ensure_installed(model).expect("engine and model install");
        let wav = super::find_file(&super::model_dir(model), "0.wav").expect("test wav");
        let bytes = std::fs::read(&wav).expect("read wav");
        let text = super::transcribe_wav(&bytes, model).expect("transcribe");
        eprintln!("transcript: {text}");
        assert!(
            text.contains("对我做了介绍"),
            "unexpected transcript: {text}"
        );
    }

    /// Real streaming check: play the archive's test wav through the engine the
    /// way the microphone does and confirm partial text arrives while audio is
    /// still being sent, then a final transcript at the end.
    #[test]
    #[ignore = "downloads the sherpa-onnx engine and model from GitHub"]
    fn streaming_engine_shows_partial_text_before_the_recording_ends() {
        let model = super::default_model();
        super::ensure_installed(model).expect("engine and model install");
        let port = super::ensure_server(model).expect("engine server");
        let mut socket = super::LocalSocket::connect(port).expect("socket");
        let wav = super::find_file(&super::model_dir(model), "0.wav").expect("test wav");
        let samples = super::wav_samples(&std::fs::read(&wav).expect("read wav"));
        let mut transcript = super::Transcript::default();
        let mut partials: Vec<String> = Vec::new();
        let mut done = false;
        for chunk in samples.chunks(3200) {
            socket.send_audio(chunk).expect("send audio");
            std::thread::sleep(std::time::Duration::from_millis(60));
            for text in socket.poll_text().expect("poll") {
                if text == "Done!" {
                    done = true;
                    continue;
                }
                if transcript.apply(&text) {
                    let live = transcript.text();
                    if !live.is_empty() && partials.last() != Some(&live) {
                        partials.push(live);
                    }
                }
            }
        }
        assert!(
            partials.len() > 1,
            "expected several live updates while speaking, got {partials:?}"
        );
        assert!(
            partials.iter().any(|text| text.contains("对我")),
            "expected partial text before the recording ended, got {partials:?}"
        );
        socket.send_done().expect("done");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && !done {
            for text in socket.poll_text().expect("poll") {
                if text == "Done!" {
                    done = true;
                } else {
                    transcript.apply(&text);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let final_text = transcript.text();
        eprintln!("partials: {partials:#?}");
        eprintln!("final: {final_text}");
        assert!(done, "engine never finished");
        assert!(
            final_text.contains("对我做了介绍"),
            "unexpected final transcript: {final_text}"
        );
        super::shutdown_engine();
    }

    #[test]
    fn frames_parse_across_partial_buffers() {
        // 130 bytes of payload forces the 16-bit extended length.
        let payload = vec![b'x'; 130];
        let mut frame = vec![0x81, 126];
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        frame.extend_from_slice(&payload);
        assert!(super::parse_frame(&frame[..3]).is_none());
        let (opcode, body, used) = super::parse_frame(&frame).expect("frame");
        assert_eq!(opcode, 0x1);
        assert_eq!(body, payload);
        assert_eq!(used, frame.len());
    }

    #[test]
    fn segments_join_chinese_without_spaces_and_english_with_them() {
        let mut transcript = super::Transcript::default();
        // A partial is the whole current utterance; a final repeats it whole.
        transcript.apply(r#"{"text": "对我做了", "is_final": false}"#);
        assert_eq!(transcript.text(), "对我做了");
        transcript.apply(r#"{"text": "对我做了介绍", "is_final": true}"#);
        assert_eq!(transcript.text(), "对我做了介绍");
        transcript.apply(r#"{"text": "hello", "is_final": false}"#);
        assert_eq!(transcript.text(), "对我做了介绍hello");
        transcript.apply(r#"{"text": "hello world", "is_final": true}"#);
        assert_eq!(transcript.text(), "对我做了介绍hello world");
        transcript.apply(r#"{"text": "next", "is_final": false}"#);
        assert_eq!(transcript.text(), "对我做了介绍hello world next");
    }

    #[test]
    fn word_piece_spacing_keeps_english_and_collapses_chinese() {
        assert_eq!(super::normalize_spacing("对 我 做 了"), "对我做了");
        assert_eq!(super::normalize_spacing("HELLO WORLD"), "HELLO WORLD");
        assert_eq!(
            super::normalize_spacing("叫 与 ALWAYS OS 什 么"),
            "叫与 ALWAYS OS 什么"
        );
    }

    #[test]
    fn wav_round_trips_captured_samples() {
        let samples: Vec<i16> = (0..1600).map(|index| (index % 1000) as i16).collect();
        let wav = super::wav_from_samples(&samples);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(super::wav_samples(&wav), samples);
    }

    /// The low-latency transducer's decoder is not int8-named; its flags must
    /// load the shipped files through the streaming server as well.
    #[test]
    #[ignore = "requires the downloaded low-latency model"]
    fn transducer_model_starts_streaming_engine() {
        let model = super::MODELS
            .iter()
            .find(|model| model.id == "zipformer-160ms-zh-en")
            .expect("transducer model");
        super::ensure_installed(model).expect("engine and model install");
        let port = super::ensure_server(model).expect("engine server");
        let _socket = super::LocalSocket::connect(port).expect("socket");
        let wav = super::find_file(&super::model_dir(model), "0.wav").expect("test wav");
        let text = super::transcribe_wav(&std::fs::read(&wav).expect("read wav"), model)
            .expect("transcribe");
        eprintln!("transcript: {text}");
        assert!(!text.trim().is_empty());
        super::shutdown_engine();
    }

    /// Every engine flag must load a file the model's download declares; a
    /// renamed decoder made the 160 ms transducer fail before it started.
    #[test]
    fn file_args_only_reference_declared_model_files() {
        for model in super::MODELS {
            for (flag, name) in model.file_specs() {
                assert!(
                    model.files.contains(&name),
                    "{} passes {flag}={name}, which is not in its files list",
                    model.id
                );
            }
        }
    }

    /// The engine archive is built from `ENGINE_VERSION`, never a copied
    /// literal, and names the platform this build actually runs on.
    #[test]
    fn engine_asset_matches_version_and_platform() {
        let asset = super::engine_asset().expect("supported platform");
        assert!(asset.starts_with(&format!("sherpa-onnx-v{}-", super::ENGINE_VERSION)));
        assert!(asset.ends_with(".tar.bz2"));
        assert_eq!(asset.matches(super::ENGINE_VERSION).count(), 1);
    }

    /// `model_installed` must cover every file a flag can ask for, so a
    /// mismatch fails at install time with a clear message rather than
    /// mid-recording as a generic capture error.
    #[test]
    fn required_files_cover_every_flag() {
        for model in super::MODELS {
            for (flag, name) in model.file_specs() {
                assert!(
                    model.required_files().contains(&name),
                    "{} needs {name} for {flag} but does not require it",
                    model.id
                );
            }
        }
    }

    #[test]
    fn engine_binaries_use_the_platform_extension() {
        let name = super::engine_binary("sherpa-onnx");
        if cfg!(target_os = "windows") {
            assert_eq!(name, "sherpa-onnx.exe");
        } else {
            assert_eq!(name, "sherpa-onnx");
        }
    }
}
