# third_party/jcode — provenance

Copie embeds a trimmed subset of [`1jehuang/jcode`](https://github.com/1jehuang/jcode)
as source under `third_party/jcode/`, because the `jcode-*` crates copie links
against are not published to crates.io.

- **Upstream:** https://github.com/1jehuang/jcode
- **Commit:** `dcb0887ac14f0c9206258fd26166572436938764`
- **License:** MIT (see `LICENSE`; `vendor/form-mermaid` is covered by
  `docs/FORM_MERMAID_LICENSE.md`)

## What is included

- `crates/jcode-*` — the 50 crates referenced by copie's dependency graph plus
  3 dev-dependency path crates (`jcode-alloc-counter`, `jcode-terminal-prompt`,
  `jcode-provider-openrouter-runtime`) so workspace resolution succeeds.
- `vendor/form-mermaid` — path dependency of `copie-desktop-model` and of
  `jcode-base`.
- `docs/kagi-web-search.md`, `docs/fixtures/bridge-v1/` — referenced by tests
  via `include_str!`.
- `docs/FORM_MERMAID_LICENSE.md`, `LICENSE`.

Everything else from upstream (assets, docs, TUI app, unused crates including
`jcode-embedding`) is intentionally excluded.

These crates are path dependencies inside the copie repository; Cargo resolves
them as copie workspace members and applies the root `[workspace.lints]`.

## Local modifications

1. `VERSION` — upstream root `[package].version` (`1.12.0`).
2. `crates/jcode-build-meta/build.rs` — `root_package_version()` falls back to
   the sibling `VERSION` file when the workspace root has no `[package]` table;
   the build script only emits `cargo:rerun-if-changed` for input files that
   actually exist (`Cargo.toml` / `VERSION`), because watching the removed
   upstream `Cargo.toml` made Cargo re-run the script and recompile dependents
   on every build.
3. `crates/jcode-gpui-components/Cargo.toml` — removed the crate's own empty
   `[workspace]` table so it can belong to the copie workspace. Its
   `[lints.rust]` table is unchanged.
4. Optional dependencies that copie never enables and whose crates are not in
   copie's dependency graph were removed so workspace resolution does not pull
   them into `Cargo.lock`:
   - `jcode-base`: `jcode-embedding`, `tikv-jemalloc-ctl`, `tikv-jemalloc-sys`
     and the corresponding `embeddings` / `jemalloc` / `jemalloc-prof` features.
   - `jcode-terminal-image`: `crossterm` and the `display` feature.
   - `jcode-sdk`: `ureq`, `russh` and the `ssh-native` feature (`cloud` keeps
     `jcode-logging`).
5. Removed the `jcode-embedding` crate directory (only referenced by the
   removed optional dependency above).
6. Compatibility additions required by copie's source (API expected by copie
   0.9.4, absent from upstream commit `dcb0887`):
   - `crates/jcode-harness-api/src/events.rs`: added `SessionInfo` fields
     `role`, `project_id`, `project_origin`, `worker_function` (all
     `Option<String>`, serde default) and `HistoryMessage::sent_at`
     (`Option<String>`); added `ApiEvent::Compaction` and
     `ApiEvent::MobileSessionCloseRequested` variants.
   - `crates/jcode-harness-api-server/src/translate.rs` and
     `translate/preview.rs`: initialize the added fields with `None`.
7. All other crate manifests under `crates/` and `vendor/form-mermaid/` are
   unmodified upstream copies.
