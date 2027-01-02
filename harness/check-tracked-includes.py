#!/usr/bin/env python3
"""Fail if any src/ include_str!/include_bytes! target is missing or untracked.

Rust resolves include_str!/include_bytes! paths relative to the source file at
compile time. An ignored or untracked fixture can make a commit build locally
but fail in a clean checkout, so check both existence and the git index.
"""

from __future__ import annotations

import os
import pathlib
import re
import subprocess
import sys

INCLUDE_RE = re.compile(
    r'include_(?:str|bytes)!\s*\(\s*'
    r'(?:r(?P<hashes>#*)"(?P<raw>.*?)"(?P=hashes)|"(?P<escaped>(?:[^"\\]|\\.)*)")'
    r'\s*\)',
    re.S,
)


# Repo-selection variables from a caller's environment (for example a hook
# run by the parent repository) must not redirect these git calls away from
# the repository that contains this script.
_GIT_ENV_UNSET = (
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
)


def git(root: pathlib.Path, *args: str) -> subprocess.CompletedProcess[str]:
    env = {k: v for k, v in os.environ.items() if k not in _GIT_ENV_UNSET}
    return subprocess.run(
        ["git", "-C", str(root), *args],
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )


def include_path(match: re.Match[str]) -> str:
    if match.group("raw") is not None:
        return match.group("raw")
    escaped = match.group("escaped") or ""
    return escaped.replace('\\"', '"').replace("\\\\", "\\")


def main() -> int:
    script_root = pathlib.Path(__file__).resolve().parent.parent
    probe = git(script_root, "rev-parse", "--show-toplevel")
    if probe.returncode != 0:
        print(f"not a git checkout: {script_root}", file=sys.stderr)
        return 2
    root = pathlib.Path(probe.stdout.strip())
    src = root / "src"
    if not src.is_dir():
        print(f"no src directory: {src}", file=sys.stderr)
        return 2
    listed = git(root, "ls-files", "-z")
    if listed.returncode != 0:
        print(f"git ls-files failed: {listed.stderr.strip()}", file=sys.stderr)
        return 2
    tracked = set(listed.stdout.split("\0"))

    checked = 0
    failures: list[str] = []
    for source in sorted(src.rglob("*.rs")):
        text = source.read_text(encoding="utf-8", errors="replace")
        for match in INCLUDE_RE.finditer(text):
            checked += 1
            target = (source.parent / include_path(match)).resolve()
            try:
                rel = target.relative_to(root)
            except ValueError:
                failures.append(f"{source.relative_to(root)}: target outside repo: {target}")
                continue
            is_tracked = str(rel) in tracked
            exists = target.is_file()
            if exists and is_tracked:
                continue
            if not exists:
                detail = "missing from worktree"
                if is_tracked:
                    detail += " (tracked in index)"
            else:
                ignored = git(root, "check-ignore", "-q", "--", str(rel)).returncode == 0
                detail = "ignored and untracked" if ignored else "untracked"
            failures.append(
                f"{source.relative_to(root)} includes {rel}: {detail}"
            )

    if failures:
        print(f"FAIL: {len(failures)} include target(s) not usable from a clean checkout ({checked} checked):")
        for failure in failures:
            print(f"  {failure}")
        return 1
    print(f"OK: all {checked} include_str!/include_bytes! targets exist and are tracked")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
