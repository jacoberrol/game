#!/usr/bin/env bash
# Keeps service keys in the macOS Keychain. Never prints them.
#
#   tools/secret.sh set <name>             store or replace a key (asks for it)
#   tools/secret.sh run <name> <command>   run a command with the key set
#
# For the name retro-diffusion, the command sees RETRO_DIFFUSION_API_KEY.
set -euo pipefail

usage() {
  echo "usage: tools/secret.sh set <name> | run <name> <command> [args...]" >&2
  exit 2
}

[ $# -ge 2 ] || usage
action=$1 name=$2
shift 2
[[ $name =~ ^[a-z][a-z0-9-]*$ ]] || usage
item="game-$name"

case $action in
  set)
    [ $# -eq 0 ] || usage
    if [ -t 0 ]; then printf 'Key for %s (hidden): ' "$name" >&2; fi
    IFS= read -rs key || true
    if [ -t 0 ]; then echo >&2; fi
    if ! [[ $key =~ ^[A-Za-z0-9._~+/=:-]+$ ]]; then
      echo "That does not look like a key. Nothing was stored." >&2
      exit 1
    fi
    # The command goes in on stdin: as an argument the key would show in the
    # process list, and security's own prompt cuts keys off at 128 characters.
    printf 'add-generic-password -U -a game -s "%s" -l "Game: %s API key" -w "%s"\n' \
      "$item" "$name" "$key" | security -i >/dev/null 2>&1 || true
    if [ "$(security find-generic-password -a game -s "$item" -w 2>/dev/null)" != "$key" ]; then
      echo "The Keychain did not store the key correctly." >&2
      exit 1
    fi
    echo "Stored $name." >&2
    ;;
  run)
    [ $# -ge 1 ] || usage
    status=0
    key=$(security find-generic-password -a game -s "$item" -w 2>/dev/null) || status=$?
    if [ "$status" -eq 44 ]; then
      echo "No key named $name. Store it with: tools/secret.sh set $name" >&2
      exit 1
    elif [ "$status" -ne 0 ]; then
      echo "Could not read $name from the Keychain (error $status). Is it locked?" >&2
      exit 1
    fi
    variable=$(tr 'a-z-' 'A-Z_' <<<"$name")_API_KEY
    export "$variable=$key"
    exec "$@"
    ;;
  *) usage ;;
esac
