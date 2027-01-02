## What's new

### Unreleased

- The system prompt no longer tells the model that more tools may load: pi appends “Additional tools may be available.” to its `<tools>` section, which models primed on a tool-loading protocol read as “edit/write are not loaded yet” and spin in read-only exploration loops (one session ran 4h50m with 752 bash and 121 read calls, zero `edit`/`write`, while promising to start editing 28 times). The copie extension now rewrites that section to state every listed tool is already loaded and callable, drops hidden tools, and stops pointing the `<docs>` section at pi docs/examples that the packaged app does not ship (covered by the extension headless `prompt-sections` scenario in `crates/copie-desktop-harness/assets/copie-subagents.test.mjs`).

- Hot reloading the UI (Ctrl+R, `--reload-ui`, or a window swap) no longer stops every running session: the harness bridge and its pi workers now live in the native host instead of the reloadable UI generation, so a reload keeps the same bridge and in-flight turns keep streaming with no silent `aborted` stop, and only quitting the process stops the workers (`src/host/resources.rs`, `crates/copie-desktop-api/src/lib.rs`, `crates/copie-desktop-ui/src/workspace.rs`).

- Dragging the sidebar border (or resizing the window) no longer leaks a clipped slice of the neighbouring session into the canvas beside the sidebar: the strip camera now re-anchors the focused panel to the edge it was pinned to when the canvas width changes, instead of reusing a scroll offset computed for the previous width, and panel widths stay proportional to their presets so a 25%/75% row always fits the canvas instead of overflowing by a 320px minimum (covered by `workspace::responsive::resize_reflow_tests::dragging_the_sidebar_never_clips_a_neighbour_beside_it` and `workspace::responsive::resize_reflow_tests::quarter_and_three_quarter_panels_fit_the_canvas_without_overflow`; render with `python3 scripts/screenshot.py target/sidebar-resize.png --panels 4 --theme glass --background-opacity 0.7`).

- Fetching a provider's model list now reads OpenAI-compatible aggregator `modalities.input` capabilities (as returned by the local magpie gateway), so vision models are written to `models.json` as `["text", "image"]` instead of `["text"]`; previously pi downgraded every attached image to `(tool image omitted: model does not support images)`. A later Fetch also repairs existing text-only entries when the provider reports vision while never clearing an explicitly enabled vision flag (covered by `copie-desktop-model` `providers::tests::models_response_parses_aggregator_modalities_input` and `providers::tests::fetching_models_repairs_text_only_capability_but_keeps_explicit_vision`).

- Sidebar session rows now show the time since their last activity on the right of the token line (`just now`, `30s ago`, `12m ago`, `3h ago`, `2d ago`, `1w ago`, `2mo ago`), using the runtime's recorded activity time instead of only the timestamp embedded in older `session_fox_<ms>` ids. The label refreshes on the one-second housekeeping tick when a bucket changes, and the default screenshot fixture now exercises `12m ago` beside `12.0k tok` (covered by `workspace::tests::sidebar_time_prefers_last_activity_over_creation_id`, `workspace::tests::sidebar_time_uses_recorded_activity_for_opaque_pi_ids`, `workspace::tests::sidebar_time_ago_matches_the_tui_picker_buckets`, `workspace::tests::sidebar_time_signature_changes_only_when_a_label_changes` and `workspace::tests::sidebar_time_sits_at_the_right_of_the_token_line`).

- Up and Down in the composer now move the caret one painted row at a time instead of jumping to the start or end of the whole draft: Up keeps the visual column, soft-wrapped rows count as rows, Up on the top row goes to the start of the draft and Down on the last row goes to the end. Ctrl+Up/Down still recalls history, and an open `/command` or model list still steps its highlight (covered by `input::tests::up_and_down_step_one_line_and_stop_at_the_draft_edges` and `input::tests::up_and_down_step_soft_wrapped_rows`).

- The middle agent tier is named **Task Lead** (任务负责人) instead of “Project Lead”. It plans and coordinates workers for one project *or* one complex task, so the old name wrongly implied a large project; Personal → Task Lead → Worker stays the same three-level chain, and the internal role key stays `project` so existing sessions, projects and config keep working. Settings → Agents now exposes the agent-count limits the Bridge enforces: **Max Task Leads per Personal** (no limit by default, or 4/8/16/32), **Direct workers per Personal** (1–4, default 4), and **Workers per Task Lead** (1–4, default 3); the global 12-worker cap stays fixed. `ensure_spawn_allowed` reads those values (`task_leads_per_personal`/`direct_workers_per_personal`/`project_workers`) instead of the old hard-coded 8/4, and the sidebar pill, settings labels, models rows and prompts use the new name (prompt versions moved to `common@v5` / `personal@v15` / `project_lead@v13` / `worker.verify@v4`). Covered by `copie-desktop-ui-core` config, `copie-desktop-ui` settings/sidebar, `copie-desktop-i18n` and `copie-desktop-harness` prompt/RPC tests.

- Project Leads can now pass the structured `TaskBrief` they were meant to pass: `subagent` and `swarm` accept `task_brief` (goal/scope_in/scope_out/acceptance_criteria/refs/test_commands/risk_level; verify/review also acceptance_criteria/diff_refs) and forward it unchanged, the Bridge fills `task_id`/`worker_function` when omitted and renders it into the worker's task segment, and `worker_brief` v2 shows `risk_level` and `test_commands`. `swarm` renders every per-task brief before starting any process, so one malformed brief fails the call without a half-started swarm. `task_dispatch` also accepts `risk_level`/`test_commands`. The Personal prompt now says to resolve vague requests itself into an explicit IntentBrief before dispatching (only product decisions go to the user), and the Project Lead prompt points at structured `task_brief` instead of free-text briefs. Covered by `copie-desktop-harness` prompt/RPC tests and the extension headless `structured-brief`/`task-dispatch` scenarios; prompt versions moved to `personal@v14` / `project_lead@v12` and `worker_brief@v2`.

- Token usage is now metered in billable terms instead of counting cached prompt reads at full price. `usage.rs` (Cost Meter v2) records the `input/output/cacheRead/cacheWrite/reasoning` split, provider-reported cost and derived billable tokens per day, project, task, session and role (cache reads weighted 10%, cache writes 125%, raw totals kept for compatibility; the billable map falls back to raw counters for same-day files written by older builds). Budget warnings and hard stops, `copie_budget` lines and `usage` status now use the billable equivalents and show raw tokens plus cache-hit percentage, so long cached sessions no longer look 10× more expensive than they are. Covered by `usage` tests; the old `total_tokens` budget test was updated to the new basis.

- Dispatched workers can now receive a per-task role overlay and a focused skills list. The dispatching agent (Personal via `task_dispatch`, a Project Lead via `subagent`) may pass `task_prompt` (`{identity, capabilities?, rules?}`, validated to 520 tokens max) which is appended after the fixed role prompt and stored on the worker record for resume, plus `skills` (≤8 names/keywords) which the extension filters the `<available_skills>` catalog down to by role/function while keeping skill bodies on demand (progressive disclosure). The same extension now maintains context: oversized tool results (>8000 chars) spill to `~/.copie/tool-overflow/<session>/<id>.txt` with a head/tail pointer in context, and old tool-result groups (older than 4 turns, >300 chars) become deterministic summaries with command/status/exit code/head-tail lines plus a pointer to their saved full output, cutting worker startup/context cost without an extra model call or losing detail. Covered by `copie-desktop-harness` RPC/prompt tests and two new extension headless scenarios (`skill-filter`, `context-maintenance`).

- The Personal Assistant now routes work in three tiers instead of doing implementation itself: it answers and makes only a one-file micro-edit on its own (the extension blocks a second edited file, a third write to the same file, or any build/test command after an edit), starts a **direct worker** with the new `task_dispatch` tool for a scoped task (no Project Lead; the worker gets a TaskBrief and its own working folder, runs in the background, reports back and can be steered with `subagent_send`), and uses `project_create` + `project_dispatch` for project-level work. `task_dispatch` is Personal-only, requires `goal/scope_in/scope_out/acceptance_criteria/refs` plus `cwd` or `project_id`, caps direct workers at 4 (separate from the 8 project leads and the global 12-worker cap), and shows the worker in its folder's project group. Covered by `copie-desktop-harness` RPC/limit tests and the extension headless `task-dispatch` scenario.

- The composer's model pill now names the serving provider beside the model (for example **Anthropic Opus 4.8**), keeping both in one compact truncated pill with the provider in a quieter tone instead of adding another item to the horizontal row (`python scripts/windows_screenshots.py target/debug/copie.exe target/model-pill-shots --states chat`).

- The floating composer now fully masks the transcript behind it in every theme, including the translucent glass palettes: scrolled-up history and streaming text no longer show through the pill row, the inset below the input or the corners around it, and the pinned prompt at the top of a scrolled conversation masks the rows it covers the same way (render with `python3 scripts/screenshot.py target/composer-mask.png --theme glass --transcript all --background-opacity 0.7 --scroll-up 8`).

- `/clear` in the Personal Assistant now actually clears the conversation and says so: the transcript is emptied immediately and ends with a divider plus “Context cleared by /clear.” instead of the old generic “Requested the session change…” line that left every earlier message on screen. The pi backend also keeps the cleared Personal session personal — it moves `personal.json` (new session id, old id appended, same directory), the live-session marker, the control token and any child/pending ownership to the new id and swaps the panel in place, so `/clear` can no longer drop the Personal Assistant into a plain session in the default directory (covered by `copie-desktop-harness` and `copie-desktop-ui` tests; the notice state needs a live `/clear`, so it stays text-only).

- Switching models while a turn is running now applies to the next prompt instead of only updating the composer label. The desktop sends the switch before any queued or steered message, the pi backend re-asserts the selected model before every prompt (failing the send instead of silently using the old model), and the legacy session worker applies a deferred switch before draining queued input or auto-retrying (covered by `copie-desktop-ui` and `copie-desktop-harness` tests plus the live pi E2E scenario `live_model_switch_during_turn_e2e`).

- A prompt sent while the agent is compacting no longer fails with “message failed: Cannot submit a prompt while compaction is in progress”. The desktop now treats that refusal as backpressure: it holds the prompt, shows **Compacting context** while it waits, and delivers the message automatically once compaction ends (covered by `copie-desktop-harness` tests; the race needs a live compaction, so it stays text-only).

- **Settings → LAN access** opens the same sessions to a phone or tablet on the same network: scanning its QR code opens a mobile page that lists sessions grouped by project exactly like the desktop sidebar, streams the transcript live, and sends prompts that run on this computer. The phone is an ordinary attachment on the local runtime, so input from either side appears on both and replies stream to both. Pairing exchanges a six-digit single-use code for a device token (only its SHA-256 is stored) and only private-network addresses are accepted; the gateway refuses disk, credential, and tool-configuration requests, so file and image previews come from a sandbox rooted at each session's working folder. LAN access is off by default on port 26743, and switching it off closes the port (`python scripts/windows_screenshots.py target/debug/copie.exe target/lan-shots --states lan`; `python scripts/accept-lan.py target/debug/copie.exe target/lan-acceptance` checks the live port, and `--reload` also proves the port is released and re-bound by the reloaded UI).

- Glass themes (Glass, Liquid Glass, Light Glass) keep **every** pane translucent: an unfocused pane no longer collapses into an opaque block, and paints its own tint layer over the desktop instead, so it stays see-through with only a slightly different tone from the focused pane. The shared tint now lives in the tab-row band above the panes rather than underneath them (Windows accumulates destination alpha across painted layers, so a translucent backing layer under a pane made that pane opaque), while the sidebar and the empty workspace keep their single glass layer (render with `python3 scripts/screenshot.py target/glass-panes.png --theme glass --panels 2 --background-opacity 0.6`).

- Local voice input can now use **Zipformer 160 ms (Chinese and English)**, a low-latency streaming model. Its 160 ms audio chunk shows dictated words about four times sooner than the tiny model (measured: a new partial every 0.1–0.3 s instead of every 0.6 s) while still decoding three times faster than real time on CPU, so no GPU is involved. Settings → Voice picks it, states the 134 MB download and heavier CPU cost, and the spaces its word-piece tokens put between Chinese characters are collapsed so the draft reads normally. The speech engine also starts with half the CPU cores — four or six threads measured slower than two and competed with the UI — and names the model architecture so it loads once instead of twice.

- Agent memory now works end to end: explicit “remember this” requests save immediately into the right scope (`USER.md` for global preferences, `RULES.md` for global rules, project memory for project decisions, or `MEMORY.md` when pinned), and changing an entry with the same stable key keeps the old version as `superseded` history instead of overwriting it. Injected memory strips metadata and skips deprecated, superseded or expired entries. Compaction summaries deterministically capture “facts to save” and “promotion candidates” without an extra model call; search results are capped per turn, rank by confidence/usage/feedback as well as keyword matches (including body details beyond the summary and `as_of_ms` point-in-time queries), a small per-turn automatic recall section surfaces relevant topic/project memories for the current prompt (≤320 tokens, separate from the stable core section and disableable with `[agents] memory_auto_recall = false`) with deterministic bilingual synonym expansion tuned against a reusable Copie recall evaluation fixture (v2: 35 entries, 29 queries, token-boundary ASCII matching, own-project ranking preference and strict isolation/negative checks), the Personal Assistant's project ledger now includes each active project's goal and latest summary, and saved entries start with source-aware confidence (user-confirmed 0.9, Personal 0.7, Project Lead 0.6), usage counters persist, archives redact secrets and stay bounded, and the Personal Assistant can search across every project’s topics and progress summaries. Secrets checks cover JWT/URL credentials and common provider tokens, control/bidi characters are rejected, and a read-only `memory_doctor` reports malformed metadata, duplicate ids, broken supersede links and stale indexes. A deterministic `memory_consolidate` tool runs a zero-LLM dry-run (or `apply=true`) to expire stale entries and pending candidates with backups/audit and a reversible restore path. Promotion conflicts now carry the new proposal and can be resolved explicitly with `resolution="replace"` (old entry marked superseded, history kept) or by editing the candidate key/title/tags. Settings → Agents now exposes the **Automatic memory recall** switch and a read-only **Memory health** summary (issue count, scanned entries, pending candidates). Worker reports may carry up to two memory suggestions for their parent to review, and agent prompts now include a memory gate plus concise-output/thinking discipline.
- Settings → Providers now ships a curated preset list of 14 common providers instead of 44 long-tail presets. OpenAI, Anthropic, Google, DeepSeek, OpenRouter, xAI, Groq, Mistral, Moonshot/Kimi, Z.AI, MiniMax, GitHub Copilot, OpenAI Codex, and Kimi For Coding remain built in; other OpenAI- or Anthropic-compatible APIs are added with **Add custom provider**, and the list footer now points there.
- Settings opens in a larger 1120×760 dialog with roomier navigation and content padding. Settings → Providers uses a wider list/detail split, larger controls and typography, card-styled API-key and remove-provider sections, and a dedicated inline confirmation panel for deleting custom providers.
- Agent-to-agent reports now follow the delivery policy for live sessions too: progress and notice reports wait in the parent's pending queue instead of starting a turn on an idle parent, progress updates replace older queued progress, and multiple queued reports are delivered as one batch when the parent is next opened or messaged. Settings → Agents values for **Compact at (%)**, **Clarify rounds**, and **Clarify timeout** now actually take effect (the extension reads the configured compaction threshold, clarify rounds use the configured limit, and expired questions time out and release the waiting project).
- Token usage is now persisted per day under `~/.copie/usage/` and shown to Personal and Project Leads as a short `copie_budget` context line. Settings → Agents adds **Project daily token budget** (Off by default; 100k–1M choices): at 80% the budget line warns and at 100% new automatic dispatches and worker spawns are refused with `E_BUDGET` while results and questions still reach the parent.
- Parallel sessions sharing a project tree now get advisory file-activity notices: before an edit/write the session sees which peer recently changed the same file, and a successful change notifies that peer (running sessions receive a steer notice, idle ones a queued notice). Settings → Agents adds **Parallel session notices** (on by default) and injects a short `copie_parallel` context section listing peers and their last edit.
- Editing or writing the same file from two sessions at once no longer races: the `edit`/`write` tool takes a short exclusive write lease from the Bridge before it runs (first come, first served), a second writer waits behind the first for up to 10 seconds and then continues with a notice instead of hanging, and a write based on a file another session changed after this session last read it is refused until the model re-reads it (the model gets the changed-by line as the tool error). Only the time a single tool call runs is leased, so an idle session never holds a file; a lease lapses after 60 seconds if the holder dies, and a session ending releases whatever it held. Covered by `copie-desktop-harness` coordination/RPC tests and the extension headless scenarios.
- Settings → Agents adds **Compaction mode** (**Summary** default, or **Fresh window**): Fresh window compacts without an LLM call by writing a deterministic handoff summary (last request, latest update, touched files, previous checkpoint) and starting a new context window. **Task token budget** (Off by default; 50k–500k choices) tracks usage per dispatched task: at 80% the budget line asks the task to converge and at 100% new workers for that task are refused with `E_BUDGET`; worker sessions now also receive `copie_budget` and `copie_parallel`.

- Settings → Agents can bind a model to each agent tier — Personal Assistant, Project Lead, and Workers — from the enabled, configured models. Leaving a tier on Default keeps every agent on the same current model, so single-model setups are unchanged. Bound models apply to new and resumed sessions and to running sessions on their next turn; a model that was later disabled or removed falls back to the current model instead of breaking session startup. Agent prompts also now let the Personal Assistant handle small tasks directly and let a Project Lead self-execute tiny low-risk tasks (defaulting to one worker unless parallel work pays for the extra startup), shortening the chain for small requests.
- Renaming a provider or model in Settings → Providers now updates the provider name under the composer input and the `/model` picker headers, and clearing a display name restores the default. Provider settings also gain All / Configured / Custom list filters, a wider dialog, an unsaved-changes indicator, a Refresh action, delete confirmation, capped model lists with Show all, editable optional model fields, and Fetch that preserves hand-edited names and metadata. The OAuth sign-in command now uses the same bundled pi runtime the desktop launches.

- Settings → Terminal now has separate **Terminal panel shell** and **Agent shell** choices. Agent commands honor the selected shell (including a configured Git Bash path), expose only the matching shell tool (`bash` or `powershell`) to the agent, and pick up changes in already-open sessions before their next turn instead of silently falling back to PowerShell.

- The Personal Assistant keeps the full normal agent toolset (file read/search/edit/write, shell and background commands, MCP and skills) instead of being hard-limited to read-only tools. Its default role — complete the user's intent and route work to the right project lead — is now a prompt-level soft constraint, and `project_dispatch` requires a structured IntentBrief so the project lead receives a self-contained requirement.

- Agent replies are shorter by construction, not by asking for brevity: the shared prompt replaced the self-contradicting “结论先行、结构化、简洁” with a checkable shape (one paragraph by default, at most five list items, no multi-level headings) while keeping the “expand when the user asks for detail” escape, so evidence requirements and concision no longer pull against each other. Agent-to-agent reports over 4000 characters now keep both ends with an exact omitted-character count instead of dropping the head, so a parent still sees the worker's conclusion before the deviations (covered by `copie-desktop-harness` tests; the golden prompt hash moved to `common@v4`).

- A worker's function is now a bias rather than a permission, and it is finally reachable from the tool that creates workers: `subagent` and `swarm` accept an optional `worker_function` (`dev`/`verify`/`review`/`research`/`docs`/`general`) which selects the focus segment of the prompt and the sidebar tint, while every worker keeps the full toolset. Until now those tools forwarded only a task and a label, so every worker ran as `general` with a write-capable toolset and one prompt segment (every recorded worker on this machine was `worker_function=general`, `task_brief=None`, `prompt_version=…worker.general@v2`); the review/verify/research prompt segments and the read-only narrowing existed but never reached a running session. Because a review worker that cannot edit cannot fix the one-line bug it just reproduced, the hard `edit`/`write` denial for those three functions is gone: their segments now say **默认只读** and ask for a minimal diff when code really has to change. Test evidence follows the same rule: a `result` owes `test_evidence` and `test_integrity` when the turn actually changed files (an edit seen in the coordination table, or the worker's own `code_changed` declaration), not when its label looks like code work, so a read-only investigation no longer has to invent a command while a review worker that patched a bug is still held to the full bar. Covered by `copie-desktop-harness` unit tests, the extension roundtrip scenarios (`worker-tools`, `integrity-checks`) and a new live two-worker scenario `multi_worker_bias`, which runs a `dev` worker and a `research` worker on different jobs and checks each one's function, prompt version and evidence-free report.

### copie 0.9.4

- Editing or resending a prompt after a failed turn no longer shows a false "pi did not rewind the session" error when the session was compacted: the rewind now verifies that pi moved the active leaf to the prompt's parent instead of comparing current-context user message counts, and it picks the prompt from the active branch so earlier rewinds cannot shift the numbering.

- Images returned by pi tools, such as a screenshot or reading an image file, now appear inline in the conversation right after their tool row while the turn is still running, instead of staying hidden until the session is reopened and then collecting at the end of the transcript.

- The composer input background is opaque again in glass themes and at any background-opacity setting, so transcript rows scrolling behind the floating composer can no longer show through the input field.

- Image annotations now draw the numbered colored boxes onto a lossless PNG copy of the sent image and include a one-line legend explaining that the borders are user-added marks with percentages measured from the top-left corner, so the model sees the marked region directly instead of reconstructing it from text coordinates alone.

- Model picker rows no longer say "Usage history unavailable" under every model on the pi backend. Usage metadata is now derived from the persisted pi session responses, counting each user turn once per serving route and refreshing the catalog after a turn settles, so used models show their tracked turns and last-used time and unused models say "No recorded usage yet".

- Renamed the project-owned workspace crates, hot-reload plugin ABI symbol and macOS updater bridge from `jcode-desktop-*`/`jcode_*` to `copie-desktop-*`/`copie_*`; external `jcode` SDK crates, runtime protocol, paths and environment variables remain unchanged for compatibility.
- Rebranded legacy Jcode strings in the desktop app: visible window, menu, account, update, diagnostics, bundled applet and packaging copy, terminal identity and internal thread/temp names now read copie. Runtime account and login payloads still identify the subscription as `jcode`; their displayed labels are normalized to copie at the desktop boundary. External service identifiers (jcode.sh URLs, Jcode CLI/companion paths, .jcode paths, JCODE_* environment variables, applet/plugin protocol names, updater archive protocol) stay unchanged for compatibility.

- Startup no longer shows the top-right “Jcode Desktop is in beta testing” notification with its countdown; the workspace opens directly.
- Manual context compaction now shows its activity immediately: the transcript tail shows a loading indicator beside “Compacting context”, the sidebar session row shows its loading mark, and prompts typed while compaction runs wait in the queue and send when it finishes instead of appearing to disappear.
- Editing or resending a sent prompt now puts its attached images and videos back in the composer (and on the resent turn) instead of only recalling the text.
- A queued prompt above the composer no longer breaks the glass edge: the attached input's flowing outline now runs cleanly down both sides and around the bottom instead of cutting a diagonal chord across the box, and the queue shares the composer's translucent surface in glass themes (render with `python3 scripts/screenshot.py --theme liquid-glass --transcript streaming --queue-preview`).
- Light Glass / 亮色玻璃 now uses a bright pure-white body (neutral gray ink and borders, no warm yellow cast) with the same partial transparency instead of the warm beige tint; the background opacity setting now reaches fully opaque at 100% for the glass themes too, and the glass window uses plain transparency instead of the tinted acrylic backdrop (render with `python3 scripts/screenshot.py --theme light-glass`).

### copie 0.9.3

- Glass themes (Glass, Liquid Glass, Light Glass) now give the composer box a flowing light edge: a top-lit accent ring that clearly separates the input from the glass around it, a soft halo, and a highlight band that glides across the edge with a fainter band trailing it (held still when reduced motion is on). The edge strengthens while the composer is focused and stays out of the way in every other theme.

### copie 0.9.2

- Clicking anywhere outside the composer now dismisses the slash-command panel — the command palette, the `/model` list and the effort list — and clears the command from the input, instead of leaving the panel open until the command is deleted by hand. Toggling the model or effort pill still closes its own list, and a draft stashed by either pill comes back when the panel closes this way.
- The Personal Agent is now the fixed session at the top of the sidebar. It opens at startup when enabled (Settings → Agents, on by default), pins alone with no child rows and no project group, and has its own **Change Personal Agent directory** action on the row's hover strip: the in-app folder picker forks it into the chosen folder, replaces the open panel in place, and leaves the previous session in history as an ordinary row. Every Project Lead it dispatches roots its own project group with a role color, wash and text pill instead of nesting under Personal, its workers nest underneath with a color and pill per function (Dev, Verify, Research, Review, Docs, General), and projects created by an agent carry an **Agent created** header treatment distinct from your own projects. Settings → Agents now also has switches for **Background wake** and the assistant limits (workers per project 1–4, clarify rounds 1–3, clarify timeout, compact percentage), all saved to `[agents]` in `config.toml`.
- copie now keeps its state in `~/.copie` on every platform instead of `%LOCALAPPDATA%\copie` (or the XDG state directory), so `config.toml`, `agent/` sessions and provider config, `extensions/`, `voice/`, the log and crash-recovery files all live in one home-directory folder like other CLI agents. On first launch an existing old directory is migrated automatically (moved, or copied and then removed if a running process blocks the rename) and `COPIE_CONFIG`, `COPIE_AGENT_DIR` and `XDG_STATE_HOME` overrides still apply.
- Settings now actually persist across restarts. The interface language was written to a `[desktop.appearance]` section that copie's standalone config never reads, so it always reverted to English; it now saves to `[appearance] language` like the rest. The workspace minimap and the "show pressed shortcuts" switch were only in-memory window state and now save to `[workspace] minimap` and `[workspace] showcase_keys`.
- Provider settings no longer show a hardcoded list of models: a provider starts with only the models you fetched or added yourself, and **Fetch** really calls the provider's `/models` endpoint, shows a loading state, saves what it returns, and reports authentication, bad-address and network failures separately. Provider details and the provider list scroll inside the settings dialog instead of being clipped by its border.
- Adding a custom provider now works in one pass: **Fetch** next to the model ids calls the provider's `/models` endpoint with the form's Base URL, API type and key before the provider is saved, lists what it returns underneath with a search box and per-model switches, **Select all** / **Invert selection** shortcuts, and **Add provider** keeps the ticked models alongside any typed ids. **Test** sends one tiny completion request to the endpoint and model and reports success with latency or the exact failure, and an **Enable provider** switch decides whether the new provider is active right away or saved paused. Saved providers get the same **Test** button next to **Fetch** in their Models header.

- New **Light Glass / 亮色玻璃** theme: the light, warm-white counterpart of the dark Glass palette (cool blue Liquid Glass stays as its own option). Sidebar, panels, composer, tool cards, code blocks, inputs, quotes, tables, selections and the settings dialog all use one translucent milky glass layer with dark ink, so text keeps 4.5:1 contrast over both a white and a black desktop.

- New **Liquid Glass / 液态玻璃** theme: a light, cool-tinted glass palette where the sidebar, panels, settings dialog, buttons, inputs, chat options and code blocks all use translucent tinted surfaces over the compositor-blurred window instead of opaque white blocks, with readable ink and tinted inline code, quotes, selections and diffs. Blur stays on the window background; inner controls only layer tint.

- The frosted glass themes (Glass and Liquid Glass, and any theme with background opacity below 100%) now paint one glass layer on the sidebar and the canvas column in the default folder-tab layout, so the sidebar no longer shows the raw desktop behind white text and the left and right sides share the same tint. The focused pane sits on that layer instead of stacking a second translucent surface (Windows accumulates destination alpha across layers), unfocused panes composite over it opaquely, and the glass surface alphas are high enough that primary and secondary text keep 4.5:1 contrast over a white or black desktop.

- Release packages now ship the pi coding agent and Node, so copie works on a machine with neither installed. copie starts the bundled pi next to its executable before falling back to `PI_DESKTOP_PI` or pi on `PATH`; the bundle keeps only pi's 11 MB `dist/bundle`, the jiti loader and the 2.2 MB photon-node image resizer instead of the whole 153 MB npm package.
- Release builds are smaller: the desktop binary is linked with thin LTO, one codegen unit per crate and stripped symbols (no panic-abort), and packages are compressed with deflate level 9 and `gzip -9`.

### Jcode Desktop 0.9.1

- Clicking a bash tool row in a conversation now expands it downward to show the command and its result. While the command is still running, the expanded row shows only the command and hides any partial output.
- The background opacity slider now really sets how much of the desktop shows through the window. Windows blends each painted layer's alpha on top of the last, so the window root, panel, sidebar and header each used to stack their own translucent fill until the window saturated back to opaque and the desktop was baked into the panel colour; now the window root stays clear, those surfaces carry the slider's value once each, and code blocks, inputs and cards stay opaque. Text keeps its full contrast at every opacity instead of fading with the background.
- The inline form for naming a new worktree now has a close button in its top right corner, so it can be dismissed with the mouse as well as Escape.
- On Windows, opening copie no longer pops up a console window: the local speech engine warmed at startup, its archive extractor, and an interactive rebuild all start hidden.
- Quick clicks on a session tab in another workspace now stay in that session. Panel focus is reconciled every frame so the highlight follows typing, and the panel that was just left could grab keyboard focus back as the switch settled, dragging the highlight straight back to the previous session; that outdated focus grab is now ignored for a moment after a deliberate switch.
- Clicking the context ring in the composer now opens a context panel with the usage percentage and tokens, per-session context window choices (Auto, 200K, 400K, 1M or a custom value), the 80% auto-compaction threshold, the images in the conversation with a keep-recent limit, and a **Compact now** action. The window and image limit persist per session, and the pi extension prunes older images and triggers auto-compaction at 80%.
- The sidebar session names now have their own font size: Settings → Appearance has a **Sidebar font size** row (8 to 20, Restore default), and Ctrl+wheel while the pointer is over the sidebar steps it half a point at a time. Project titles, checkout labels and the small detail lines scale with it, and a project title always sits two points above the session names beneath it so the grouping reads first.
- Scrolling the mouse wheel over the pinned prompt at the top of a conversation now steps back through earlier prompts, with the turn number on the left following along. Earlier turns show in plain dimmed paper instead of the running turn's tint, the switch rolls in vertically, and leaving the header returns to the running turn.
- Settings now has a **Skills** section. It discovers skills from the desktop agent's own folders (the global `~/.agents/skills` and agent skills folders, plus explicit local skill paths in settings) and from the current project (`.pi/skills`, ancestor `.agents/skills`, and project setting paths), grouped by scope with name, description, source and path. **Enabled / Disabled** writes Pi's exact `+`/`-` override to the matching settings file and leaves the files on disk, while **Delete** asks for a second confirmation, removes the skill folder or file from disk, and cleans up settings references. Idle sessions reload immediately; running turns pick the change up on their next session.
- A user prompt in the conversation now stops at 18% of the window height and ellipsizes the rest, instead of pushing the reply out of view with a long or CJK paragraph. Hovering the prompt shows it in full, and moving the pointer away collapses it back.
- Sending a message while a bash command is still running now gets an answer right away: the command moves to the background instead of holding the reply, its result arrives in a follow-up message, and it keeps running until it exits or the session closes. A command stays attached to its session when the session ends, unless the call is marked `keep_running` because the user asked to keep it or stopping it would break work that must survive.
- The context ring in the composer now drops to the compacted size as soon as compaction is applied, instead of staying red until the next reply reports usage.
- Settings now has a **Terminal** section that picks the shell new terminal panels start: Auto (the default), PowerShell, Git Bash or Command Prompt, plus a custom executable path through `[terminal] shell` in `config.toml`. Auto starts Git Bash when it is installed and PowerShell otherwise, an unavailable choice falls back to Auto instead of leaving the terminal broken, and the row names the shell the next terminal will use.
- The highlighted session row in the sidebar no longer blinks. Its raised sheet is now painted inside the sidebar's own retained subtree, so a workspace repaint that reuses the sidebar no longer clears the measured tab bounds before they are drawn again.
- Edits and file writes made by pi's `edit` and `write` tools now show up as a diff on the tool card and in the Review panel. pi sends `path` with `oldText`/`newText` edits, and the diff parser now understands both that shape and the original `file_path`/`old_string`/`new_string` one, so changed files appear with their +/- lines instead of a plain tool row.
- When a pi extension asks a question the desktop cannot display yet (confirm, select, input or editor), the conversation now shows a copyable notice naming the request and explaining that it was cancelled automatically, instead of the agent silently giving up with no trace.
- Check for Updates…, the version pill and `/update` now query the copie GitHub Releases instead of reporting that updates are unavailable. They show a checking state, confirm when the build is up to date, and when a newer release exists offer a Download action that opens its release page in the browser.
- On Windows, Ctrl+N opens a new session panel, Ctrl+T opens a terminal and Ctrl+Shift+O opens a folder, alongside the existing Ctrl+Tab, Ctrl+B and Ctrl+Shift+W shortcuts. Super-key bindings are unchanged.
- Clearer messages: a missing pi install now explains how to install it and restart copie, and the context-usage placeholder says the current model did not report context usage.
- Saving a provider API key in Settings → Providers now writes Pi's `auth.json` format (a flat map keyed by provider id). Previously the key was nested under a `providers` object that Pi ignores, so a key saved in the desktop never reached Pi and the provider stayed unusable. Keys already saved in the old layout are read and migrated automatically, and keys written by Pi now show as configured in the settings page.
- On Windows, sessions in a linked Git worktree now group under their repository's project in the sidebar instead of appearing as a separate project, and creating a new worktree from the sidebar works instead of failing with "not present in Git's worktree list".
- Bundled applets now find a working Python interpreter on Windows, where `python3` is only an unusable Store alias, so their local providers start again.
- Terminal opens PowerShell by default on Windows and now shows its working directory and Git branch above a frosted glass surface with a thin blinking caret, a refined monospace font, and Tab completion for commands and paths. Its tab close pill now reliably dismisses the panel.
- Provider errors that pi retries automatically no longer leave a red error box in the conversation, and error cards no longer tell you to log in or switch models or open the Jcode login dialog. They show a plain summary with Copy and, when retrying makes sense, Resume.
- Hovering an overlapping session tab now keeps it on top as the pointer reaches its right edge, so its rename and close buttons stay visible and clickable instead of the neighbouring tab taking over.
- In chat mode the sidebar's top Thread pill is now Terminal (终端). It opens a new terminal tab to the right in the focused local project's directory, and keeps the launch directory as a fallback when the focused panel is remote or has no project.
- Settings → Appearance now sets the shared transcript font size from 9 to 24, and Ctrl+wheel over a chat resizes just that session with a brief size badge. Chats without an override keep following the shared default.
- Built-in subagents are available behind an off-by-default **Built-in subagents** setting. The main pi session can start real child pi sessions, message them at any time, and receive their progress and final results; children appear as smaller nested rows under the parent session in the sidebar and can be resumed or opened like any other session.
- Swarm mode is a second off-by-default setting. It adds a `swarm` tool that starts several child pi sessions in parallel under the parent session; each worker is visible in the sidebar and can be messaged, checked, or stopped like a subagent.
- Subagents and swarm are safer: reports are bounded with full text in `subagent_status`, child sessions cannot start nested subagents, concurrent workers are capped, aborted or crashed workers are terminated and reported, pending reports survive restarts, and swarm workers share a persisted task board.
- The project folder picker now lists every Windows drive, navigates folders with mouse clicks, lets you select a folder directly from its row, and shows a clear error for paths that do not exist.
- The project folder picker now includes directory symlinks and Windows junctions, so linked folders such as Documents and Settings or mapped project folders appear when browsing a drive.
- On Windows, the project folder picker also lists dot-prefixed folders such as .git and .cargo instead of hiding them.
- The project folder picker scrolls reliably in both directions with the mouse wheel and touchpad; the open-folder dialog also keeps scroll input from reaching the chat panel underneath.
- Close an idle local chat from your linked phone without archiving it. Desktop keeps the chat open if you have a draft, queued message, voice input or work in progress.
- HTML previews now use light or dark ink styling with bundled offline fonts. Choose **CSS → Original** to remove the preset.
- Click a node or line in a Mermaid flowchart to highlight connections, copy a label, or zoom in without leaving the conversation. Labels wrap to fit narrow panels.
- Settings now has an interface language switch. English stays the default and 中文 is available; the choice is saved to your config and applied to every open window, including menus, panels, status messages and update diagnostics.
- Settings now opens as a centered floating window with categorized navigation for workspace, appearance, language, shortcuts, sound, voice and agents. Every existing setting stays available, and Escape, the Close button or the backdrop returns to the previous view.

### Jcode Desktop 0.9.0

#### Fixes

- Waiting for a background task or worker no longer adds red “Auto-poke skipped” errors to your chat. Run `/poke` to see a brief status. Sign-in requests and other blockers still appear.

#### Highlights

- Run `/desktop` in a connected Jcode terminal to open the same live conversation in Desktop, even before it’s saved. Prompts, replies, and follow-up instructions appear in both windows.
- If Desktop loses its connection to the terminal’s server, it waits to reconnect instead of opening a copy of the chat. Unsent prompts stay in the window.

## Previous releases

### Jcode Desktop 0.8.2

#### Fixes

- Recent chats return to the sidebar after a restart or update, even while the local server is starting. When history is missing, Desktop restores up to 30 chats, with pinned chats first.
- If Desktop reconnects a conversation after the server loses track of it, the visible transcript keeps its title instead of showing a session ID.
- On macOS, reopening Desktop brings back a missing menu bar session counter even if the local server is still running. Your menu bar preference is respected.
- A temporary failure to verify model access no longer switches you to a different model. If retries run out, use Resume to continue on the same model.

#### Improvements

- The pinned task list shows your goal and progress in a compact view. You can select and copy the goal text.

### Jcode Desktop 0.8.1

#### Highlights

- Open `/graphvis` to see which swarm workers are busy, what they’re waiting for, and how messages move between them. Replay a saved session’s activity in five seconds.
- Interact with sandboxed HTML previews directly in the conversation on supported Linux desktops. Previews follow your theme and show just the content. Right-click for controls.

#### Improvements

- Queued prompts appear as numbered message bubbles above the composer, continuing the conversation’s numbering.
- Voice errors now explain what to try next, and Desktop shows when it’s retrying a local connection.

#### Fixes

- Restored FreeBSD builds by enabling the process check used to stop background helpers safely.
- Desktop checks every window before restarting and recovers when the local daemon fails to start.
- Opening more windows no longer accumulates duplicate keyboard shortcuts.

### Jcode Desktop 0.7.4

#### Fixes

- Fixed a memory leak in long-running windows. Images from transcripts, previews, applets, and PDFs stayed in memory and on the GPU forever, which could reach several gigabytes after a day. Images that have been off screen for a while are now released and reload when you scroll back to them.

### Jcode Desktop 0.7.3

#### Fixes

- Sidebar sessions no longer disappear after restarting or updating the app. Past sessions are saved with the window, and windows saved by older releases get their recent sessions back.

### Jcode Desktop 0.7.2

A more fluid workspace, native recovery controls, and faster cloud chats.

#### Highlights

- Resume interrupted turns with a native Resume action. Provider recovery explains the proposed route and context size before you confirm a model switch.
- Open a managed cloud chat directly from the sidebar cloud destination. On Linux, macOS, and FreeBSD, a ready cloud API connection makes the next panel open without repeating authorization or connection setup.
- Switch a panel's folder from its location pill, or open a pasted session ID directly from the resume picker with Enter.

#### Improvements

- Workspace chrome is unified, version details live in the footer, and wide conversations use a centered transcript with a responsive composer.
- Rounded session tabs keep hover and click targets stable. Switching workspace rows pans vertically, and a lone chat regains the full canvas width.
- The composer shows the authoritative serving account. Reading no longer requires composer focus, and typing returns focus to the active chat.
- Large streaming transcripts and crash recovery use less allocation churn, with shared edit previews and coalesced runtime catalog updates.
- KV cache miss notices render as a compact one-line footer under the response instead of a large transcript bubble.

#### Fixes

- Retry cancellation and exhausted retries offer actionable recovery. A failure being retried no longer appears as a stopped response.
- Restored history preserves tool cards, and failed history loads retry without blocking the session. Fatal protocol errors stop reconnect loops.
- Desktop settings save even when unrelated configuration sections are invalid.
- Sidebar past sessions are scoped to the current window. Menu controls remain clickable, including beside the Windows caption drag region.
- Panel activation, keyboard input, and transcript following stay in sync, including when pinned todo cards resize.

Downloads are available at https://jcode.sh/desktop after all platform builds and public download checks pass.

### Jcode Desktop 0.6.5

Past sessions are back in the sidebar.

#### Fixes

- The sidebar lists every past session again instead of hiding older ones behind Show past sessions. Past sessions sit below live ones with dimmer titles.
- Windows finds and starts the bundled harness bridge automatically, recovers dropped named-pipe connections, and restores the existing window when the app is reopened.
- Windows cold starts launch exactly one harness bridge. A reconnect during startup no longer spawns a duplicate.

Downloads are available at https://jcode.sh/desktop after all platform builds and public download checks pass.

### Jcode Desktop 0.6.1

A project-first sidebar, connected transcript selections, and a calmer workspace with native workflow commands. This is the first public release in this line, following a runtime packaging fix.

#### Themes

- A redesigned sidebar keeps projects and live sessions within reach, with a stable project dock and user-created chat collections.
- Transcript selections form continuous connected blocks, including text across edit tool cards.
- Native slash commands and adaptive response cards keep more agent workflows inside Desktop.

#### Highlights

- Reveal the compact sidebar with Super+B. Connected Desktop sessions appear as live, and session rows show todo progress instead of a working timer.
- Older sessions are hidden by default. Keep up to five recently closed chats within reach for 30 minutes, or use Show past sessions to browse the full history.
- The Chat section menu is a single compact icon, and zero-line diff counters are omitted from session rows.
- Group chats into your own collections without changing their project.
- Select and copy transcript text across edit tool cards without disconnected highlight fragments.
- Use Desktop slash commands for account selection, usage resets, and agent workflows through native UI and runtime APIs.
- Update Desktop in place on Linux, FreeBSD, and Windows. The version pill checks for updates and shows progress and results inline.

#### Improvements

- Pinned todos stay expanded and show intent, goal gates, and confidence, with compact single-line status rows and hover explanations.
- Streaming text settles in calmer blocks, with a steady activity spinner and smoother scrolling. Scrolled-up history passes beneath a frosted composer.
- Tabs show progress fills and an unseen-completion glow. Horizontal workspace scrolling snaps to the nearest panel.
- Onboarding offers detected email choices, inline sign-in, and a folded theme picker with Pure Black as the default.
- Error notices are shorter and calmer, with a Copy pill for full diagnostic details.
- Account sections move by dragging, reducing accidental rearrangement.

#### Fixes

- Native release builds use a compatible, immutable Jcode runtime with every required Desktop dependency and SDK API.
- Project dock entries stay stable while sessions spawn, and connected sessions no longer appear as past sessions.
- Queued prompts resume correctly after automatic retries, and replayed reconnect notices coalesce across usage footers.
- Windows launches avoid stray console windows and reuse a single application instance.
- Hot reload refuses UI builds with incompatible shared state types rather than risking a crash.
- macOS update checks wait for Sparkle to extract and validate the downloaded update.

Downloads are available at https://jcode.sh/desktop after all platform builds and public download checks pass.

### Jcode Desktop 0.5.1

An account menu, drag and drop, self-healing turns, and a faster workspace. This is the first public build of the 0.5 line, since 0.5.0 never cleared its FreeBSD release gate.

#### Themes

- An in-app account menu from the sidebar account pill, with usage, monthly limit, billing, and plan changes in place.
- Drag files into a chat, and turns that fail transiently continue on their own.
- A faster workspace: retained GPUI rendering, smoother transcript streaming, and much less work per frame.

#### Highlights

- Upgrade plans through Stripe Checkout, which detects the new plan automatically, and sign in again instead of signing out.
- Move a running tool to the background with Alt+B, Ctrl+B, or a Background pill.
- Pin sessions from the sidebar. Running sessions show a live working timer, and hovering swaps the spinner for pin and close.
- Composer example prompts are personalized from the open todos of closed sessions, skipping blocked and wrap-up items.
- A native-feeling Windows caption that shares the tab row.

#### Improvements

- Panel status and build info move into the composer pill row, removing the bottom bar. Fresh sessions start with a single-row composer.
- Subscription limits live in the method pill hover card instead of the composer row.
- Switching providers picks their newest flagship model, not the alphabetically first route.
- The sidebar keeps the account pill pinned to the bottom, shows the Jcode account instead of a provider login, and hides its email by default.
- The change review file tree is restyled like lazygit.
- Clicking the version pill checks for and applies updates. Hot reloads keep your place.

#### Fixes

- CJK IME composition no longer crashes Desktop.
- Older macOS builds auto-update again.
- A new thinking block starts when reasoning resumes after streamed text.
- The transcript tail glides smoothly for every kind of growth, including very fast streams.
- Windows uses an 8 MiB main-thread stack.
- The welcome screen uses the same docked composer size as a chat.
- FreeBSD builds again. The opt-in codemode tool is unavailable there.

Downloads are available at https://jcode.sh/desktop after all platform builds and public download checks pass.

### Jcode Desktop 0.4.0

Applets, a multi-account workspace, and a smoother composer

#### Themes

- Applets: sandboxed custom UI that agents and bundled integrations can place inline, in panels, as overlays, or as tool call cards.
- Accounts become a first-class workspace, with every login, its limits and usage, auto-switch ordering, and banked resets in one place.
- A redesigned composer, sidebar, and model picker built from pills, with smoother streaming text and less UI-thread work.

#### Highlights

- Bundled Gmail, GitHub issues and pull requests, and Google Sheets applets, plus native cards for Gmail and GitHub MCP tool calls.
- Account rows show limits, usage, and names. Drag logins between Auto-switch and Manual, test them live, add more OAuth accounts, and redeem banked resets.
- Model picker with maker logos, auth pills, and typo-tolerant ranked search. The method pill switches providers inline.
- Jcode Cloud sessions use your local model, logins, and voice, and show where they run.
- Onboarding with inline email sign-in that continues into a real panel, a wider live demo, and theme preview on hover.

#### Improvements

- Composer pills sit below the input with an in-box voice button. Space on an empty composer jumps to the latest message.
- Sidebar with live and past labels, a project dock, full-width headers, and a section menu beside the sidebar.
- Tabs show a color-coded todo progress ring and fade long titles. A next-workspace pill supports mouse navigation.
- Resume picker searches transcripts by keyword and surfaces crashed sessions.
- Streamed text reveals whole words and glides onto new lines instead of jumping.
- `/save [label]` and `/unsave` name sessions. Voice holds reach a focused Jcode CLI session, and every voice status is a pill.
- Stored transcripts paint immediately while the runtime attaches. Daemon-reported KV cache misses appear in the transcript.

#### Fixes

- Much less UI-thread work while typing, from catalog rebroadcasts, and from decorative animations.
- Runtime info backlogs coalesce instead of growing update queues to gigabytes.
- Global voice holds survive kernel key-event drops during UI stalls and in-place host rebuilds.
- Stable list scrollbars across resizes, and markdown hard line breaks and paragraph spacing render correctly.
- macOS auto-update is validated from every published build.

### Jcode Desktop 0.3.3

Voice everywhere, a redesigned first launch, and a project-aware sidebar

#### Themes

- Hold-to-talk voice works even when Desktop is unfocused, with an OS-level pill that shows what was heard and sent.
- A redesigned first launch with inline email sign-in, login import, and a live chat replay.
- A sidebar organized by project, with branches, worktrees, and swarm threads nested inside.

#### Highlights

- Global voice with a compact audio-reactive pill, a stop-and-send button, and Shift+Copilot to open a new voice window.
- Split-page onboarding: inline email code sign-in, per-row login import, theme hover preview, and pill buttons throughout.
- Sidebar sessions grouped by Git project, with running daemon sessions spinning even without an open panel.
- A redesigned composer with model, method, effort, and voice pills, a location line, and typewriter example prompts.
- Single-panel windows share one host process, open sessions directly with `--session=<id>`, and fork into a new window with Super+Space.
- New Glass, Pure Black, Dark Neutral, Light Neutral, and ChatGPT Light themes.

#### Improvements

- An orchestration panel with live sessions, running state, and todos.
- Gmail tool calls render as email cards for drafts, sends, reads, and threads.
- A resume picker with real conversation previews, `/save` labels, and markers for sessions working now or open in Desktop.
- The footer shows a context ring gauge, API session cost, and live tool elapsed time.
- Queued prompts have send-now and recall actions. Long prompts and pinned reminders collapse by default.
- Merged edits, unified-diff patches, and replacements render as diffs. Code, tool output, tasks, and documents are selectable.
- Accounts can redeem banked OpenAI and Claude usage resets after a confirmed review. The Cloud button connects to managed Jcode Cloud.

#### Fixes

- Session reconnects back off instead of retrying every 300 ms, and a dead harness API bridge is respawned.
- Lower memory use: fewer per-window threads, retained heap returned, and hot-reload copies staged off tmpfs.
- Live transcripts, drafts, and the resume picker survive Desktop UI reloads.
- Transcript follow resumes after scrolling back to the bottom, and selection no longer drags past text bounds.

### Jcode Desktop 0.3.1

Clearer navigation and richer session feedback

#### Themes

- Clearer navigation for sessions and swarms, richer document panels, and more visible response progress.
- Desktop-wide update visibility and a release workflow with native-build and installation checks.

#### Highlights

- Compact window chrome, immediately visible live sidebar sessions, and tighter adjacent session rows.
- Background tasks appear as compact inline status rows, with clearer shortcut pictograms and special-key icons.
- Corrected bundled-runtime build for the native release pipeline. Version 0.3.1 supersedes the immutable 0.3.0 tag, whose native runtime compilation failed.
- Nested swarm navigation with clearer indentation, stable session selection, and bounded sidebar rendering.
- Native Thinking Orbs, eagerly streamed tool names and arguments, and clear explanations for interrupted or failed responses.
- A CLI-style resume panel, numbered prompt cards, compact queued prompts, and Shift+Space to return to the latest output.

#### Improvements

- Improved Markdown and PDF panels, text selection, and inline images.
- Workspace-wide version and update status. Development builds retain the intended release version, such as `0.3.1-dev.12`, instead of turning the Git commit count into a misleading patch number.
- Personal cloud model-access synchronization before connecting, with fresh readiness checks and fail-closed recovery. This remains an experimental Unix-only integration.
- A resumable, single-command release workflow with verified native builds, signed macOS packages, website downloads, and installation acceptance.

#### Fixes

- Reliable jump-to-latest behavior.
- Development builds retain the intended release version, such as `0.3.0-dev.12`, instead of turning the Git commit count into a misleading patch number.

### Jcode Desktop 0.2.1

- Native Markdown and PDF document panels with explicit open, update, and close behavior.
- An integrated Handterm terminal with text selection, clipboard support, image scrollback, and Desktop theme colors.
- Native streaming voice dictation with live transcription, editable drafts, a global voice shortcut, and recent-session voice navigation. Nari credentials are required.
- Optional first-launch account sign-in and a dedicated accounts panel for `/login`.
- Swarm and Git worktree sidebar workflows, compact session navigation, and tab actions beside titles.
- Independent single-panel windows, session image panes, numbered collapsible workspace groups, and contextual edit previews.
- Startup prompts can queue while connecting. Remote panels show connection progress and recovery actions without stealing local focus.
- Personal cloud alpha panels show startup checks, runtime allowance, and bounded readiness refreshes. The cloud integration remains experimental and its local helper requires Unix.
- Clearer version labels and update history, new Graphite, Slate, Paper, and Silver themes, and improved transcript and footer layout.

Downloads are available at https://jcode.sh/desktop after all platform builds and public download checks pass.

## Previous update

- Compact session tabs keep the FPS indicator and new-session button together.
- Untitled sessions start with the clearer “New session” label.
- Offline update notes open automatically after Desktop updates and hot reloads.
- Use `/changelog` to reopen the notes. Press Esc or choose Close to dismiss them.

Development builds and explicit hot-reload sessions additionally report uncommitted files captured at build time.
