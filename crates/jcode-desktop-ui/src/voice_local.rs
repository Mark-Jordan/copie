//! On-device speech-to-text for pi-gui.
//!
//! pi-gui has no Jcode account, so voice input runs entirely on this machine:
//! the open-source `sherpa-onnx` CLI plus one small model, both downloaded on
//! demand into `<state dir>/voice`. Voice input is off until the user enables
//! it in Settings.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use jcode_voice::{NariEvent, VoiceError};

pub(crate) const ENGINE_VERSION: &str = "1.12.14";
const ENGINE_ASSET: &str = "sherpa-onnx-v1.12.14-win-x64-shared.tar.bz2";
const MODEL_BASE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Streaming zipformer2 CTC model. Runs through `sherpa-onnx.exe`.
    StreamingCtc,
    Paraformer,
    SenseVoice,
    Whisper,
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
        name: "Zipformer Small CTC (中文)",
        languages: "仅中文",
        size: "25 MB",
        detail: "2025 年最新的超小中文模型：启动最快、占用最低，只识别普通话，适合日常中文听写。",
        archive: "sherpa-onnx-streaming-zipformer-small-ctc-zh-int8-2025-04-01.tar.bz2",
        kind: Kind::StreamingCtc,
        files: &["model.int8.onnx", "tokens.txt"],
    },
    VoiceModel {
        id: "paraformer-zh-small",
        name: "Paraformer Small (中文)",
        languages: "仅中文",
        size: "74 MB",
        detail: "非流式中文小模型，带标点、准确率比超小模型更高，速度稍慢。",
        archive: "sherpa-onnx-paraformer-zh-small-2024-03-09.tar.bz2",
        kind: Kind::Paraformer,
        files: &["model.int8.onnx", "tokens.txt"],
    },
    VoiceModel {
        id: "sensevoice-zh-en",
        name: "SenseVoice Small (中英粤日韩)",
        languages: "中英双语（含粤语/日语/韩语）",
        size: "155 MB",
        detail: "多语种模型，中英混说最稳，自带标点与逆文本归一化，速度也快。",
        archive: "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2",
        kind: Kind::SenseVoice,
        files: &["model.int8.onnx", "tokens.txt"],
    },
    VoiceModel {
        id: "whisper-tiny-multi",
        name: "Whisper Tiny (多语种)",
        languages: "中英双语及多语种",
        size: "111 MB",
        detail: "OpenAI Whisper tiny 的多语种版本，语种自动识别，中文准确率不如前三个中文模型。",
        archive: "sherpa-onnx-whisper-tiny.tar.bz2",
        kind: Kind::Whisper,
        files: &["tiny-encoder.onnx", "tiny-decoder.onnx", "tiny-tokens.txt"],
    },
];

pub(crate) fn default_model() -> &'static VoiceModel {
    &MODELS[0]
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
        .unwrap_or_else(|| PathBuf::from(".pi-gui"))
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

/// `sherpa-onnx.exe` (streaming) or `sherpa-onnx-offline.exe`, once installed.
fn engine_exe(streaming: bool) -> Option<PathBuf> {
    let name = if streaming {
        "sherpa-onnx.exe"
    } else {
        "sherpa-onnx-offline.exe"
    };
    find_file(&engine_dir(), name)
}

pub(crate) fn engine_installed() -> bool {
    engine_exe(false).is_some() && engine_exe(true).is_some()
}

pub(crate) fn model_installed(model: &VoiceModel) -> bool {
    let dir = model_dir(model);
    model.files.iter().all(|file| find_file(&dir, file).is_some())
}

fn download(url: &str, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let response = reqwest::blocking::Client::builder()
        .user_agent("pi-gui")
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|error| error.to_string())?
        .get(url)
        .send()
        .map_err(|error| format!("下载失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("下载失败：HTTP {}", response.status()));
    }
    let mut file = std::fs::File::create(target).map_err(|error| error.to_string())?;
    let mut reader = response;
    std::io::copy(&mut reader, &mut file).map_err(|error| format!("写入失败：{error}"))?;
    Ok(())
}

/// `tar.exe` ships with Windows and reads .tar.bz2 archives.
fn extract(archive: &Path, destination: &Path) -> Result<(), String> {
    std::fs::create_dir_all(destination).map_err(|error| error.to_string())?;
    let status = Command::new("tar")
        .arg("-xjf")
        .arg(archive)
        .arg("-C")
        .arg(destination)
        .status()
        .map_err(|error| format!("无法运行 tar：{error}"))?;
    if !status.success() {
        return Err(format!("解压失败：{}", archive.display()));
    }
    Ok(())
}

/// Download and unpack the engine and the model if either is missing.
pub(crate) fn ensure_installed(model: &VoiceModel) -> Result<(), String> {
    if !engine_installed() {
        let archive = root_dir().join("engine.tar.bz2");
        let url = format!(
            "https://github.com/k2-fsa/sherpa-onnx/releases/download/v{ENGINE_VERSION}/{ENGINE_ASSET}"
        );
        download(&url, &archive)?;
        extract(&archive, &engine_dir())?;
        let _ = std::fs::remove_file(&archive);
        if !engine_installed() {
            return Err("语音引擎解压后缺少可执行文件".into());
        }
    }
    if !model_installed(model) {
        let archive = root_dir().join(format!("{}.tar.bz2", model.id));
        let url = format!("{MODEL_BASE_URL}/{}", model.archive);
        download(&url, &archive)?;
        extract(&archive, &model_dir(model))?;
        let _ = std::fs::remove_file(&archive);
        if !model_installed(model) {
            return Err("语音模型解压后缺少模型文件".into());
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
    let dir = model_dir(model);
    let file = |name: &str| -> Result<String, String> {
        find_file(&dir, name)
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| format!("模型文件缺失：{name}"))
    };
    let tokens = file("tokens.txt")?;
    let mut command = if model.kind == Kind::StreamingCtc {
        Command::new(engine_exe(true).ok_or("语音引擎未安装")?)
    } else {
        Command::new(engine_exe(false).ok_or("语音引擎未安装")?)
    };
    command.arg(format!("--tokens={tokens}"));
    match model.kind {
        Kind::StreamingCtc => {
            command.arg(format!("--zipformer2-ctc-model={}", file("model.int8.onnx")?));
        }
        Kind::Paraformer => {
            command.arg(format!("--paraformer={}", file("model.int8.onnx")?));
        }
        Kind::SenseVoice => {
            command.arg(format!("--sense-voice-model={}", file("model.int8.onnx")?));
            command.arg("--sense-voice-use-itn=1");
        }
        Kind::Whisper => {
            command.arg(format!("--whisper-encoder={}", file("tiny-encoder.onnx")?));
            command.arg(format!("--whisper-decoder={}", file("tiny-decoder.onnx")?));
        }
    }
    let wav_path = root_dir().join("capture.wav");
    std::fs::create_dir_all(root_dir()).map_err(|error| error.to_string())?;
    std::fs::write(&wav_path, wav).map_err(|error| error.to_string())?;
    command.arg(&wav_path);
    let output = command.output().map_err(|error| format!("无法运行语音引擎：{error}"))?;
    let _ = std::fs::remove_file(&wav_path);
    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_transcript(&stderr)
        .ok_or_else(|| format!("转写失败：引擎没有返回文本（退出码 {:?}）", output.status.code()))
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

/// One local dictation attempt: microphone capture on a worker thread, then
/// on-device transcription when the user stops. Mirrors `NariRecording`'s
/// interface so the composer keeps its existing push-to-talk flow.
pub(crate) struct LocalRecording {
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    events: Arc<Mutex<LocalEvents>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LocalRecording {
    pub(crate) fn start_cancellable(cancel: Arc<AtomicBool>) -> Result<Self, VoiceError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(VoiceError::Cancelled);
        }
        let events = Arc::new(Mutex::new(LocalEvents::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_stop = stop.clone();
        let worker_events = events.clone();
        let worker = std::thread::Builder::new()
            .name("pi-voice".into())
            .spawn(move || {
                let mut mic = match jcode_voice::MicrophoneRecording::start_cancellable(
                    worker_cancel.clone(),
                ) {
                    Ok(mic) => mic,
                    Err(error) => {
                        LocalEvents::lock(&worker_events).push(NariEvent::Finished(Err(error)));
                        return;
                    }
                };
                while !worker_stop.load(Ordering::SeqCst) && !worker_cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                let wav = match mic.stop() {
                    Ok(wav) => wav,
                    Err(error) => {
                        LocalEvents::lock(&worker_events).push(NariEvent::Finished(Err(error)));
                        return;
                    }
                };
                if worker_cancel.load(Ordering::SeqCst) {
                    LocalEvents::lock(&worker_events)
                        .push(NariEvent::Finished(Err(VoiceError::Cancelled)));
                    return;
                }
                let model = selected_model();
                let result = ensure_installed(model).and_then(|_| transcribe_wav(&wav, model));
                let mut events = LocalEvents::lock(&worker_events);
                if let Ok(text) = &result {
                    events.push(NariEvent::Transcript(text.clone()));
                }
                events.push(NariEvent::Finished(
                    result.map_err(|_| VoiceError::CaptureFailed),
                ));
            })
            .map_err(|_| VoiceError::CaptureFailed)?;
        Ok(Self {
            stop,
            cancel,
            events,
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
        0.0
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
}
