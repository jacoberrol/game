#!/usr/bin/env bash
# Makes the game for Windows with a 64-bit Intel or AMD processor, in a zip file with a short guide.
# Checks it, but publishes nothing. Prints where the file is. Runs only on Windows, in Git Bash.
set -euo pipefail
cd "$(dirname "$0")/.."

name=Game
item=lantern # On the icon.
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
target=x86_64-pc-windows-msvc

build=target/windows-app
new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT

home=$(cygpath -w "$HOME")
here=$(cygpath -w "$PWD")
export GAME_IS_APP=1 CARGO_PROFILE_RELEASE_STRIP=symbols
# With the C library inside, players need to install nothing. Messages about crashes contain the paths
# of files, and the last of these that fits counts.
export MSYS2_ENV_CONV_EXCL=RUSTFLAGS
export RUSTFLAGS="-Ctarget-feature=+crt-static --remap-path-prefix=$home=/home --remap-path-prefix=$here=/game"
cargo=(--release --locked -p game-client --bin game-client --target "$target" --target-dir "$build")
program=$build/$target/release/game-client.exe
cargo build "${cargo[@]}" >&2

# The game draws its own icon, and then it is built again with it.
"$program" --preview "$item" --icon --screenshot "$new/icon.png"
magick "$new/icon.png" -trim +repage -resize 256x256 -background none -gravity center -extent 256x256 \
  -define icon:auto-resize=256,64,48,40,32,24,20,16 "$new/icon.ico"
echo '1 ICON "icon.ico"' >"$new/icon.rc"
compilers=("/c/Program Files (x86)/Windows Kits/10/bin/"*/x64/rc.exe)
(cd "$new" && "${compilers[-1]}" -nologo -fo icon.res icon.rc) >&2
cargo rustc "${cargo[@]}" -- -C "link-arg=$(cygpath -w "$new/icon.res")" >&2

mkdir "$new/$name"
cp "$program" "$new/$name/$name.exe"
# The first part of the guide, without the marks for headings.
sed '/^## Open it on a Mac/,/^## Open it on Windows/{ /^## Open it on Windows/!d; }; /^## If something/,$d; s/^##* *//; s/$/\r/' \
  docs/play.md >"$new/$name/Read me first.txt"

sed 's/$/\r/' docs/licenses/dxc.txt >"$new/$name/Licenses.txt"

zip=$build/$name.zip
rm -f "$zip"
# The one of Windows knows zip files.
tar=/c/Windows/System32/tar.exe
"$tar" -a -c -f "$(cygpath -w "$zip")" -C "$(cygpath -w "$new")" "$name"

# Checks what friends get.
fail() { echo "$1" >&2 && rm -f "$zip" && exit 1; }
mkdir "$new/unzipped"
"$tar" -x -f "$(cygpath -w "$zip")" -C "$(cygpath -w "$new/unzipped")"
program=$new/unzipped/$name/$name.exe
[ "$("$program" --version | tr -d '\r')" = "game-client $version" ] || fail "The program does not start"
libraries=$(grep -aoiE '[a-z0-9_-]+\.dll' "$program" | tr '[:upper:]' '[:lower:]' | sort -u)
if grep -E '^(vcruntime|msvcp|ucrtbase|api-ms-win-crt)' <<<"$libraries" >&2; then
  fail "It needs a library that other computers may not have"
fi
for path in "$home" "$here" "${home//\\//}" "${here//\\//}" "$USERNAME"; do
  if grep -rqaiF -e "$path" "$new/unzipped"; then fail "It contains paths of this computer"; fi
done
echo "$zip"
