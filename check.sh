#!/usr/bin/env bash
# Runs every check CI runs. Checks run at the same time; all of them finish
# even if one fails, so one run shows every problem.
set -uo pipefail
cd "$(dirname "$0")"

logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT

# Install the pinned toolchain first. Otherwise the parallel cargo commands
# below would each try to install it and break each other.
if command -v rustup >/dev/null; then
  rustup toolchain install || exit 1
fi

# Reuse libraries that another worktree already compiled.
tools/warm-build.sh || true

# Covers Cargo's own warnings too, which clippy's "-D warnings" does not.
export CARGO_BUILD_WARNINGS=deny

names=() pids=()
start() {
  local name=$1
  shift
  "$@" >"$logs/$name" 2>&1 &
  names+=("$name")
  pids+=($!)
}

start format cargo fmt --all --check
# Lint has its own target directory so it does not wait for the test build.
start lint cargo clippy --workspace --all-targets --locked --target-dir target/lint -- -D warnings
start test cargo test --workspace --locked

failed=0
for i in "${!names[@]}"; do
  if wait "${pids[$i]}"; then
    echo "ok    ${names[$i]}"
  else
    echo "FAIL  ${names[$i]}"
    cat "$logs/${names[$i]}"
    failed=1
  fi
done
exit "$failed"
