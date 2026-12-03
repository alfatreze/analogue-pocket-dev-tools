#!/usr/bin/env bash
# Build the release `apdt` CLI and install it into every location the desktop app's
# `target_install_paths()` (src-tauri/src/cli_sync_cmds.rs) keeps in sync, plus any
# other `apdt` found on PATH, then PROVE that every `apdt` on PATH is the new build.
#
#   scripts/install-local.sh            # build release + install + verify
#   scripts/install-local.sh --no-build # reuse an existing target/<profile>/apdt
#
# Env: APDT_INSTALL_PROFILE=release|debug (default release), CARGO_TARGET_DIR.
# Exit codes: 0 all copies match the new build; 1 build/install failure;
#             3 at least one `apdt` on PATH differs from the new build.
# NOTE: running `apdt mcp` servers keep their old binary in memory; restart the
# MCP client (or the server process) to pick up the new build.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
profile="${APDT_INSTALL_PROFILE:-release}"
build=1
[ "${1:-}" = "--no-build" ] && build=0

if [ "$build" = 1 ]; then
  if [ "$profile" = release ]; then
    (cd "$root" && cargo build --release -p apdt-cli)
  else
    (cd "$root" && cargo build -p apdt-cli)
  fi
fi

target_dir="${CARGO_TARGET_DIR:-$root/target}"
new_bin="$target_dir/$profile/apdt"
[ -x "$new_bin" ] || { echo "error: $new_bin not found (build failed?)" >&2; exit 1; }

json="$("$new_bin" --version --json)"
new_commit="$(printf '%s' "$json" | sed -n 's/.*"commit": *"\([^"]*\)".*/\1/p')"
[ -n "$new_commit" ] || { echo "error: new build reports no commit in --version --json" >&2; exit 1; }
new_sum="$(shasum -a 256 "$new_bin" | cut -d' ' -f1)"
echo "new build: $new_bin"
echo "  $("$new_bin" --version)  sha256=${new_sum:0:12}"

# Same targets as the app's target_install_paths() (unix part).
targets=()
if [ -d "$HOME/.cargo/bin" ]; then targets+=("$HOME/.cargo/bin/apdt"); fi
if [ -d "$HOME/.local/bin" ] || [ "${#targets[@]}" -eq 0 ]; then targets+=("$HOME/.local/bin/apdt"); fi
if [ -f /usr/local/bin/apdt ]; then targets+=("/usr/local/bin/apdt"); fi
# ...plus every other apdt already on PATH, so no stale copy can shadow the new one.
while IFS= read -r p; do
  [ -n "$p" ] || continue
  found=0
  for t in "${targets[@]}"; do [ "$t" = "$p" ] && found=1; done
  [ "$found" = 0 ] && targets+=("$p")
done < <(which -a apdt 2>/dev/null | awk '!seen[$0]++')

install_one() {
  local dest="$1" tmp
  mkdir -p "$(dirname "$dest")"
  tmp="$dest.apdt-install-$$"
  cp "$new_bin" "$tmp" && chmod 755 "$tmp" && mv -f "$tmp" "$dest"
}
fail=0
for t in "${targets[@]}"; do
  if install_one "$t"; then echo "installed -> $t"; else echo "FAILED to install -> $t" >&2; rm -f "$t.apdt-install-$$"; fail=1; fi
done

echo
echo "which -a apdt:"
mismatch=0
seen_any=0
while IFS= read -r p; do
  [ -n "$p" ] || continue
  seen_any=1
  v="$("$p" --version 2>&1 || true)"
  c="$("$p" --version --json 2>/dev/null | sed -n 's/.*"commit": *"\([^"]*\)".*/\1/p' || true)"
  s="$(shasum -a 256 "$p" | cut -d' ' -f1)"
  if [ "$c" = "$new_commit" ] && [ "$s" = "$new_sum" ]; then st=OK; else st=MISMATCH; mismatch=1; fi
  printf '  %-9s %s\n            %s  commit=%s\n' "$st" "$p" "$v" "$c"
done < <(which -a apdt 2>/dev/null | awk '!seen[$0]++')
if [ "$seen_any" = 0 ]; then echo "  (no apdt on PATH: add ~/.cargo/bin or ~/.local/bin to PATH)"; mismatch=1; fi

echo
echo "Restart any running 'apdt mcp' servers (restart your MCP client) so they load the new binary."
if [ "$fail" != 0 ]; then exit 1; fi
if [ "$mismatch" != 0 ]; then echo "error: an apdt on PATH differs from the new build ($new_commit)" >&2; exit 3; fi
echo "OK: every apdt on PATH is the new build ($new_commit)."
