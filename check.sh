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

# Covers Cargo's own warnings too, which clippy's "-D warnings" does not.
export CARGO_BUILD_WARNINGS=deny

names=() pids=()
start() {
  local name=$1
  shift
  (
    began=$SECONDS
    "$@" >"$logs/$name" 2>&1
    code=$?
    echo "$((SECONDS - began))s" >"$logs/$name.time"
    exit "$code"
  ) &
  names+=("$name")
  pids+=($!)
}

start format cargo fmt --all --check
# Lint has its own target directory so it does not wait for the test build.
start lint cargo clippy --workspace --all-targets --locked --target-dir target/lint -- -D warnings
start test cargo test --workspace --locked
start tools tools/test-secret.sh
start commands tools/test-commands.sh
start times tools/test-agent-times.sh
start server tools/test-server.sh

failed=0
for i in "${!names[@]}"; do
  if wait "${pids[$i]}"; then
    echo "ok    ${names[$i]} $(cat "$logs/${names[$i]}.time")"
  else
    echo "FAIL  ${names[$i]} $(cat "$logs/${names[$i]}.time")"
    cat "$logs/${names[$i]}"
    failed=1
  fi
done
exit "$failed"
