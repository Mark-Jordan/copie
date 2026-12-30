#!/usr/bin/env bash
# Stage a self-contained Linux release of copie: the desktop binary plus the
# minimal pi coding agent (its bundled dist/bundle and the jiti loader it
# needs for TypeScript extensions) and the Node runtime that runs it.
#
#   VERSION, OUT_DIR, SKIP_BUILD, NODE_EXE, PI_PACKAGE_DIR, JITI_DIR may be set.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
VERSION="${VERSION%$'\r'}"
VERSION="${VERSION#desktop-v}"; VERSION="${VERSION#v}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]] || { echo "error: invalid VERSION: $VERSION" >&2; exit 1; }
ARCH=x86_64
OUT="${OUT_DIR:-$ROOT/dist}"
STAGE="$OUT/copie-$VERSION-linux-$ARCH"
export JCODE_DESKTOP_VERSION="$VERSION"

if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  cargo build --manifest-path "$ROOT/Cargo.toml" --release --bin copie
fi

NODE="${NODE_EXE:-$(command -v node || true)}"
[[ -f "$NODE" ]] || { echo "error: Linux node binary not found (set NODE_EXE)" >&2; exit 1; }
PI_PACKAGE="${PI_PACKAGE_DIR:-$(dirname "$NODE")/node_modules/@earendil-works/pi-coding-agent}"
[[ -f "$PI_PACKAGE/dist/bundle/cli.js" ]] || { echo "error: pi bundle not found at $PI_PACKAGE/dist/bundle (set PI_PACKAGE_DIR)" >&2; exit 1; }
if [[ -n "${JITI_DIR:-}" ]]; then
  JITI="$JITI_DIR"
else
  JITI=""
  for candidate in "$PI_PACKAGE/node_modules/jiti" "$(dirname "$(dirname "$PI_PACKAGE")")/jiti"; do
    if [[ -f "$candidate/package.json" ]]; then JITI="$candidate"; break; fi
  done
fi
[[ -n "$JITI" && -f "$JITI/package.json" ]] || { echo "error: jiti package not found (set JITI_DIR)" >&2; exit 1; }

rm -rf "$STAGE"; mkdir -p "$STAGE/pi/node_modules"
install -m755 "$ROOT/target/release/copie" "$STAGE/copie"
install -m755 "$NODE" "$STAGE/pi/node"
cp -a "$PI_PACKAGE/dist/bundle" "$STAGE/pi/bundle"
cp -a "$JITI" "$STAGE/pi/node_modules/jiti"

TARBALL="$OUT/copie-$VERSION-linux-$ARCH.tar.gz"
tar -C "$OUT" -czf "$TARBALL" "copie-$VERSION-linux-$ARCH"
(cd "$OUT" && sha256sum "copie-$VERSION-linux-$ARCH.tar.gz")
echo "Packaged Linux artifact at $TARBALL"
