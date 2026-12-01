#!/usr/bin/env python3
"""
Authoritative stale-source decision for Verus sync manifests.

This is the ONE place where the “is this stale?” classification is defined
for both `proofs/verus/check_sync.py` and `scripts/repin_stale_sources.py`.

The classification uses the same semantics as `check_sync.source_state`:
  * "worktree" — the recorded sha is a prefix (or the full digest) of the file
    on disk.
  * "head"     — the recorded sha matches the committed blob at HEAD, and the
    worktree copy is dirty (so the committed blob is the repository state the
    row actually describes).
  * "" (empty) — stale: the recorded sha matches neither the worktree file nor
    the committed blob.

This helper deliberately does not add a second rule. It mirrors
`check_sync.digest_matches` / `check_sync.source_state` behavior from those
functions' documented rules, so the two tools compute the same stale
classification from the same definitions.
"""

from __future__ import annotations

import hashlib
import pathlib
import re
import subprocess
import sys


REPO = pathlib.Path("/home/john/src/sh2loop/sh2perl")
VERUS = "/home/john/verus-0.2026.10.18.7d82994/verus"

# Match the exact recorded-sha validity rule used by check_sync.digest_matches:
# a recorded source sha must be 12-64 hex chars (12-char prefix up to full 64).
HEX_RECORDED = re.compile(r"^[0-9a-f]{12,64}$")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_path(path: pathlib.Path) -> str:
    return sha256_bytes(path.read_bytes())


def digest_matches(recorded: str, path: pathlib.Path) -> bool:
    """Check_sync.digest_matches semantics: recorded must be a leading prefix
    (12+ hex) of THIS file's sha256, or the full 64-char digest."""
    if not HEX_RECORDED.match(recorded):
        return False
    return sha256_path(path).startswith(recorded)


def digest_matches_bytes(recorded: str, data: bytes) -> bool:
    """Check_sync.digest_matches_bytes semantics: recorded must be a leading
    prefix (12+ hex) of the sha256 of `data`."""
    if not HEX_RECORDED.match(recorded):
        return False
    return sha256_bytes(data).startswith(recorded)


def committed_bytes(rel: str) -> bytes | None:
    """check_sync.committed_bytes semantics: file bytes as committed at HEAD,
    or None when there is no git work tree / path is not tracked/committed."""
    try:
        r = subprocess.run(
            ["git", "show", f"HEAD:{rel}"],
            cwd=str(REPO),
            capture_output=True,
            timeout=120,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if r.returncode != 0:
        return None
    return r.stdout


def worktree_dirty(rel: str) -> bool:
    """check_sync.worktree_dirty semantics: does the worktree copy of `rel`
    differ from HEAD (staged or not)?"""
    try:
        r = subprocess.run(
            ["git", "status", "--porcelain", "--", rel],
            cwd=str(REPO),
            capture_output=True,
            text=True,
            timeout=120,
        )
    except (OSError, subprocess.TimeoutExpired):
        return False
    return r.returncode == 0 and r.stdout.strip() != ""


def source_state(recorded: str, path: pathlib.Path, rel: str) -> str:
    """The authoritative stale decision.

    Returns exactly one of:
      * "worktree" — recorded matches the file on disk.
      * "head"     — recorded matches the committed blob at HEAD, and the
        worktree copy is dirty.
      * "" (empty) — stale: recorded matches neither.

    Semantics are the same as `check_sync.source_state`.
    """
    if digest_matches(recorded, path):
        return "worktree"
    if worktree_dirty(rel):
        blob = committed_bytes(rel)
        if blob is not None and digest_matches_bytes(recorded, blob):
            return "head"
    return ""


def source_worktree_clean(rel: str) -> bool:
    """Does the worktree file match the committed blob at HEAD, by sha256 of
    raw bytes? This is the "clean source" determination the repin pass uses as
    one input to the stale decision; it is the shared, documented version of the
    same rule repin previously re-derived as live == committed.

    Because `source_state` treats worktree and committed as identical whenever the
    worktree is clean, this is not a second stale rule — it is just the clean-vs-dirty
    fact, exposed so both tools can reason about the same source-file state.
    """
    blob = committed_bytes(rel)
    if blob is None:
        return False
    p = REPO / rel
    if not p.is_file():
        return False
    return sha256_path(p) == sha256_bytes(blob)


# Backward/compat alias used by repin_stale_sources.py today.
worktree_clean = source_worktree_clean


def is_stale(recorded: str, path: pathlib.Path, rel: str) -> bool:
    """Convenience for the repin pass: True iff `source_state` returns stale."""
    return source_state(recorded, path, rel) == ""


if __name__ == "__main__":
    print("scripts/stale_state.py: authoritative stale decision helper", file=sys.stderr)
    print("Importable as `import scripts.stale_state as stale_state`.", file=sys.stderr)
    sys.exit(0)
