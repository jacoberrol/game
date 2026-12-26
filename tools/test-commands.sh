#!/usr/bin/env bash
# Checks that `cargo play`, `cargo serve`, `cargo solo` and `cargo preview` reach the right
# program, with options, from a subfolder.
set -uo pipefail
cd "$(dirname "$0")/../docs"

failed=0
check() {
  local output words
  read -ra words <<<"$1"
  if ! output=$(cargo "${words[@]}" --help 2>&1) || ! grep -q -e "^Usage: $2 " <<<"$output" ||
    ! grep -q -e "$3" <<<"$output"; then
    printf 'FAIL: cargo %s did not show the help of %s:\n%s\n' "$1" "$2" "$output"
    failed=1
  fi
}
check play game-client --screenshot
check "play --server ws://127.0.0.1:7100/play" game-client --screenshot
check serve game-server --listen
check solo game-client --seed
check "preview lantern" game-client --preview
check "preview --new glow_stone" game-client --new
exit "$failed"
