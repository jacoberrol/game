#!/usr/bin/env bash
# Makes the game as an app for Macs with Apple and Intel processors, in a zip file with a short
# guide. Checks it, but publishes nothing. Prints where the file is.
set -euo pipefail
cd "$(dirname "$0")/.."

name=Game
item=lantern # On the icon.
oldest=12.0  # The first macOS that can open it.
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
targets=(aarch64-apple-darwin x86_64-apple-darwin)

# Everything stays in here, so the game can be played and built meanwhile.
build=target/mac-app
new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT

export MACOSX_DEPLOYMENT_TARGET=$oldest GAME_IS_APP=1 CARGO_PROFILE_RELEASE_STRIP=symbols
# Messages about crashes contain the paths of files. The last of these that fits counts.
export RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$PWD=/game"
rustup target add "${targets[@]}" >&2
cargo build --release --locked -p game-client --target-dir "$build" "${targets[@]/#/--target=}" >&2

app=$new/$name/$name.app
program=$app/Contents/MacOS/$name
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
programs=()
for target in "${targets[@]}"; do programs+=("$build/$target/release/game-client"); done
lipo -create -output "$program" "${programs[@]}"

"$program" --preview "$item" --icon --screenshot "$new/icon.png"
mkdir "$new/icon.iconset"
# Macs make the smaller ones. With one of 16 or 32 in the file, macOS 27 puts a gray frame around it.
for size in 128 256 512; do
  sips -z $size $size "$new/icon.png" --out "$new/icon.iconset/icon_${size}x$size.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$new/icon.png" --out "$new/icon.iconset/icon_${size}x$size@2x.png" >/dev/null
done
iconutil --convert icns --output "$app/Contents/Resources/$name.icns" "$new/icon.iconset"

cat >"$app/Contents/Info.plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>$name</string>
  <key>CFBundleIconFile</key><string>$name</string>
  <key>CFBundleIdentifier</key><string>io.github.jacoberrol.game</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
  <key>LSMinimumSystemVersion</key><string>$oldest</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>This is needed to join a server in your home network.</string>
</dict>
</plist>
END
plutil -lint -s "$app/Contents/Info.plist"
# Not from Apple, but without any signature, Macs with Apple processors refuse to start it.
codesign --force --sign - "$app"

# The first part of the guide, without the marks for headings.
sed '/^## Open it on Windows/,/^## Play alone/{ /^## Play alone/!d; }; /^## If something/,$d; s/^##* *//' docs/play.md >"$new/$name/Read me first.txt"

zip=$build/$name.zip
rm -f "$zip"
ditto -c -k --norsrc --noextattr --keepParent "$new/$name" "$zip"

# Checks what friends get.
fail() { echo "$1" >&2 && rm -f "$zip" && exit 1; }
ditto -x -k "$zip" "$new/unzipped"
app=$new/unzipped/$name/$name.app
program=$app/Contents/MacOS/$name
codesign --verify --deep --strict "$app" || fail "The signature is not valid"
[ "$(lipo -archs "$program")" = "x86_64 arm64" ] || fail "A processor is missing"
[ "$("$program" --version)" = "game-client $version" ] || fail "The program does not start"
if otool -L "$program" | grep '^\t' | grep -qv '^\t/\(usr/lib\|System/Library\)/'; then
  fail "It needs a library that other Macs do not have"
fi
[ "$(otool -l "$program" | grep -c "minos $oldest\$")" = 2 ] || fail "It is not for macOS $oldest"
if grep -rqaF -e "$HOME" -e "$USER" "$new/unzipped"; then fail "It contains paths of this computer"; fi
echo "$zip"
