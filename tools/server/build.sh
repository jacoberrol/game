#!/usr/bin/env bash
# Builds the server for x86-64 Linux, in a container with a fixed version. The program has no
# parts outside its file, so it runs on any distribution. Prints where it is.
set -euo pipefail
cd "$(dirname "$0")/../.."

# This only brings the C compiler and rustup, which installs the version in rust-toolchain.toml.
image=rust:1.100.1-alpine3.25@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32

# Everything that is downloaded or built stays in target/server for the next time.
mkdir -p target/server
docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" \
  --volume "$PWD:/game" --workdir /game \
  --env RUSTUP_HOME=/game/target/server/rustup --env CARGO_HOME=/game/target/server/cargo \
  --env CARGO_TARGET_DIR=/game/target/server \
  "$image" sh -c 'rustup toolchain install --no-self-update && cargo build --release --locked -p game-server' >&2
echo target/server/release/game-server
