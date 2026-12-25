#!/usr/bin/env python3
"""Shows where the Rust code grows: its size, its largest files, its longest and most complex
functions, and what may be unused.

Give an older commit to see what changed since then. It only reads, apart from a build folder
of its own. The first run is slow, because it checks every dependency once. Run it on
committed or at least staged code: files that git does not know are left out.
"""
import argparse
import fcntl
import json
import os
import re
import subprocess
import tempfile
import tomllib
from collections import Counter
from pathlib import Path

# From here on a function is listed. These are no limits to stay under.
COMPLEX, LONG = 12, 60
LINTS = {"clippy::cognitive_complexity": "complex", "clippy::too_many_lines": "long"}
LOCK = os.environ.get("GAME_HEAVY_LOCK", "/tmp/game-heavy.lock")
ITEM = r"(?:fn|struct|enum|trait|type|const|static)\s+(?!fn\b)"


def git(*args, folder="."):
    return subprocess.run(["git", "-C", folder, *args], capture_output=True, check=True).stdout


def split_tests(path, text):
    """The code and the test lines of a file, without blank lines and comments."""
    code, tests, inside = [], [], None
    for line in text.splitlines():
        bare = line.strip()
        indent = line[: len(line) - len(line.lstrip())]
        if inside is None and bare == "#[cfg(test)]":
            inside = indent
        if bare and not bare.startswith("//"):
            (code if inside is None and "tests" not in path.parts else tests).append(re.sub(r"\s//.*", "", line))
        # Formatted code ends an item with one of these, as far in as the item began.
        if inside == indent and not bare.startswith(("#", "//")) and bare.endswith((";", ",", "}")):
            inside = None
    return "\n".join(code), "\n".join(tests)


def clippy(root, build):
    """The functions over each limit, as {(file, name): number}."""
    with tempfile.TemporaryDirectory() as conf, open(LOCK, "a") as lock:
        limits = f"cognitive-complexity-threshold = {COMPLEX}\ntoo-many-lines-threshold = {LONG}\n"
        Path(conf, "clippy.toml").write_text(limits)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print(f"waiting for another heavy run to release {LOCK}", flush=True)
            fcntl.flock(lock, fcntl.LOCK_EX)
        command = ["cargo", "clippy", "--workspace", "--locked", "--message-format=json", "--target-dir", build, "--"]
        command += [word for lint in LINTS for word in ("-W", lint)]
        # check.sh makes warnings fail a build, but here they are the result.
        env = os.environ | {"CLIPPY_CONF_DIR": conf, "CARGO_BUILD_WARNINGS": "warn"}
        run = subprocess.run(command, cwd=root, env=env, capture_output=True, text=True)
    if run.returncode:
        raise SystemExit(f"clippy failed, so nothing was measured\n{run.stderr}")
    found = {"complex": {}, "long": {}}
    for line in run.stdout.splitlines():
        message = json.loads(line).get("message") or {}
        kind = LINTS.get((message.get("code") or {}).get("code"))
        if not kind:
            continue
        span = next(s for s in message["spans"] if s["is_primary"])
        path = Path(root, span["file_name"])
        name = re.search(r"\bfn (\w+)", "\n".join(path.read_text().splitlines()[span["line_start"] - 1 :]))
        key = span["file_name"], name[1] if name else f"line {span['line_start']}"
        number = int(re.search(r"\((\d+)/\d+\)", message["message"])[1])
        found[kind][key] = max(number, found[kind].get(key, 0))
    for kind, functions in found.items():
        if not functions:
            raise SystemExit(f"clippy ran but reported no {kind} function, so it probably measured nothing")
    return found


def unused_code(code, tests):
    """Public names that only their definition or tests mention."""
    every = "\n".join(code.values())
    skip = rf"\b{ITEM}\w+|\bpub(?:\([^)]*\))? use [^;]*;|^impl(?:<[^>]*>)? \w+(?:<[^>]*>)? \{{"
    uses = Counter(re.findall(r"\w+", re.sub(skip, "", every, flags=re.M)))
    in_tests = set(re.findall(r"\w+", "\n".join(tests.values())))
    public = rf"\bpub(?:\([^)]*\))? (?:const |async |unsafe )*{ITEM}(\w+)"
    names = [(path, name) for path, text in code.items() for name in re.findall(public, text) if not uses[name]]
    return [f"{path} {name} ({'only tests' if name in in_tests else 'nothing'})" for path, name in names]


def unused_files(texts):
    found = []
    for path in texts:
        # Cargo, GitHub, git and Claude Code find these by their place.
        if path.parts[0].startswith(".") or path.name in ("Cargo.toml", "Cargo.lock", "main.rs", "lib.rs", "build.rs"):
            continue
        if str(path) in ("README.md", "CLAUDE.md", "rust-toolchain.toml") or path.parent.name == "tests" and path.suffix == ".rs":
            continue
        name = rf"(?<![\w-]){re.escape(path.name)}\b"
        if path.suffix == ".rs":
            name += rf"|\bmod {path.parent.name if path.name == 'mod.rs' else path.stem}\b"
        if not any(re.search(name, text) for other, text in texts.items() if other != path):
            found.append(str(path))
    return found


def unused_dependencies(texts, rust):
    found, shared, wanted = [], set(), set()
    for path in texts:
        if path.name != "Cargo.toml":
            continue
        manifest = tomllib.loads(texts[path])
        shared |= set(manifest.get("workspace", {}).get("dependencies", {}))
        source = "\n".join(text for other, text in rust.items() if path.parent in other.parents)
        for table in ("dependencies", "dev-dependencies", "build-dependencies"):
            for name in manifest.get(table, {}):
                wanted.add(name)
                if not re.search(rf"\b{name.replace('-', '_')}\b", source):
                    found.append(f"{path} {name}")
    return found + [f"Cargo.toml {name}" for name in sorted(shared - wanted)]


def measure(root, files, build):
    texts = {Path(f): Path(root, f).read_text(errors="ignore") for f in files if Path(root, f).is_file()}
    parts = {path: split_tests(path, text) for path, text in texts.items() if path.suffix == ".rs"}
    code = {path: part[0] for path, part in parts.items()}
    tests = {path: part[1] for path, part in parts.items()}
    sizes = {(str(path), ""): len(text.splitlines()) for path, text in code.items() if text}
    return clippy(root, build) | {
        "files": sizes,
        "code": sum(sizes.values()),
        "tests": sum(len(text.splitlines()) for text in tests.values()),
        "unused code": unused_code(code, tests),
        "unused files": unused_files(texts),
        "unused dependencies": unused_dependencies(texts, {path: "\n".join(part) for path, part in parts.items()}),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("before", nargs="?", metavar="COMMIT", help="compare with this older commit")
    parser.add_argument("--top", type=int, default=10, metavar="N", help="how many files and functions to list")
    args = parser.parse_args()

    root = git("rev-parse", "--show-toplevel").decode().strip()
    # All worktrees share one folder, so that only the first run checks the dependencies.
    common = git("rev-parse", "--path-format=absolute", "--git-common-dir").decode().strip()
    build = str(Path(common).parent / "target/tidy")
    before = None
    if args.before:
        with tempfile.TemporaryDirectory() as old:
            archive = git("archive", args.before, folder=root)
            subprocess.run(["tar", "-x", "-C", old], input=archive, check=True)
            names = git("ls-tree", "-rz", "--name-only", args.before, folder=root).decode()
            before = measure(old, names.split("\0")[:-1], build)
    now = measure(root, git("ls-files", "-z", folder=root).decode().split("\0")[:-1], build)

    def row(name, number, old):
        change = "" if before is None else f"{old:8}{number - old:+8}" if old is not None else f"{'-':>8}{'new':>8}"
        print(f"{name:60}{number:8}{change}")

    def size(result, key):
        return result[key] if isinstance(result[key], int) else len(result[key])

    print(f"{'':60}{'now':>8}" + (f"{'before':>8}{'change':>8}" if before else ""))
    rows = {
        "code": "lines of code",
        "tests": "lines of tests",
        "long": f"functions over {LONG} lines",
        "complex": f"functions over complexity {COMPLEX}",
        "unused code": "public names that may be unused",
        "unused files": "files that may be unused",
        "unused dependencies": "dependencies that may be unused",
    }
    for key, name in rows.items():
        row(name, size(now, key), before and size(before, key))
    for key, title in (("files", "largest files, lines of code"), ("long", "longest functions, lines"), ("complex", "most complex functions")):
        print(f"\n{title}")
        for name, number in sorted(now[key].items(), key=lambda item: -item[1])[: args.top]:
            row(" ".join(name).strip(), number, before and before[key].get(name))
    print("\nmay be unused; a hint from a search over names, so check each before removing it")
    for key in ("unused code", "unused files", "unused dependencies"):
        for name in now[key]:
            print(f"{key.split()[1]:13}{name}{' new' if before and name not in before[key] else ''}")


if __name__ == "__main__":
    main()
