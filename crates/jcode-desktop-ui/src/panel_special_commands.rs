//! Specialist slash commands. Runtime state always belongs to the selected session.
use super::*;
use jcode_sdk::api::{RuntimeCommand, RuntimeCommandOutput};

#[derive(Debug, PartialEq)]
enum SpecialCommand {
    Runtime(RuntimeCommand, Vec<String>),
    Support,
    Subscribe,
    SwarmPrompt,
    Dictation,
    Jarvis,
    Usage(&'static str),
}

fn parse_special_command(_content: &str) -> Option<SpecialCommand> {
    // pi-gui has no Jcode support, subscription, swarm, dictation or Jarvis
    // commands; every composer command is handled locally.
    None
}

fn percent_encode(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            result.push(char::from(byte));
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

fn support_draft(provider: &str, model: &str) -> (String, String) {
    // Deliberately excludes transcripts, credentials, account identity and file paths.
    let body = format!(
        "Describe your issue:\n\n\n--- Desktop diagnostics ---\nVersion: {}\nBuild: {}\nOS/Arch: {}/{}\nProvider: {}\nModel: {}\n\nPlease review this draft before sending. No conversation text or credentials were included.\n",
        env!("JCODE_DESKTOP_VERSION"),
        env!("JCODE_DESKTOP_BUILD_ID"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        provider,
        model
    );
    let url = format!(
        "mailto:support@jcode.sh?subject=jcode%20Desktop%20support&body={}",
        percent_encode(&body)
    );
    (body, url)
}

/// Materialize the selected prompt only when the user explicitly requests editing.
fn editable_swarm_prompt(working_dir: Option<&str>) -> anyhow::Result<std::path::PathBuf> {
    let global = jcode_base::storage::jcode_dir()?.join("swarm-prompt.md");
    let project = working_dir.map(|dir| std::path::Path::new(dir).join(".jcode/swarm-prompt.md"));
    let path = project
        .filter(|path| std::fs::read_to_string(path).is_ok_and(|text| !text.trim().is_empty()))
        .unwrap_or(global);
    if !path.exists() {
        std::fs::create_dir_all(
            path.parent()
                .ok_or_else(|| {
                    anyhow::anyhow!(crate::i18n::tr("Prompt has no parent directory"))
                })?,
        )?;
        // Never overwrite a prompt another worker/editor created concurrently.
        use std::io::Write;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => file.write_all(jcode_base::prompt::DEFAULT_SWARM_PROMPT.as_bytes())?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

fn persist_review_html(
    html: &str,
    directory: &std::path::Path,
) -> anyhow::Result<std::path::PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::Builder::new()
        .prefix("overnight-review-")
        .suffix(".html")
        .tempfile_in(directory)?;
    file.write_all(html.as_bytes())?;
    let (_, path) = file.keep()?;
    Ok(path)
}

impl Panel {
    pub(super) fn handle_special_command(&mut self, content: &str, cx: &mut Context<Self>) -> bool {
        let Some(command) = parse_special_command(content) else {
            return false;
        };
        if self.is_side_document() || self.preview_state.is_some() {
            self.items.push(Item::Error(
                crate::i18n::tr("Special commands require a regular Desktop session.").into(),
            ));
            cx.notify();
            return true;
        }
        match command {
            SpecialCommand::Runtime(command, args) => self.bridge.send(Command::RuntimeCommand {
                session_id: self.session_id.clone(),
                command,
                args,
            }),
            SpecialCommand::Usage(usage) => self.items.push(Item::Error(usage.into())),
            SpecialCommand::Support => {
                let (body, url) = support_draft(
                    self.provider.as_deref().unwrap_or("unknown"),
                    self.model.as_deref().unwrap_or("unknown"),
                );
                cx.open_url(&url);
                self.items.push(Item::Assistant(crate::i18n::tr_fmt(
                    "Opened a support email draft for `support@jcode.sh`. Nothing was sent. If your mail app did not open, copy this draft:\n\n{}",
                    &[&body],
                )));
            }
            SpecialCommand::Subscribe => {
                // Composer dispatches OpenAccounts before pending-session handling.
                // Direct callers still get useful subscription information, never a charge.
                self.items.push(Item::Assistant(
                    crate::i18n::tr("Subscribe through the native Accounts dialog: choose Jcode, review the plan, then explicitly confirm checkout. `/account` opens that dialog. No checkout or payment was started.")
                        .into(),
                ));
            }
            SpecialCommand::SwarmPrompt => {
                if crate::harness::remote_host(&self.session_id).is_some() {
                    self.items.push(Item::Error(
                        crate::i18n::tr("The active swarm prompt belongs to the remote runtime. Edit `.jcode/swarm-prompt.md` in that remote checkout or `~/.jcode/swarm-prompt.md` on that host. Desktop will not open or change a local file on its behalf.")
                            .into(),
                    ));
                } else {
                    let directory = self.working_dir.clone();
                    let task = cx
                        .background_executor()
                        .spawn(async move { editable_swarm_prompt(directory.as_deref()) });
                    cx.spawn(async move |this, cx| {
                        let result = task.await;
                        let _ = this.update(cx, |panel, cx| {
                            match result {
                                Ok(path) => {
                                    cx.open_url(&format!("file://{}", percent_encode(&path.to_string_lossy())));
                                    panel.items.push(Item::Assistant(crate::i18n::tr_fmt(
                                        "Opened the active swarm prompt: `{}`. Changes apply when new agents load their routing prompt.",
                                        &[&path.display().to_string()],
                                    )));
                                }
                                Err(error) => panel.items.push(Item::Error(crate::i18n::tr_fmt(
                                    "Could not open swarm prompt: {}",
                                    &[&format!("{error:#}")],
                                ))),
                            }
                            cx.notify();
                        });
                    }).detach();
                }
            }
            SpecialCommand::Jarvis => {
                self.toggle_jarvis(cx);
                if self.jarvis_active() {
                    self.items.push(Item::Assistant(
                        crate::i18n::tr("Jarvis mode is on. Speak naturally, requests directed at me are sent automatically and replies are read aloud. Press Ctrl+Shift+J (or `/jarvis`) to stop.")
                            .into(),
                    ));
                }
            }
            SpecialCommand::Dictation => {
                let task = cx.background_executor().spawn(async {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(jcode_voice::dictation::run_configured())
                });
                self.items.push(Item::Assistant(
                    crate::i18n::tr("Running the configured local dictation command. The transcript will be inserted into this composer's draft for review, not submitted automatically.")
                        .into(),
                ));
                cx.spawn(async move |this, cx| {
                    let result: anyhow::Result<jcode_voice::dictation::DictationRun> = task.await;
                    let _ = this.update(cx, |panel, cx| {
                        match result {
                            Ok(run) => panel
                                .input
                                .update(cx, |input, cx| input.append_dictation(&run.text, cx)),
                            Err(error) => panel
                                .items
                                .push(Item::Error(crate::i18n::tr_fmt(
                                    "Dictation failed: {}",
                                    &[&format!("{error:#}")],
                                ))),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        self.stick_to_bottom = true;
        cx.notify();
        true
    }

    /// Extra artifacts are explicit and session-scoped, never ignored or loaded
    /// from a path on the local machine when the result came from a remote host.
    pub(super) fn apply_special_command_artifacts(
        &mut self,
        output: &RuntimeCommandOutput,
        cx: &mut Context<Self>,
    ) {
        if output.session_id != self.session_id {
            return;
        }
        if output.command == RuntimeCommand::Initiatives
            && let Some(payload) = self.latest_todo_payload()
        {
            self.items.push(Item::Todos(payload));
        }
        if output.command == RuntimeCommand::Overnight
            && let Some(html) = output.data.get("html").and_then(serde_json::Value::as_str)
        {
            let html = html.to_owned();
            let task = cx.background_executor().spawn(async move {
                let root = jcode_base::storage::jcode_dir()?.join("generated-reviews");
                persist_review_html(&html, &root)
            });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |panel, cx| {
                    match result {
                        Ok(path) => panel.items.push(Item::Assistant(crate::i18n::tr_fmt(
                            "Saved the full HTML review as a private local artifact: `{}`. It was not opened or executed automatically. Review the source before opening external HTML.",
                            &[&path.display().to_string()],
                        ))),
                        Err(error) => panel.items.push(Item::Error(crate::i18n::tr_fmt(
                            "Could not save the full HTML review: {}. The task review remains visible above.",
                            &[&format!("{error:#}")],
                        ))),
                    }
                    cx.notify();
                });
            }).detach();
        }
        if output.command == RuntimeCommand::Productivity
            && let Some(data) = output
                .data
                .get("image")
                .and_then(|image| image.get("base64"))
                .and_then(serde_json::Value::as_str)
        {
            self.items.push(Item::Image(TranscriptImage::new(
                "image/png".into(),
                data.into(),
                Some(crate::i18n::tr("Productivity dashboard").into()),
            )));
        }
    }
}
