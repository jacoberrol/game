#!/usr/bin/env bash
# Checks agent-times.py on a small made-up log.
set -euo pipefail
cd "$(dirname "$0")"

logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT

python3 -I - "$logs" <<'EOF'
import json, sys

def at(s): return f"2026-01-01T10:{s // 60:02}:{s % 60:02}Z"
def line(kind, s, content, **more): return dict(type=kind, timestamp=at(s), message=dict(content=content, **more))
def use(s, i, command): return line("assistant", s, [dict(type="tool_use", id=i, name="Bash", input=dict(command=command))])
def result(s, i): return line("user", s, [dict(type="tool_result", tool_use_id=i, content="")])
def end(s): return line("assistant", s, [dict(type="text", text="done")], stop_reason="end_turn")

lines = [
    line("user", 0, "start"),
    # A minute of thinking, then a check that moves to the background and ends at 360 s.
    use(60, "a", "./check.sh"),
    result(240, "a") | dict(toolUseResult=dict(backgroundTaskId="x")),
    use(250, "b", "for i in 1 2 3; do sleep 5; done"),
    line("user", 360, "<task-notification><tool-use-id>a</tool-use-id></task-notification>"),
    # Waiting counts only once the check is over.
    result(420, "b"),
    end(480),
    # The ten minutes between two rounds do not count.
    line("user", 1080, "next round"),
    # The loop only delays the check. The turn ends before the check does, at 1320 s.
    use(1140, "c", "until [ -f x ]; do sleep 1; done; ./check.sh"),
    result(1200, "c") | dict(toolUseResult=dict(backgroundTaskId="y")),
    end(1200),
    line("user", 1320, "<task-notification><tool-use-id>c</tool-use-id></task-notification>"),
    # Writing a script that checks is not checking, and building in a loop is building.
    use(1380, "d", "cat > a.sh <<'E'\n./check.sh\nE\ncargo test"),
    result(1440, "d"),
    use(1440, "e", "for x in 1 2; do cargo build; sleep 1; done"),
    result(1500, "e"),
    # Three ways to wait for CI, for one, two and four minutes, then a wait for something else.
    use(1500, "f", "gh pr checks 1 --watch"),
    result(1560, "f"),
    use(1560, "g", "sleep 120; gh pr checks 1"),
    result(1680, "g"),
    use(1680, "h", "until gh pr checks 1; do sleep 20; done"),
    result(1920, "h"),
    use(1920, "i", "until [ -f x ]; do sleep 1; done; sleep 2; gh pr checks 1"),
    result(1980, "i"),
    end(1980),
]
with open(sys.argv[1] + "/agent-1.jsonl", "w") as f:
    f.write("\n".join(map(json.dumps, lines)))
EOF

# Minutes: total, claude, checks, ci wait, tests, build, run, github, waiting, read/edit
want="all 23.0 4.0 8.0 7.0 1.0 1.0 0.0 0.0 2.0 0.0"
got=$(./agent-times.py --no-github "$logs" | awk '$1 == "all" { $1 = $1; print }')
if [[ $got != "$want" ]]; then
  printf 'want %s\ngot  %s\n' "$want" "$got"
  exit 1
fi
