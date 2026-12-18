#!/usr/bin/env bash
# Type-checks and lints the Linux build from a non-Linux machine (e.g. macOS), since
# the project has no CI. It runs `cargo check` and `cargo clippy -D warnings` for a
# Linux target, which compiles every Linux-only line (the BlueZ backend included).
#
# It does NOT link or run anything: the GTK/WebKit/D-Bus system libraries aren't
# installed here, so their build scripts are told to skip the library lookup. Real
# behaviour still needs a Linux machine (see docs/TESTING.md).
#
# Usage: scripts/check-linux.sh [target]   (default: aarch64-unknown-linux-gnu)
# Needs: rustup, python3.
set -euo pipefail

target="${1:-aarch64-unknown-linux-gnu}"
cd "$(dirname "$0")/.."

if [[ "$(uname -s)" == "Linux" ]]; then
  echo "On Linux already: running the normal checks."
  cargo clippy --all-targets -- -D warnings
  exec cargo test
fi

rustup target add "$target" >/dev/null

# 1. Every system library the -sys crates look up through `system-deps`: skip the
#    lookup and give a placeholder name (checks never link). Names come from the
#    crates' own metadata, so this keeps working when dependencies change.
while IFS= read -r name; do
  export "SYSTEM_DEPS_${name}_NO_PKG_CONFIG=1" "SYSTEM_DEPS_${name}_LIB=placeholder"
done < <(
  cargo metadata --format-version 1 --filter-platform "$target" |
    python3 -c '
import json, re, sys
names = set()
for package in json.load(sys.stdin)["packages"]:
    for key in ((package.get("metadata") or {}).get("system-deps") or {}):
        # system-deps names its variables in SHOUTY_SNAKE_CASE ("gtk+-3.0" -> GTK_3_0).
        names.add("_".join(w for w in re.split(r"[^A-Za-z0-9]+", key) if w).upper())
print("\n".join(sorted(names)))
'
)

# 2. Crates that call pkg-config directly (libdbus-sys): a stub that reports success.
stub_dir="$(mktemp -d)"
trap 'rm -rf "$stub_dir"' EXIT
cat > "$stub_dir/pkg-config" <<'STUB'
#!/bin/sh
# Check-only stub: claims every library exists. Never use it for a real build.
case " $* " in
  *" --modversion "*) echo "99.0" ;;
  *) echo "-lplaceholder" ;;
esac
STUB
chmod +x "$stub_dir/pkg-config"
export PKG_CONFIG="$stub_dir/pkg-config" PKG_CONFIG_ALLOW_CROSS=1

echo "Checking the Linux build ($target)…"
cargo check --target "$target" --all-targets
cargo clippy --target "$target" --all-targets -- -D warnings
echo "OK: the Linux build type-checks and is lint-clean. (Nothing was linked or run.)"
