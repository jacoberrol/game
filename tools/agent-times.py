#!/usr/bin/env python3
"""Shows where agents spend their time, from the logs Claude Code keeps on this computer.

Prints one line per agent, how long full checks take when other agents are building, the
time from opened to merged for each pull request, and the slowest steps. It only reads.
Without a folder it uses the newest session of this project.
"""
import argparse
import json
import re
import subprocess
from collections import defaultdict
from datetime import datetime
from pathlib import Path
from statistics import median

# What a command is; the first match wins.
KINDS = [
    ("checks", r"check\.sh"),
    ("ci wait", r"CI_LOOP|gh (pr checks|run) .*--?watch"),
    ("tests", r"cargo (test|nextest)"),
    ("build", r"cargo (build|run|clippy|check|play|serve|solo|doc|install)"),
    ("waiting", r"WAIT_LOOP"),
    ("ci wait", r"\bsleep \d.*gh (pr checks|run (view|list))"),
    ("run", r"game-(client|server|bot|assets)|--screenshot|target/(debug|release)/|python3|sleep \d"),
    ("github", r"\bgh |git (fetch|push|pull|clone)|tools/issue\.sh"),
]
# When steps overlap, the second counts for the first of these. Waiting is for something
# that already runs, so it counts only when nothing else does.
ORDER = ["checks", "ci wait", "tests", "build", "run", "github", "waiting", "read/edit"]
COLUMNS = ["claude"] + ORDER


def when(text):
    return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


def hide_wait(loop):
    if re.search(r"(^|[;&]|\bdo)\s*(cargo|\S*check\.sh)\b", loop[0]):
        return loop[0]
    return "CI_LOOP" if re.search(r"gh (pr checks|run (view|list))", loop[0]) else "WAIT_LOOP"


def kind_of(name, command):
    if name == "Bash":
        # Writing a script is not running it, and neither is printing one.
        command = re.sub(r"<<-?\s*['\"]?(\w+)['\"]?.*?\n\s*\1\b", "", command, flags=re.S)
        # A loop that sleeps waits for something else, unless it does the work itself.
        command = re.sub(r"\b(for|until|while)\b((?!\bdone\b).)*\bsleep \d((?!\bdone\b).)*\bdone\b", hide_wait, command, flags=re.S)
        command = re.sub(r"\b(cat|sed -n \S+|head|less) [^;&|\n]*", "", command)
        for label, pattern in KINDS:
            if re.search(pattern, command, re.S):
                return label
    return "read/edit"


def read(path):
    """The steps of one agent, and its runs: the times from a message to the end of its turn."""
    steps, runs, moved, busy, handed_back = {}, [], set(), False, False
    for line in path.open():
        entry = json.loads(line)
        if "timestamp" not in entry:
            continue
        time, type_ = when(entry["timestamp"]), entry.get("type")
        # A command over the time limit moves to the background. This tells its real end.
        if type_ in ("user", "attachment") and "<task-notification>" in line:
            for id_ in re.findall(r"<tool-use-id>(\w+)</tool-use-id>", line):
                if id_ in moved:
                    steps[id_]["end"] = time
                    moved.discard(id_)
        if type_ not in ("user", "assistant"):
            continue
        message = entry.get("message") or {}
        content = message.get("content")
        blocks = content if isinstance(content, list) else []
        results = [b for b in blocks if b.get("type") == "tool_result"]
        if not runs or (type_ == "user" and not results and not busy):
            # An agent that ended its turn to wait for its own command was not idle.
            if not runs or handed_back or "<task-notification>" not in line:
                runs.append([time, time])
            busy, handed_back = True, False
        for block in blocks:
            if block.get("type") == "tool_use" and block["id"] not in steps:
                given = block["input"]
                steps[block["id"]] = {
                    "start": time,
                    "end": None,
                    "kind": kind_of(block["name"], str(given.get("command", ""))),
                    "what": str(given.get("description") or given.get("file_path") or block["name"]),
                }
        for block in results:
            step = steps.get(block["tool_use_id"])
            if step and step["end"] is None:
                step["end"] = time
                if "backgroundTaskId" in line:
                    moved.add(block["tool_use_id"])
        if type_ == "assistant":
            handed_back = handed_back or any(b.get("name") == "SubagentHandback" for b in blocks)
            busy = message.get("stop_reason") != "end_turn" and not handed_back
        runs[-1][1] = time
    return [s for s in steps.values() if s["end"]], runs


def split(steps, runs):
    """Seconds per kind. Time that no command covers is Claude thinking and writing."""
    total = defaultdict(float)
    for start, end in runs:
        inside = [s for s in steps if s["start"] < end and s["end"] > start]
        edges = {start, end}
        for step in inside:
            edges |= {max(start, step["start"]), min(end, step["end"])}
        edges = sorted(edges)
        for a, b in zip(edges, edges[1:]):
            active = [s["kind"] for s in inside if s["start"] <= a and s["end"] >= b]
            total[min(active, key=ORDER.index) if active else "claude"] += b - a
    return total


def covered(spans):
    total, last = 0, 0
    for start, end in sorted(spans):
        total += max(0, end - max(start, last))
        last = max(last, end)
    return total


def print_crowding(heavy):
    """Full checks, grouped by how many other agents were building or testing meanwhile."""
    groups = defaultdict(list)
    for start, end, kind, agent in heavy:
        if kind != "checks" or end - start < 40:  # Shorter ones failed early.
            continue
        shared = sum(max(0, min(end, b) - max(start, a)) for a, b, _, other in heavy if other != agent)
        others = shared / (end - start)
        groups["alone" if others < 0.5 else "about one other" if others < 1.5 else "two or more"].append(end - start)
    print("\nfull checks, median minutes, by how many other agents were building")
    for name in ("alone", "about one other", "two or more"):
        if groups[name]:
            print(f"{name:20}{median(groups[name]) / 60:6.1f}  ({len(groups[name])} runs)")


def print_pulls(agents):
    fields = "number,title,createdAt,mergedAt,closingIssuesReferences"
    command = ["gh", "pr", "list", "--state", "merged", "--limit", "200", "--json", fields]
    pulls = json.loads(subprocess.run(command, capture_output=True, text=True, check=True).stdout)
    print(f"\n{'pull request, minutes':52} {'open':>6} {'worked':>6} {'idle':>6} {'reviews':>7}")
    for pull in sorted(pulls, key=lambda p: p["number"]):
        opened, merged = when(pull["createdAt"]), when(pull["mergedAt"])
        names = [f"PR {pull['number']}"] + [f"issue {i['number']}" for i in pull["closingIssuesReferences"]]
        mine = [(task, runs) for task, runs in agents if any(re.search(rf"{n}\b", task) for n in names)]
        if not mine:
            continue
        spans = [(max(opened, a), min(merged, b)) for _, runs in mine for a, b in runs if a < merged and b > opened]
        whole, worked = (merged - opened) / 60, covered(spans) / 60
        reviews = sum("eview" in task for task, _ in mine)
        title = f"#{pull['number']} {pull['title']}"[:51]
        print(f"{title:52} {whole:6.1f} {worked:6.1f} {whole - worked:6.1f} {reviews:7}")


def newest_session():
    root = Path(__file__).resolve().parent.parent
    if root.parent.name == "worktrees":  # An agent's copy; the logs belong to the project.
        root = root.parents[2]
    logs = Path.home() / ".claude/projects" / re.sub(r"[^A-Za-z0-9]", "-", str(root))
    found = sorted(logs.glob("*/subagents"), key=lambda f: f.stat().st_mtime)
    if not found:
        raise SystemExit(f"no agent logs in {logs}")
    return found[-1]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path, nargs="?", help="folder with agent-*.jsonl files")
    parser.add_argument("--since", metavar="TIME", help="skip agents started before, like 2026-12-24T20:00:00-05:00")
    parser.add_argument("--slow", type=int, default=15, metavar="N", help="how many slow steps to list")
    parser.add_argument("--no-github", action="store_true", help="skip the pull requests")
    args = parser.parse_args()

    rows, agents, heavy, slow = [], [], [], []
    roles = defaultdict(lambda: defaultdict(float))
    for path in (args.folder or newest_session()).glob("agent-*.jsonl"):
        about = path.with_name(path.stem + ".meta.json")
        about = json.loads(about.read_text()) if about.exists() else {}
        role, task = about.get("agentType", "unknown"), about.get("description", path.stem)
        steps, runs = read(path)
        if not runs or (args.since and runs[0][0] < when(args.since)):
            continue
        total = split(steps, runs)
        rows.append((runs[0][0], role, task, total))
        agents.append((task, runs))
        for kind, seconds in total.items():
            roles[role][kind] += seconds
            roles["all"][kind] += seconds
        for step in steps:
            slow.append((step["end"] - step["start"], step["kind"], role, task, step["what"]))
            if step["kind"] in ("checks", "tests", "build"):
                heavy.append((step["start"], step["end"], step["kind"], path.stem))
    if not rows:
        raise SystemExit("no agents found")

    def minutes(total):
        return f"{sum(total.values()) / 60:6.1f} " + " ".join(f"{total[c] / 60:9.1f}" for c in COLUMNS)

    head = f"{'total':>6} " + " ".join(f"{c:>9}" for c in COLUMNS)
    print(f"{'agent, minutes':51}{head}")
    for start, role, task, total in sorted(rows, key=lambda r: r[0]):
        print(f"{datetime.fromtimestamp(start):%H:%M} {role[:9]:9} {task[:34]:35}{minutes(total)}")

    print(f"\n{'role, minutes':20}{head}")
    everyone = roles.pop("all")
    for role, total in [*roles.items(), ("all", everyone)]:
        print(f"{role[:19]:20}{minutes(total)}")
    whole = sum(everyone.values()) or 1
    print(f"{'share':20}{'100%':>6} " + " ".join(f"{everyone[c] / whole:9.0%}" for c in COLUMNS))

    print_crowding(heavy)
    if not args.no_github:
        print_pulls(agents)
    print("\nslowest steps")
    for seconds, kind, role, task, what in sorted(slow, reverse=True)[: args.slow]:
        print(f"{seconds:6.0f} s  {kind:9} {role[:9]:9} {task[:32]:33}{what[:80]}")


if __name__ == "__main__":
    main()
