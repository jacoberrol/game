#!/usr/bin/env bash
# Shares compiled libraries between worktrees, so agents do not each compile
# them from scratch. Copies are macOS file clones: quick, and they take almost
# no disk space until files change.
#
#   tools/warm-build.sh          give this worktree a copy, if it has no build yet
#   tools/warm-build.sh update   publish the main checkout's build for others to copy
#
# Without a published copy, or off macOS, it does nothing and cargo builds as usual.
set -euo pipefail

here=$(git rev-parse --show-toplevel)
main=$(git worktree list --porcelain | sed -n '1s/^worktree //p')
warm=$main/.claude/warm-target

case ${1:-} in
  "")
    if [ -e "$here/target" ] || [ ! -d "$warm" ]; then exit 0; fi
    # Copy under another name first, so an interrupted copy is never used.
    partial=$here/target.partial.$$
    trap 'rm -rf "$partial"' EXIT
    if cp -cRp "$warm" "$partial" 2>/dev/null && [ ! -e "$here/target" ]; then
      mv "$partial" "$here/target"
    else
      echo "warm-build: could not copy the shared build; compiling from scratch" >&2
    fi
    ;;
  update)
    if [ "$here" != "$main" ]; then
      echo "warm-build: run update in the main checkout, $main" >&2
      exit 1
    fi
    new=$warm.new.$$ old=$warm.old.$$
    trap 'rm -rf "$new" "$old"' EXIT
    cp -cRp "$main/target" "$new"
    if [ -d "$warm" ]; then mv "$warm" "$old"; fi
    mv "$new" "$warm"
    ;;
  *)
    echo "usage: tools/warm-build.sh [update]" >&2
    exit 2
    ;;
esac
