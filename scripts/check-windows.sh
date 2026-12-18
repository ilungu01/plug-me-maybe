#!/usr/bin/env bash
# Type-checks and lints the Windows build from a non-Windows machine (e.g. macOS),
# since the project has no CI. It runs `cargo check` and `cargo clippy -D warnings`
# for a Windows target, which compiles every Windows-only line (the device-query
# backend included).
#
# It does NOT link or run anything: Tauri's build script embeds the icon and manifest
# with a Windows resource compiler, which is replaced here by a stub that writes an
# empty file. Real behaviour still needs a Windows machine (see docs/TESTING.md).
#
# Usage: scripts/check-windows.sh [target]   (default: x86_64-pc-windows-msvc)
# Needs: rustup.
set -euo pipefail

target="${1:-x86_64-pc-windows-msvc}"
cd "$(dirname "$0")/.."

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    echo "On Windows already: running the normal checks."
    cargo clippy --all-targets -- -D warnings
    exec cargo test
    ;;
esac

rustup target add "$target" >/dev/null

# The resource compiler: a stub that identifies as windres and writes an empty file.
stub_dir="$(mktemp -d)"
trap 'rm -rf "$stub_dir"' EXIT
cat > "$stub_dir/rc" <<'STUB'
#!/bin/sh
# Check-only stub: claims to be windres and writes an empty resource file.
# `cargo check` never links, so the resource is never used.
for arg in "$@"; do [ "$arg" = "-V" ] && { echo "GNU windres (check-only stub)"; exit 0; }; done
while [ $# -gt 0 ]; do
  [ "$1" = "--output" ] && { : > "$2"; exit 0; }
  shift
done
exit 1
STUB
chmod +x "$stub_dir/rc"
export RC="$stub_dir/rc"

echo "Checking the Windows build ($target)…"
cargo check --target "$target" --all-targets
cargo clippy --target "$target" --all-targets -- -D warnings
echo "OK: the Windows build type-checks and is lint-clean. (Nothing was linked or run.)"
