#!/usr/bin/env bash
# Checks tidy.py on a small made-up project, with the real clippy.
set -euo pipefail
cd "$(dirname "$0")/.."

tool=$PWD/tools/tidy.py
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
mkdir -p "$folder"/{project/src,bin}
cp rust-toolchain.toml "$folder/project"
export GAME_HEAVY_LOCK=$folder/lock
cd "$folder/project"

fail() {
  printf '%s\n%s\n' "$1" "$output"
  exit 1
}
expect() {
  # Runs of spaces do not matter.
  grep -qxF -- "$1" <<<"$(tr -s ' ' <<<"$output")" || fail "want: $1"
}

cat >Cargo.toml <<'END'
[package]
name = "small"
edition = "2024"
[lib]
path = "src/lib.rs"
[workspace]
[workspace.dependencies]
unshared = "1"
END
add_function() {
  printf '/// Not helper().\npub fn %s(x: u32) -> u32 {\n    let mut y = x;\n' "$1"
  for i in $(seq "$2"); do printf '    if y == %s {\n        y += 2;\n    }\n' "$i"; done
  printf '    y\n}\n'
}
{
  add_function big 25
  cat <<'END'
pub fn helper() -> u32 {
    big(1)
}
pub const fn forgotten() {}
#[cfg(test)]
mod tests {
    #[test]
    fn helps() {
        super::helper();
    }
}
END
} >src/lib.rs
echo 'lost' >lost.txt
git init -q
git add .
cargo generate-lockfile --offline -q
git add .
git -c user.name=test -c user.email=test -c commit.gpgsign=false commit -qm before

add_function second 30 >>src/lib.rs
output=$("$tool" HEAD)
expect "lines of code 177 83 +94"
expect "lines of tests 7 7 +0"
expect "src/lib.rs 177 83 +94"
expect "src/lib.rs big 77 77 +0"
expect "src/lib.rs second 92 - new"
expect "functions over complexity 12 2 1 +1"
expect "code src/lib.rs helper (only tests)"
expect "code src/lib.rs forgotten (nothing)"
expect "code src/lib.rs second (nothing) new"
expect "files lost.txt"
expect "dependencies Cargo.toml unshared"
if grep -q 'code .* big ' <<<"$output"; then fail "big is used"; fi

# A broken build and a clippy that does nothing are not good news.
echo 'broken' >>src/lib.rs
if output=$("$tool" 2>&1); then fail "a failed clippy went unnoticed"; fi
grep -q "clippy failed" <<<"$output" || fail "want: clippy failed"
printf '#!/bin/sh\n' >"$folder/bin/cargo"
chmod +x "$folder/bin/cargo"
if output=$(PATH=$folder/bin:$PATH "$tool" 2>&1); then fail "an empty result went unnoticed"; fi
grep -q "measured nothing" <<<"$output" || fail "want: measured nothing"
