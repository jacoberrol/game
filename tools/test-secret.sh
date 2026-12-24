#!/usr/bin/env bash
# Tests tools/secret.sh against a stand-in for the macOS security command, so it
# runs anywhere and never touches a real Keychain.
set -uo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export STORE=$work/store ARGS=$work/args PATH=$work:$PATH
mkdir "$STORE"

cat >"$work/security" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$ARGS"
case $1 in
  -i)
    IFS= read -r line
    item=$(sed -E 's/.* -s "([^"]*)".*/\1/' <<<"$line")
    [ -n "${CORRUPT:-}" ] && line='-w "cut"'
    sed -E 's/.* ?-w "([^"]*)".*/\1/' <<<"$line" >"$STORE/$item"
    ;;
  find-generic-password)
    [ -n "${LOCKED:-}" ] && exit 36
    cat "$STORE/$5" 2>/dev/null || exit 44
    ;;
esac
STUB
chmod +x "$work/security"

failed=0
check() {
  if [ "$2" = "$3" ]; then return; fi
  echo "FAIL: $1: expected '$2', got '$3'"
  failed=1
}
show='printf %s "$TEST_PROVIDER_API_KEY"'
long=$(printf 'k%.0s' {1..300})

output=$(echo "$long" | tools/secret.sh set test-provider 2>&1)
check "set succeeds" 0 $?
check "set does not print the key" "Stored test-provider." "$output"
check "a long key comes back whole" "$long" "$(tools/secret.sh run test-provider sh -c "$show")"

echo new-key | tools/secret.sh set test-provider 2>/dev/null
check "set replaces a key" new-key "$(tools/secret.sh run test-provider sh -c "$show")"
check "run itself prints nothing" "" "$(tools/secret.sh run test-provider true 2>&1)"
check "no key in arguments" 0 "$(grep -c -e new-key -e kkk "$ARGS")"

tools/secret.sh run test-provider sh -c 'exit 7'
check "run passes on the exit code" 7 $?
check "missing key" "No key named nope. Store it with: tools/secret.sh set nope" \
  "$(tools/secret.sh run nope echo ran 2>&1)"
check "locked Keychain" "Could not read test-provider from the Keychain (error 36). Is it locked?" \
  "$(LOCKED=1 tools/secret.sh run test-provider echo ran 2>&1)"

echo 'bad" key' | tools/secret.sh set quoted 2>/dev/null
check "a malformed key is refused" 1 $?
echo good-key | CORRUPT=1 tools/secret.sh set broken 2>/dev/null
check "a key stored wrongly is reported" 1 $?
tools/secret.sh run 'Bad Name' true 2>/dev/null
check "a bad name is refused" 2 $?

exit "$failed"
