# copie

A desktop workspace built on the `pi` coding agent: it keeps pi's own agent loop
over `pi --mode rpc` and adds the parts a terminal cannot give you.

- **Panels instead of scrollback** — every session is a panel you place and size
  side by side, with a file/diff sidebar and a Review panel for the edits pi's
  `edit` and `write` tools make.
- **Subagents and swarms** — an opt-in `swarm` tool starts several real child
  pi sessions in parallel under the parent. Each one is a nested sidebar row you
  can message, resume or stop, with bounded reports, a shared task board and a
  cap on concurrent workers.
- **A terminal per project** — selectable shell (Auto, PowerShell, Git Bash,
  Command Prompt), the working directory and Git branch above the prompt.
- **A prompt queue** — prompts sent during a turn are queued, reorderable and
  recallable, and a long bash command moves to the background so the reply is
  not held.
- **Settings that reach pi** — provider catalog, API keys and custom
  OpenAI-compatible providers written in the format pi reads, skills discovered
  and enabled, disabled or deleted in place, voice input, interface language
  (English / 中文), fonts and shortcuts.
- **Rich transcripts** — images, voice input, Mermaid diagrams you can click
  through, HTML previews and PDF pages, all offline.

`copie` is a distinct application from the installed `jcode-desktop`: it uses
its own instance socket/mutex, app id, state directory and config file, so both
can run at the same time.

## Backend design (first milestone)

`Bridge::spawn()` calls `pi_backend::spawn()` instead of starting the jcode
daemon. The UI still speaks the same `Command`/`Update`/`ApiEvent` surface.

- `pi_backend/launch.rs` resolves pi: `PI_DESKTOP_PI` (path to `cli.js`, an
  exe, or `pi.cmd`), else `pi.cmd`/`pi.exe` on `PATH`. `.cmd` shims are mapped
  to the sibling `node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js`
  and run with Node directly (`PI_DESKTOP_NODE` overrides the node binary).
- `pi_backend/rpc.rs` owns one `pi --mode rpc` child per attached session:
  JSONL framing on LF, id-correlated requests, extension dialogs auto-cancelled,
  stderr tail kept for diagnostics, orderly shutdown via stdin close then kill.
- `pi_backend/sessions.rs` reads `<agent-dir>/sessions/--<cwd>--/*.jsonl`
  into the sidebar catalog and converts pi `AgentMessage` values into desktop
  history rows (`user`, `assistant`, `tool` cards, images). `<agent-dir>` is
  copie's own `<state-dir>/agent` (honors `COPIE_AGENT_DIR`), and the harness
  passes it to pi as `PI_CODING_AGENT_DIR`, so the stock `~/.pi/agent` is never
  read or written.
- `pi_backend/mod.rs` bridges commands and events:
  - CreateSession spawns a new pi process in the requested directory, emits
    `SessionCreated`, then `SessionConnected` + `History` + `ModelInfo` +
    `RuntimeInfo` (model picker routes) + `SessionStatus`.
  - Watch resumes the session file with `--session <file>`.
  - Send uses `prompt` (with `streamingBehavior: "steer"` while a run is
    active), Cancel uses `abort`, SetModel maps the picker route to
    `provider` + `modelId`, Rename/Compact/SetEffort map to
    `set_session_name`/`compact`/`set_thinking_level`, Fork uses `clone`.
  - pi events map to `TextDelta`, `ReasoningDelta/Done`, `ToolStart`,
    `ToolInputDelta`, `ToolOutputDelta`, `ToolDone`, `TokenUsage`,
    `TurnStopped`/`TurnDone` (on `agent_settled`), retry phases, compaction
    status, and `SessionRenamed`.
- `crates/copie-desktop-ui/src/panel.rs` history rendering turns restored
  `role = "tool"` rows into tool cards (previously only live events showed
  tools).

## copie identity

- Package/binary: `copie` (`target\debug\copie.exe`), window title `copie`.
- Instance socket/pipe/mutex: `copie*` (no forwarding to `jcode-desktop`).
- App id: `copie`; state dir `~/.copie` on every platform (Windows
  `C:\Users\<user>\.copie`), or `$XDG_STATE_HOME/copie` when that override is
  set; log file `copie.log`. On first launch an existing pre-`~/.copie`
  directory (`%LOCALAPPDATA%\copie` on Windows, `~/.local/state/copie` on
  Linux, `~/Library/Application Support/copie` on macOS, or the older `pi-gui`
  name) is moved into `~/.copie` automatically.
- Config: `COPIE_CONFIG` (fallback `JCODE_DESKTOP_CONFIG`) else
  `<state dir>/config.toml`, written in standalone `[section]` format.
- jcode self-update, install redirect, release check and telemetry are disabled
  (`update_entry::updates_enabled() == false`); `/update` reports unavailable.
- The jcode-desktop changelog panel is not opened on startup, so a fresh launch
  goes straight into the startup draft and creates a pi session.
- The Jcode email sign-in onboarding (with its simulated model demo) is never
  shown at startup, and its settings row is hidden.

## Configuration

Templates only live in the repository:

- `config.example.toml` - copy to `~/.copie/config.toml` and edit there.
- `models.example.json` - template for the pi provider/model file
  (`<state-dir>\agent\models.json`), with placeholder credentials.
- On first launch copie seeds its `<state-dir>\agent` directory once from
  `~/.pi/agent` (`auth.json`, `models.json`, `settings.json` without
  `sessionDir`, `mcp.json`, `trust.json`, `copie-providers.json`, and
  `extensions/`). Sessions are never copied and existing files are never
  overwritten; after that the two agent directories are independent, except
  that every launch checks `~/.pi/agent/models.json` and syncs it over
  `<state-dir>\agent\models.json` whenever its content changed since the last
  sync (local desktop edits survive while the pi file is unchanged).
  Global `~/.agents/skills` is still discovered by pi because it is keyed off
  `HOME`, not the agent directory.

Never commit the real config files. The `.gitignore` excludes local
`config.toml`, `models.json`, `auth.json`, `.env` files, logs and runtime state.

## Terminal shell

Settings has a **Terminal** section with a **Shell for new terminal panels**
row offering **Auto**, **PowerShell**, **Git Bash** and **Command Prompt**.
The choice is saved as `[terminal] shell` in `config.toml`
(`"auto" | "powershell" | "git_bash" | "cmd"`), and a path to any executable
is accepted as a custom shell there.

- **Auto** (the default) starts Git Bash when it is installed — detected from
  `bash.exe` on `PATH`, `%ProgramFiles%\Git\bin\bash.exe`, `%LOCALAPPDATA%\Programs\Git`
  or the install that a `git.exe` on `PATH` belongs to — and otherwise uses the
  PowerShell found on the machine (`pwsh.exe` before `powershell.exe`), then
  `cmd.exe`.
- A choice that is not installed on this machine falls back to Auto, so the
  terminal always opens.
- The row shows which shell the next terminal will start.
- `COPIE_SHELL` / `JCODE_DESKTOP_SHELL` still override the setting for one
  process.
- `crates/copie-desktop-model/src/terminal_shell.rs` owns detection and the
  arguments each shell needs; the terminal host reads it for every new panel,
  so a change takes effect on the next terminal without a restart.

## Interface language

Settings has an **Interface language** row with English (default) and 中文.
The choice is saved as `[appearance] language = "en" | "zh_hans"` in
`config.toml` and applied to every open window. `crates/copie-desktop-ui-core/src/i18n.rs`
holds the string table: English text is the lookup key, so any string without an
entry falls back to English instead of breaking.

## Skills

Settings has a **Skills** section that discovers the skills Pi loads for the
desktop agent: global skills under `<state-dir>/agent/skills`, `~/.agents/skills`
and explicit local paths in the agent's `settings.json`, plus project skills
under `<project>/.pi/skills`, ancestor `.agents/skills` folders up to the
repository root, and explicit project settings paths.

- **Enabled / Disabled** writes Pi's exact `+path` / `-path` override into the
  matching `settings.json` without touching the skill on disk. Global skills use
  `<state-dir>/agent/settings.json`; project skills use
  `<project>/.pi/settings.json`, so they apply to this desktop agent only.
- **Delete** asks for a second confirmation, then removes the skill's folder or
  file from disk and drops settings entries that pointed at it. It refuses
  paths outside the discovered root and protected application or home folders.
- Changing a skill reloads idle sessions through `/copie-reload-runtime`;
  running turns pick the change up on the next session or reload.
- Skills bundled inside Pi packages are not listed here.

## Build and run

From a fresh clone, one bootstrap command downloads everything declared in
`Cargo.lock` and verifies the Windows build prerequisites:

```powershell
.\scripts\bootstrap.ps1
cargo run --bin copie
```

Or manually (Rust 1.101 is installed automatically via `rust-toolchain.toml`;
MSVC Build Tools + Windows SDK must be present):

```powershell
cargo build -p copie -p copie-desktop-ui
.\target\debug\copie.exe
# open a specific pi session directly:
.\target\debug\copie.exe --session=<pi session id>
```

No sibling repository checkout is required: the `jcode-*` crates copie links
against are embedded under `third_party/jcode/`. See
[`docs/BUILDING.md`](docs/BUILDING.md) for the dependency map, proxy, and
optional offline vendoring.

The `.cargo/config.toml` disables the POSIX `rustc-parallel-frontend` wrapper so
plain `cargo` works on Windows.

Tests:

```powershell
cargo test -p copie-desktop-harness pi_backend
# live end-to-end roundtrip against the local pi + model config:
cargo test -p copie-desktop-harness pi_backend -- --include-ignored --nocapture
```

## Built-in subagents and swarm (opt-in)

Settings has **Built-in subagents** and **Swarm mode** toggles, both off by
default, and the same switches live in `config.toml`:

```toml
[agents]
subagents = true
swarm = true
```

When enabled, the main pi session can call the `subagent` tool to start a
child pi session in the background. Each child is a real pi session whose
`parentSession` header points at the parent, so it is persisted like any
other session and shows as a smaller nested row under the parent in the
sidebar with its own status (`working`, `done`, `failed`, and so on). The
main session can steer a child at any time with `subagent_send`, check it
with `subagent_status`, and stop it with `subagent_abort`; the child reports
progress and questions back through `subagent_report`, and its final result
is delivered to the parent automatically. Messages from either direction are
visible in the corresponding session transcript.

When **Swarm mode** is enabled, the main session also gets the `swarm` tool.
It takes a list of tasks and starts one child pi session per task in parallel,
returning their session ids immediately. Each worker appears nested under the
parent like any subagent, reports progress and results the same way, and can
be steered with `subagent_send`, checked with `subagent_status`, or stopped
with `subagent_abort`. Swarm mode can be enabled on its own: the `swarm` tool
and the management tools are available while the single-task `subagent` tool
stays off.

Both toggles take effect on the next turn; no restart is needed.

## Voice input (local, opt-in)

Settings has a **Voice input (on-device)** toggle, off by default. While it is
on, the composer shows the microphone and Settings lists the open-source
models. Each model has a Download button that pulls the engine
(`sherpa-onnx-v1.12.14-win-x64-shared`) and the model archive from the
official `k2-fsa/sherpa-onnx` GitHub release URLs into
`~/.copie/voice`; the model is usable as soon as the download
finishes.

| Model | Languages | Size |
| --- | --- | --- |
| Zipformer Small CTC (default) | Chinese only | 25 MB |
| Paraformer Small | Chinese only | 74 MB |
| SenseVoice Small | Chinese, English, Cantonese, Japanese, Korean | 155 MB |
| Whisper Tiny | Chinese, English and more | 111 MB |

Audio never leaves the computer: recording uses the local microphone and the
model runs through the local `sherpa-onnx` streaming engine, which copie keeps
warm as a helper process (stopped on quit or when voice input is turned off).
For the default streaming model the words stream into the composer itself while
you speak (`Listening…` then `Transcribing…`); the other models transcribe the
finished recording in one shot. Dictation is inserted into the draft for editing
and is never sent automatically: canceling, an empty transcript or a failed
attempt restores the draft you had before. The Jcode Nari cloud voice,
account, cloud, applet, onboarding, changelog and self-dev surfaces were
removed from the UI.

## Known limitations

- The UI still compiles against jcode protocol crates and keeps dormant
  jcode-only code (accounts, cloud, swarm, applets, remote hosts, selfdev,
  terminal panels) whose UI entry points are removed but whose modules still
  build.
- Remote/SSH sessions, fork-with-prompt, rewind, applets, todo tools, and
  slash-command runtime commands are not implemented.
- pi extension dialogs (`select`/`confirm`/`input`/`editor`) are auto-cancelled
  because the desktop has no dialog surface yet.
- Restored history shows tool cards as finished; reasoning blocks are not
  persisted into the restored transcript.
- One pi process per open session; closing a panel (`Unwatch`) stops it.
- Sending a prompt from the real window was verified by hand and by an
  automated OS-keyboard smoke test: the prompt reached pi and the model
  replied.

## License

MIT.
