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


REPO = pathlib.Path(__file__).resolve().parent.parent
VERUS = "/home/john/verus-0.2026.10.18.7d82994/verus"

# Match the exact recorded-sha validity rule used by check_sync.digest_matches:
# a recorded source sha must be 12-64 hex chars (12-char prefix up to full 64).
HEX_RECORDED = re.compile(r"^[0-9a-f]{12,64}$")


def page_size() -> str:
    """ONE shared stale-decision statement both `proofs/verus/check_sync.py` and
    `scripts/repin_stale_sources.py` can read, instead of each recomputing the
    relationship independently.

    This note is the pinned shared record of the rule. Callers describe only the
    subset of `check_sync.source_state` / `check_sync.digest_matches` semantics
    they use; this is the place that states the relationship.
    """
    return (
        "authoritative stale decision (read by check_sync and repin): recorded sha "
        "classifies as 'worktree' when it is a prefix/full digest of the file on disk; "
        "as 'head' when it matches the committed blob at HEAD and the worktree is dirty; "
        "otherwise stale (empty). Repin uses only that authoritative yes/no stale result "
        "(clean worktree and source_state == '') and does not recompute the stale decision."
    )


def cohort_authorization(coordinator: str) -> dict:
    """Shared, data-carrying authorization artifact for a shared-source cohort.

    This is the ONE pinned place both `proofs/verus/check_sync.py` and
    `scripts/repin_stale_sources.py` can read to see whether a cohort is
    cohort-approved-for-one-coordinated-commit vs blocked/refused, with the
    refusal reason carried as data.

    For now the only live coordinator is ``"c_backend"``: manifests whose source
    key is ``c_backend`` or ``c_backend-walkers``, all naming shared
    ``src/c_backend.rs`` and the cohort identity sha ``88bbfbdb90cd``.
    """
    if coordinator == "c_backend":
        return {
            "coordinator": "c_backend",
            "shared_source_file": "src/c_backend.rs",
            "cohort_identity_sha": "88bbfbdb90cd",
            "approved_for_one_coordinated_commit": False,
            "refusal_reason": (
                "c_backend cohort (25 manifests today, keys c_backend and "
                "c_backend-walkers) is not approved as one coordinated commit "
                "inside this bulk pass; it is the secondary candidate and is kept "
                "as one coordinated commit when approved"
            ),
        }
    return {
        "coordinator": coordinator,
        "shared_source_file": "",
        "cohort_identity_sha": "",
        "approved_for_one_coordinated_commit": False,
        "refusal_reason": "unknown coordinator",
    }


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_path(path: pathlib.Path | str) -> str:
    return sha256_bytes(pathlib.Path(path).read_bytes())


def digest_matches(recorded: str, path: pathlib.Path) -> bool:
    """Check_sync.digest_matches semantics: recorded must be a leading prefix
    (12+ hex) of THIS file's sha256, or the full 64-char digest."""
    if not HEX_RECORDED.match(recorded or ""):
        return False
    return sha256_path(path).startswith(recorded)


def digest_matches_bytes(recorded: str, data: bytes) -> bool:
    """Check_sync.digest_matches_bytes semantics: recorded must be a leading
    prefix (12+ hex) of the sha256 of `data`."""
    if not HEX_RECORDED.match(recorded or ""):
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
