#!/usr/bin/env bash
# Runs every check CI runs. Checks run at the same time; all of them finish
# even if one fails, so one run shows every problem.
#
# CI gives the name of a part, `programs` or `rest`, and runs each on a machine of its own.
set -uo pipefail
cd "$(dirname "$0")"

part=${1:-all}
case $part in
  all | programs | rest) ;;
  *) echo "There is no part named $part" && exit 1 ;;
esac

logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT

# Install the pinned toolchain first. Otherwise the parallel cargo commands
# below would each try to install it and break each other.
if command -v rustup >/dev/null; then
  rustup toolchain install || exit 1
fi

# Covers Cargo's own warnings too, which clippy's "-D warnings" does not.
export CARGO_BUILD_WARNINGS=deny

names=() pids=() failed=0
# Every check names the part it is in. The parts take about as long.
start() {
  local name=$2
  # Otherwise it would run in no part of CI, and nobody would notice.
  case $1 in
    programs | rest | "$part") ;;
    *) echo "FAIL  $name: there is no part named $1" && failed=1 && return ;;
  esac
  if [ "$part" != all ] && [ "$part" != "$1" ]; then return; fi
  shift 2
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

start rest format cargo fmt --all --check
# Lint has its own target directory so it does not wait for the test build.
start rest lint cargo clippy --workspace --all-targets --locked --target-dir target/lint -- -D warnings
start rest tools tools/test-secret.sh
start programs commands tools/test-commands.sh
start rest times tools/test-agent-times.sh
start rest tidy tools/test-tidy.sh
start rest server tools/test-server.sh
start rest publish tools/test-publish.sh
# CI has no graphics card. Naming no package shares the build with the tests above.
graphics() {
  local test=the_graphics_device_has_the_light_of_all_land_that_is_drawn output
  output=$(cargo test --workspace --locked "$test" -- --ignored 2>&1) || { echo "$output" && return 1; }
  # Cargo is also happy when no test has that name.
  grep -q "$test ... ok" <<<"$output" || { echo "No test ran that is named $test" && return 1; }
}
if [ "$(uname)" = Darwin ]; then start programs graphics graphics; fi

# Tests that depend on time do not run beside this.
case $part in
  all) targets=() ;;
  programs) targets=(--bins --test '*') ;;
  rest) targets=(--lib) ;;
esac
start "$part" build cargo test --workspace --locked --no-run ${targets[@]+"${targets[@]}"}
if wait "$!"; then
  # Groups that take about as long. All name the workspace, because the packages it builds for
  # one alone are different. Each test program in `tests/` is in one of the last two.
  start rest test-lib cargo test --workspace --locked --lib
  start programs test-bins cargo test --workspace --locked --bins
  start programs test-doc cargo test --workspace --locked --doc
  start programs test-b cargo test --workspace --locked --test 'b*'
  start programs test-others cargo test --workspace --locked --test '[!b]*'
fi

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
