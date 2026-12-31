# Building copie from source

copie is a standalone repository. Everything needed to compile is either in
this checkout or declared in `Cargo.toml` / `Cargo.lock`; no sibling checkout
is required.

## Quick start (Windows)

```powershell
git clone https://github.com/Mark-Jordan/copie.git
cd copie
.\scripts\bootstrap.ps1
cargo run --bin copie
```

`scripts/bootstrap.ps1` checks the toolchain and MSVC build tools, downloads
every compile-time dependency declared in `Cargo.lock`, and then exits. Once it
succeeds, `cargo build` / `cargo run` work without network access.

To build the UI library together with the app:

```powershell
cargo build -p copie -p copie-desktop-ui
```

## Where dependencies come from (and who fetches them)

| Artifact | Declared by | Fetched by | Notes |
|---|---|---|---|
| Rust toolchain 1.101.0 | `rust-toolchain.toml` | rustup, automatically on first `cargo` call | minimal install if missing |
| crates.io packages | `Cargo.toml` + `Cargo.lock` | Cargo into `~/.cargo/registry` | versions pinned by `Cargo.lock` |
| Git dependencies (gpui fork, gpui-thinking-orbs, handterm, mermaid-rs-renderer, and gpui's own git deps) | `git = ... , rev = ...` in `Cargo.toml` + `Cargo.lock` | Cargo into `~/.cargo/git` | pinned to exact revisions |
| jcode crates + `form-mermaid` | `path` dependencies into `third_party/jcode/` | already in this checkout | trimmed upstream subset, see `third_party/jcode/PROVENANCE.md` |
| MSVC Build Tools + Windows SDK | system prerequisite | `scripts/bootstrap.ps1` checks via `vswhere` and prints the exact install command if missing | required to link on Windows |
| pi CLI / Node runtime (run time) | runtime configuration | outside the build | only needed at run time for agent features |

No manual step is needed to decide *what* to download: `Cargo.lock` is the
single source of truth for compile-time dependencies.

## Proxy

Machine-specific proxies are never committed. Pass one to the bootstrap script
for the duration of that process only:

```powershell
.\scripts\bootstrap.ps1 -Proxy http://127.0.0.1:7897
```

For later Cargo commands, set `HTTP_PROXY` / `HTTPS_PROXY` in your shell (or a
user-level `~/.cargo/config.toml`).

## Manual setup (if not using the bootstrap script)

1. Install Rust via <https://rustup.rs>. `rust-toolchain.toml` makes rustup
   install 1.101.0 on first use.
2. Install Visual Studio Build Tools with the C++ workload and the Windows SDK
   (the `Microsoft.VisualStudio.Workload.VCTools` workload via the Visual
   Studio Installer, or `winget install Microsoft.VisualStudio.2022.BuildTools`).
3. From the repository root:

   ```powershell
   cargo fetch --locked
   cargo run --bin copie
   ```

## Tests

```powershell
cargo test -p copie-desktop-harness pi_backend
# live roundtrip against a local pi + model config:
cargo test -p copie-desktop-harness pi_backend -- --include-ignored --nocapture
```

## Offline / air-gapped builds (optional)

The repository intentionally does not commit vendored dependencies. If you need
a fully offline tree (release packaging, air-gapped machine), generate one
locally:

```powershell
cargo vendor --locked vendor
```

Cargo prints the `[source.*]` configuration to add to `.cargo/config.toml`.
`/vendor/` is git-ignored; do not commit it.

## Repository layout

- `crates/copie-*` — copie's own crates (workspace members)
- `third_party/jcode/` — embedded source subset of `1jehuang/jcode`, linked
  as path dependencies (resolved as workspace members). See
  `third_party/jcode/PROVENANCE.md`. Not a place for vendored registry crates.
- `Cargo.lock` — authoritative dependency versions

## Runtime components

The desktop binary launches the pi agent runtime at run time. Release bundles
ship it inside the app directory; a development build needs a pi CLI / Node
installation available through the normal copie configuration paths. Packaging
scripts that build a standalone `jcode` CLI binary (`JCODE_REPO`) are only for
producing release bundles and are not required to build or run copie itself.
