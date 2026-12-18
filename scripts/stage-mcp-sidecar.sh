#!/usr/bin/env bash
#
# Build `edytlab-mcp` (ADR 0010) and stage it where Tauri's `externalBin`
# looks for it, so the installers carry it next to the app.
#
#   scripts/stage-mcp-sidecar.sh <target-triple>
#   scripts/stage-mcp-sidecar.sh universal-apple-darwin
#
# Tauri wants `binaries/edytlab-mcp-<target-triple>[.exe]` under
# apps/desktop/src-tauri for the triple it builds. A universal macOS build
# compiles each architecture's app first and then bundles the universal one,
# so it needs all three names: the two thin binaries and the `lipo`-joined one
# (https://v2.tauri.app/develop/sidecar/, tauri-apps/tauri#9422).
#
# Only the release overlays (`tauri.ml-runtime.<os>.conf.json`) name the
# sidecar. tauri-build refuses to compile the app when a configured sidecar is
# missing, so the base config must not name it: `cargo build`, clippy and the
# CI test legs never stage anything.
#
# Prints the path of the staged binary a standalone archive packs (the
# universal one on macOS), and only that, on stdout; cargo's output goes to
# stderr. Needs bash and cargo, and `lipo` for the universal target.

set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: $0 <target-triple | universal-apple-darwin>" >&2
  exit 2
fi
target="$1"

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
outdir="${MCP_SIDECAR_DIR:-$repo/apps/desktop/src-tauri/binaries}"
mkdir -p "$outdir"

# One thin build, copied to <outdir>/edytlab-mcp-<triple>[.exe].
build_one() {
  local triple="$1" ext=""
  case "$triple" in *windows*) ext=".exe" ;; esac
  (cd "$repo" && cargo build --locked --release -p mcp-server --bin edytlab-mcp --target "$triple" >&2)
  local built="${CARGO_TARGET_DIR:-$repo/target}/$triple/release/edytlab-mcp$ext"
  if [[ ! -f "$built" ]]; then
    echo "stage-mcp-sidecar: cargo did not produce $built" >&2
    exit 1
  fi
  cp "$built" "$outdir/edytlab-mcp-$triple$ext"
  chmod +x "$outdir/edytlab-mcp-$triple$ext"
}

# On a Windows runner `pwd` is an MSYS path (/d/a/...) that signtool and a
# native Python cannot open: print the mixed form (D:/a/...) there.
print_path() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -m "$1"; else echo "$1"; fi
}

if [[ "$target" = "universal-apple-darwin" ]]; then
  build_one aarch64-apple-darwin
  build_one x86_64-apple-darwin
  lipo -create \
    -output "$outdir/edytlab-mcp-universal-apple-darwin" \
    "$outdir/edytlab-mcp-aarch64-apple-darwin" \
    "$outdir/edytlab-mcp-x86_64-apple-darwin"
  chmod +x "$outdir/edytlab-mcp-universal-apple-darwin"
  print_path "$outdir/edytlab-mcp-universal-apple-darwin"
else
  build_one "$target"
  ext=""
  case "$target" in *windows*) ext=".exe" ;; esac
  print_path "$outdir/edytlab-mcp-$target$ext"
fi
