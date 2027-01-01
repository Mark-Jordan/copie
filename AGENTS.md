# Agent Instructions

## Git Workflow

- Work directly on `main`. Do not create feature branches or worktrees unless the user asks or isolation is genuinely required, and merge any such branch back into `main` promptly. The automatic release workflow only publishes from `main`, so work left on other branches never ships.
- Always commit and push completed changes to `main`. Do this every time unless the user explicitly asks you not to.
- Commit only the changes you made. Do not include unrelated or pre-existing modifications.
- Use the user's configured Git identity. Never override it with `Jcode`, an invented agent email, `git -c user.*`, or `GIT_AUTHOR_*` / `GIT_COMMITTER_*` values. If identity is missing, resolve the user's established identity rather than inventing one.
- Before committing, verify `git var GIT_AUTHOR_IDENT` and `git var GIT_COMMITTER_IDENT`. On this checkout the established identity is `copie <copie@localhost>`.
- Enable this repository's identity guard with `git config --local core.hooksPath .githooks`. Do not bypass these hooks. They reject agent identities both at commit time and before pushing, including commits created through plumbing commands.

## Jcode Repository Ownership

- This project also owns and maintains the adjacent Jcode SDK, harness API, and supporting crates in `/home/jeremy/jcode`.
- New desktop functionality usually requires SDK changes. When desktop work requires an SDK, protocol, or shared-runtime change, make the correct change in the Jcode repository directly rather than adding a desktop-only workaround or asking the user to coordinate it.
- Do not change the Jcode TUI unless the task explicitly requires it. Desktop features should normally be delivered through the SDK, not TUI changes.
- Keep cross-repository behavior aligned and commit and push the changes in each affected repository.

## Handterm Repository Ownership

- This project also owns and maintains Handterm at <https://github.com/1jehuang/handterm>, including its reusable `handterm-common` terminal engine.
- Reuse `handterm-common` for terminal emulation rather than copying its code or creating a separate desktop-only engine.
- Fix shared terminal-engine bugs, protocol support, image handling, and core performance issues in the Handterm repository directly. Do not add desktop-only workarounds for shared engine problems or ask the user to coordinate upstream changes.
- Keep GPUI rendering, desktop input and clipboard integration, shortcuts, panel behavior, and hot-reload host integration in Jcode Desktop.
- Pin the Handterm dependency to a specific revision. Test and commit and push Handterm changes before updating Desktop to that revision, then verify the integration and commit and push the Desktop changes separately.

## Visual Design

- Do not add decorative status dots beside text labels or inside status pills. Labels such as Connected, Untested, or Needs attention already convey the state. Use text and subtle color instead of redundant dots.
- Never use decorative left-hand vertical lines, accent bars, or tree rails to mark or group content, including sidebar swarm agents. Use indentation, spacing, typography, or subtle background fills instead.
- This rule does not prohibit functional scrollbars, pane dividers, or complete control outlines.
- Prefer pills over boxy cards. Buttons, chips, toggles, list rows, and small grouped items use fully rounded (`rounded_full`) shapes. Do not default to square or lightly rounded (`rounded_sm`/`rounded_md`) boxes.
- Buttons are always pills: primary actions get a filled accent pill, secondary actions a subtle filled or outlined pill. Small inline actions (Skip, Copy link) are compact pills, not bare text.
- Lists of simple items (logins, choices, settings rows) render as pill rows on a subtle fill, not as stacked rectangular cards. Reserve larger rounded containers (`rounded_xl` or more) for genuinely multi-line content such as dialogs, panels, and previews, and avoid nesting boxes inside boxes.

## Visual release notes

- For a visible Desktop change, identify the `scripts/screenshot.py` offline
  fixture and write a concrete `CHANGELOG.md` bullet. Keep a release text-only
  when two comparable native states cannot show the change.
- After a **public stable** release, follow [Desktop release visuals](docs/release-visuals.md).
  Pin the verified distribution and add `changelog/visuals/vX.Y.Z/<slug>.json`.
  Run `python3 scripts/release_visuals/render.py --validate`, render and `--check`
  both public packages, then review both images before the separate website import.
  Never substitute a build checkout, draft, live session, or a redrawn UI.

## Command Safety

- Never run an unbounded recursive search from the filesystem root (`find /`,
  `grep -r /`, `ls -R /`). Scope every search to the workspace or a known
  directory. A root search on Windows can run for hours without producing a
  usable result.
- Give every shell command an explicit timeout, and start long work as a short
  bounded step that is then polled, so progress and failure stay visible while
  it runs.
- When a command produces no output or runs longer than expected, stop it and
  report that instead of waiting. Silence is a result: say so and change
  approach rather than letting a command hold the session.

## Testing

- For visual inspection, run `python3 scripts/screenshot.py target/ui-review.png`.
  This renders the real app with offline fixture data on a private Xvfb display.
  Use `--no-build` only when the binary is current. Read the resulting PNG with
  the image tool. Do not ask the user for a screenshot before trying this path.

- Test the smallest crate that contains your change, not the UI test binary.
  `copie-desktop-ui` is a ~130k-line crate, and any `justrust test -p
  copie-desktop-ui` recompiles it (about 8-10s after a one-line edit, even
  with a test filter). The GPUI-free crates compile in about a second:
  - `crates/copie-desktop-harness`: harness bridge, remote and managed-cloud
    transports, `remote_targets`, `platform`, `accounts`.
    Run `justrust test -p copie-desktop-harness`.
  - `crates/copie-desktop-model`: `diff_model`, `diff`, `learning`, `todoist`,
    `pdf_render`. Run `justrust test -p copie-desktop-model`.
  - `crates/copie-desktop-ui-core` (GPUI, ~1.5s): `theme`, `config`,
    `render_stats`, `text_selection`, `prompt_background`, `scrollbar`,
    `image_cache`, `animation_clock`, `transition`, `pulse_text`.
    Run `justrust test -p copie-desktop-ui-core`.
  - `crates/copie-desktop-voice` (GPUI): `global_voice_input`,
    `global_voice_overlay`, `global_voice_session`, `tag` (the UI's
    `panel::voice::tag`). Run `justrust test -p copie-desktop-voice`.
  - `crates/copie-desktop-accounts-ui` (GPUI): `login_input`, `catalog` and
    `connection` (the UI's `panel::login::{catalog, connection}`).
    Run `justrust test -p copie-desktop-accounts-ui`.
  - `crates/copie-desktop-motion`, `crates/copie-desktop-api`: likewise.
  The UI re-exports these modules at their old `crate::` paths, so find a
  module's home with `ls crates/*/src/<module>.rs`. Run the UI tests only when
  you changed UI code or a crate's public API that UI code uses, and run
  `justrust test --workspace` once before committing.
- Keep new GPUI-free logic in those crates, and keep the UI's view modules
  acyclic: `workspace` may use `panel` and `input`, but non-test code in
  `panel` and `input` must not use `workspace`. Put actions that panels
  dispatch to the workspace in `ui_actions.rs`, not in `workspace.rs`.
- Do not use `niri` for testing or test verification.
- Prefer headless tests that do not open windows, steal focus, move workspaces, or otherwise interfere with the user's active desktop session.
- Use non-`niri` test methods, such as unit tests, integration tests, CLI checks, virtual displays, or isolated test harnesses.

## Acceptance testing

- After a complex or uncertain change — especially UI wiring, settings, persistence, cross-module behavior, or runtime integration — run a local simulated functional acceptance test before reporting completion. Unit tests alone are not enough.
- Exercise the real user flow through the closest real boundary: launch the real desktop app with offline fixtures (or the real runtime/process), then open → edit → save → verify the consuming surface → verify reload/restart persistence. Assert user-visible behavior, not just helper state.
- Use the repository's existing acceptance tooling first: `scripts/screenshot.py` with `scripts/accept-*.py` / `scripts/*_acceptance.py` on Linux/Xvfb, and `scripts/windows_screenshots.py` / `scripts/windows-runtime-acceptance.py` on Windows. If no fixture covers the flow, add a focused offline fixture or acceptance script rather than skipping acceptance. For Settings > Providers on Windows, rebuild `copie.exe` and run `python scripts/accept-providers.py target/debug/copie.exe target/providers-acceptance`.
- Isolate the acceptance run: private HOME/config/state directories and sockets, never the user's live session, credentials, or display. Inspect the captured screenshot/artifacts and record the command and evidence.
- If the local environment genuinely cannot run the acceptance path, say exactly what remains unverified and give the command to run; do not silently substitute unit tests for acceptance.

## Rebuild and Reload

- After every significant edit, verify the change, then rebuild and reload the running desktop application so the user immediately receives the updated behavior. Do this throughout the task, not only at the end.
- In a hot-reload desktop session, use the application's **Ctrl+R** rebuild-and-reload action after verification. Treat a successful rebuild and reload as part of completion, not as an optional follow-up. Do not use `selfdev build`, which rebuilds the Jcode CLI rather than Jcode Desktop.
- If rebuilding or reloading fails, diagnose and fix it before reporting the change complete. Do not silently leave the running application on stale code.
