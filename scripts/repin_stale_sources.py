#!/usr/bin/env python3
"""
Automatable repin pass for check_sync stale-source rows.

Stale decision (one authoritative source: scripts/stale_state.py):
- Both this pass and proofs/verus/check_sync.py derive "is this source stale?"
  from `stale_state.source_state` / `stale_state.repin_decision`. This tool
  keeps NO local stale-source rule of its own.
- Checker semantics (documented in stale_state.source_state):
  "worktree" = recorded matches the file on disk; "head" = recorded matches
  the committed blob at HEAD while the worktree is dirty; "" = stale.
- Repin subset (named rule `stale_state.RepinState.LIVE_WORKTREE` /
  `COMMITTED_HEAD` / `COHORT_IDENTITY`): the bulk pass acts only when
  `source_state == ""` AND the worktree is clean AND a committed blob exists
  at HEAD. Its selected target is then COMMITTED_HEAD (the committed blob
  sha256). Dirty worktrees (including the checker's accepted "head" state),
  no-committed-blob rows, and already-clear rows are excluded.
- Construction exclusions (these never make it into the repin list):
  * c_backend cohort: manifests whose source key resolves to src/c_backend.rs
    (key "c_backend" or "c_backend-walkers") — never folded into a bulk pass,
    keep as a separate coordinated commit. The c_backend cohort identity sha
    (88bbfbdb90cd) is a cohort marker, NOT the manifests' recorded source sha
    and NOT a source file digest.
  * no-committed-blob rows: manifests whose source file has no committed blob
    at HEAD (e.g. echo_return, type_query today).
  * dirty rows: manifests whose source file is dirty on disk today; these are
    excluded by the documented repin subset.
  * already-clear rows: manifests whose recorded prefix already matches the
    shared stale decision (e.g. split_fold_sync.txt, optimize_sync.txt,
    loop_int_lift_sync.txt today) — not stale, leave alone.

External report filter (NOT a construction exclusion):
- Report-scope holdouts live outside the construction logic. They keep a
  manifest out of the *reported* "would repin" line even though the pass's
  own construction classifies it as a repin candidate (clean source, recorded
  prefix != committed sha). The set below is session-specific.

What a repin does for one manifest:
1. Read the committed source file's sha256 (git show HEAD:<path>).
2. Replace ONLY the stale key prefix on the "# source sha:" line with that
   full committed sha256, keeping the proof sha and any other keys on the
   line untouched.
3. Add a one-line RE-PINNED note above the [pins] section if there isn't one
   already (avoids double-adding on a re-run). The note names the exact target
   identity selected by the named rule (COMMITTED_HEAD committed blob sha256,
   never the LIVE_WORKTREE digest or the COHORT_IDENTITY sha).
4. Leave [pins]/[guards]/[counts]/[exec] and UNMIRRORED rows untouched.
5. Stage ONLY that manifest.

Verification per repin (run after staging, before commit):
- python3 proofs/verus/check_sync.py --no-tests  (repo-wide; the repinned
  rows should clear; confirm no new regressions)
- verus --triggers-mode silent --rlimit 40 proofs/verus/<proof>.rs  (sibling
  proof still green; the manifest change does not touch the proof file)
- cargo build  (repo sanity; this repo is the debashl lib crate)

Usage:
  ./scripts/repin_stale_sources.py            # dry-run scope report
  ./scripts/repin_stale_sources.py --apply    # perform repins + staging
  ./scripts/repin_stale_sources.py --verify   # check_sync + sibling proofs + cargo build

The c_backend cohort must be handled as a separate coordinated commit, not by
this pass. This pass refuses any manifest whose source key is c_backend or
c_backend-walkers.
"""

from __future__ import annotations

import argparse
import datetime as _dt
import json
import pathlib
import re
import subprocess
import sys

import stale_state as ss

REPO = pathlib.Path("/home/john/src/sh2loop/sh2perl")
VERUS = "/home/john/verus-0.2026.10.18.7d82994/verus"
APPROVED_STATE_PATH = REPO / "scripts" / "cadet" / "v1" / "approved_state.json"

# c_backend cohort (explicit separate-change rule):
# Manifests whose source key resolves to the shared src/c_backend.rs
# (key "c_backend" or "c_backend-walkers") name one shared source sha
# (88bbfbdb90cd) across 25 manifests (one per manifest that carries that
# source key today). Re-pinning that one shared source sha across all of those
# manifests is handled as ONE coordinated logical change (one commit, one proof
# set, one verification run), not folded into the per-row/bulk stale-source
# pass and not refused per row. The cohort refusal text is therefore an explicit
# stated rule today: "not approved as one logical change in this pass"; the
# number below is descriptive of the current session, not a per-row judgment.

# Mapping from a "# source sha:" key to the source file it names.
SOURCE_KEY_TO_FILE: dict[str, str] = {
    "split_fold": "src/shir_passes/split_fold.rs",
    "c_backend": "src/c_backend.rs",
    "c_backend-walkers": "src/c_backend.rs",
    "shir": "src/shir.rs",
    "ir": "src/ir.rs",
    "shir_native_stmt": "src/transforms/shir_native_stmt.rs",
    "echo_return": "src/shir_passes/echo_return.rs",
    "type_query": "src/analysis/type_query.rs",
    "uae_terminators": "src/analysis/uae_terminators.rs",
    "optimize": "src/shir_passes/optimize.rs",
    "loop_int_lift": "src/transforms/loop_int_lift.rs",
}

# Report-scope holdout (external filter, not a construction exclusion).
# Set at module level so the construction pass can reference it. The set is
# session-specific: the construction pass returns the same clean-and-stale list
# independent of this set; the holdout influences only the reported summary.
REPORTED_SCOPE_EXCLUDE: set[str] = {"optimize_stmts_sync.txt", "uae_terminators_sync.txt"}


def _git(cmd, *, cwd=REPO):
    return subprocess.run(cmd, cwd=str(cwd), check=False, capture_output=True)


def run(cmd, *, cwd=REPO, check=True):
    r = _git(cmd, cwd=cwd)
    r.stdout = r.stdout.decode("utf-8", "replace")
    r.stderr = r.stderr.decode("utf-8", "replace")
    if check and r.returncode != 0:
        raise subprocess.CalledProcessError(r.returncode, cmd, output=r.stdout, stderr=r.stderr)
    return r


def parse_source_keys(line: str) -> dict[str, str]:
    """Return {key: sha_prefix} for a '# source sha:' line.

    Manifests record sha PREFIXES (12-64 hex chars), not always the full
    64-char sha256. The regex therefore accepts 12-64 hex.
    """
    m = re.search(r"# source sha:\s*(.+)$", line)
    if not m:
        return {}
    return {km.group(1): km.group(2) for km in re.finditer(r"([A-Za-z0-9_-]+)=([0-9a-f]{12,64})", m.group(1))}


def stale_list():
    """Return the clean-and-stale repin candidate list, independent of any
    report-scope exclude set.

    The construction pass uses only `stale_state.repin_decision` (the named
    repin state rule built on `stale_state.source_state`). The returned list is
    the construction result; REPORTED_SCOPE_EXCLUDE influences only the reported
    summary, not this list.

    Returns
    -------
    list[tuple[pathlib.Path, str, str, str, str]]
        Each row is (manifest, key, recorded, committed_sha256, source_rel).
    """
    manifests = sorted((REPO / "proofs/verus").glob("*_sync.txt"))
    stale: list[tuple[pathlib.Path, str, str, str, str]] = []

    for mf in manifests:
        text = mf.read_text()
        source_line = None
        for line in text.splitlines():
            if line.lstrip().startswith("# source sha:"):
                source_line = line
                break
        if source_line is None:
            continue
        keys = parse_source_keys(source_line)
        for key, old in keys.items():
            f = SOURCE_KEY_TO_FILE.get(key)
            if f is None:
                continue
            if key in _SHARED_SOURCE_KEYS() and not cohort_approved_for_one_coordinated_commit(key):
                continue

            decision = ss.repin_decision(old, REPO / f, f)
            if decision.eligible:
                stale.append((mf, key, old, decision.target_sha, f))

    return stale


def scope_report():
    manifests = sorted((REPO / "proofs/verus").glob("*_sync.txt"))
    touched: list[tuple[pathlib.Path, str, str, str, str]] = []
    excluded: list[tuple[pathlib.Path, str, str, str, str]] = []
    clear: list[tuple[str, str, str, str, str]] = []

    print("=== automatable repin pass: scope (dry-run, shared stale_state decision) ===")
    print(
        "stale decision source: scripts/stale_state.py source_state via named rule "
        "RepinState (LIVE_WORKTREE / COMMITTED_HEAD / COHORT_IDENTITY); "
        "subset: stale == (source_state == '') on clean-worktree rows, target COMMITTED_HEAD"
    )
    print(f"{'action':10} {'manifest':42} {'key':18} {'recorded':22} {'committed':22} {'file':34}")
    _reported_count = 0
    _held_count = 0
    _reported_rows: list[tuple[pathlib.Path, str, str, str, str]] = []
    _held_rows: list[tuple[pathlib.Path, str, str, str, str]] = []

    for mf in manifests:
        text = mf.read_text()
        source_line = None
        for line in text.splitlines():
            if line.lstrip().startswith("# source sha:"):
                source_line = line
                break
        if source_line is None:
            continue
        keys = parse_source_keys(source_line)
        for key, old in keys.items():
            f = SOURCE_KEY_TO_FILE.get(key)
            if f is None:
                continue
            if key in _SHARED_SOURCE_KEYS() and not cohort_approved_for_one_coordinated_commit(key):
                live_committed = _live_committed_sha(f)
                print(
                    f"{'COHORT(one-change)':18} {mf.name:42} {key:18} {old[:22]:22} "
                    f"{live_committed[:22]:22} {f:34}  "
                    f"# cohort identity sha {ss.COHORT_IDENTITY_SHA} (NOT manifest-recorded source sha)"
                )
                continue

            path = REPO / f
            decision = ss.repin_decision(old, path, f)
            if decision.reason == "no committed blob at HEAD":
                reason = "no committed blob at HEAD"
                excluded.append((mf, key, old, f, reason))
                print(f"{'EXCL':10} {mf.name:42} {key:18} {old[:22]:22} {'<no-commit>':22} {f:34}")
                continue

            committed_sha = decision.committed_sha
            if decision.reason == "dirty worktree":
                reason = f"dirty (live {decision.worktree_sha or ''} vs committed {committed_sha[:12]})"
                excluded.append((mf, key, old, f, reason))
                print(f"{'EXCL':10} {mf.name:42} {key:18} {old[:22]:22} {committed_sha[:22]:22} {f:34}  # dirty")
                continue

            if decision.reason == "already clear":
                clear.append((mf.name, key, old, committed_sha, f))
                print(f"{'CLEAR':10} {mf.name:42} {key:18} {old[:22]:22} {committed_sha[:22]:22} {f:34}")
                continue

            if decision.eligible:
                row = (mf, key, old, decision.target_sha, f)
                touched.append(row)
                print(f"{'REPIN':10} {mf.name:42} {key:18} {old[:22]:22} {decision.target_sha[:22]:22} {f:34}")
                if mf.name not in REPORTED_SCOPE_EXCLUDE:
                    _reported_rows.append(row)
                    _reported_count += 1
                else:
                    _held_rows.append(row)
                    _held_count += 1
            else:
                clear.append((mf.name, key, old, committed_sha, f))
                print(f"{'CLEAR':10} {mf.name:42} {key:18} {old[:22]:22} {committed_sha[:22]:22} {f:34}")

    print()
    n_with_source_line = 0
    n_without_source_line = 0
    total_keys = 0
    for mf in manifests:
        has = False
        for line in mf.read_text().splitlines():
            if line.lstrip().startswith("# source sha:"):
                has = True
                total_keys += len(parse_source_keys(line))
        if has:
            n_with_source_line += 1
        else:
            n_without_source_line += 1
    print(f"manifests scanned: {len(manifests)}")
    print(f"  with a '# source sha:' line: {n_with_source_line}")
    print(f"  without a '# source sha:' line: {n_without_source_line}")
    print(f"rows considered (key->file mappings on those source-sha lines): {total_keys}")
    print()
    print("=== reported scope summary ===")
    print(f"would repin (reported scope): {_reported_count}")
    for mf, key, old, comm, f in _reported_rows:
        print(f"  - {mf.name}: {key} {old} -> {comm} ({f})")
    if _held_rows:
        print(
            f"held out of reported scope (clean-and-stale by construction, excluded by request): {_held_count}"
        )
        for mf, key, old, comm, f in sorted(_held_rows, key=lambda x: x[0].name):
            print(f"  - {mf.name}: {key} {old} -> {comm} ({f})")
    print()
    print()
    print("=== shared-source cohort card ===")
    for key, card in _cohort_cards().items():
        print(f"  shared source key: {key}")
        print(f"    shared file: {card['shared_file']}")
        print(f"    manifest count: {card['manifest_count']}")
        print(f"    live committed sha256: {card['live_committed_sha256']}")
        print(
            f"    manifest-recorded source sha prefix (NOT cohort identity): "
            f"{card['recorded_prefix']}"
        )
        if card["cohort_identity_sha"]:
            print(
                "    cohort identity sha (cohort-level marker, NOT the manifest-recorded "
                f"source sha): {card['cohort_identity_sha']}"
            )
        print(f"    refusal reason: {card['refusal_reason']}")
        print(f"    authorization state: {card['authorization_state']}")
        print(
            f"    authorization record: {card['authorization_record']} "
            f"(cohort id {key}, approved_for_one_coordinated_commit="
            f"{str(card['authorization_state'] == 'approved').lower()})"
        )
        if card["approval_note"]:
            print(f"    approval note: {card['approval_note']}")
        for n in card["manifest_names"]:
            print(f"      - {n}")
        print()
    print("=== compact dry-run summary (independent of the full table) ===")
    _print_compact_dry_run_line(touched, _reported_count, _held_count)
    print()
    print(f"would exclude (by construction, incl. reported-scope holds): {len(excluded)}")
    for mf, key, old, f, why in excluded:
        print(f"  - {mf.name}: {key} — {why}")
    print(f"already clear: {len(clear)}")
    for mf_name, key, old, comm, f in clear:
        print(f"  - {mf_name}: {key} {old} is prefix of {comm} ({f})")
    return touched


def _validate_hex_recorded(value: str, label: str) -> bool:
    """Repin-path validation gate: reject any recorded value that is not a valid
    hex prefix/digest before any regex replacement.

    This keeps malformed source-sha lines from ever entering the repin column.
    The rule is the same one used by `stale_state.HEX_RECORDED` and
    `check_sync.digest_matches`.
    """
    if not ss.HEX_RECORDED.match(value):
        print(f"ABORT: {label} is not a valid hex prefix/digest: {value!r}")
        return False
    return True


def has_repinned_note(text: str) -> bool:
    """True when the manifest text already has a '# RE-PINNED' note."""
    return any(line.lstrip().startswith("# RE-PINNED") for line in text.splitlines())


def repin_manifest(manifest: pathlib.Path, key: str, new_sha: str, old_sha: str) -> bool:
    """Edit the manifest in place: update the key's sha on the source-sha line
    (replace the prefix with the full committed sha256), add a RE-PINNED note
    if missing. Returns True if any edit was made."""

    # Repin-path validation gate.
    if not _validate_hex_recorded(old_sha, f"recorded source sha for {key} in {manifest.name}"):
        return False
    if not _validate_hex_recorded(new_sha, f"committed source sha256 for {key} in {manifest.name}"):
        return False

    text = manifest.read_text()
    source_line_idx = None
    source_line = None
    for i, line in enumerate(text.splitlines()):
        if line.lstrip().startswith("# source sha:"):
            source_line_idx = i
            source_line = line
            break
    if source_line is None:
        print(f"SKIP {manifest.name}: no '# source sha:' line")
        return False

    recorded_match = re.search(rf"(?:^|\s){re.escape(key)}=([^\s]+)", source_line)
    if recorded_match is None:
        print(f"SKIP {manifest.name}: key {key} not on source-sha line")
        return False
    manifest_recorded = recorded_match.group(1)
    if not _validate_hex_recorded(
        manifest_recorded,
        f"manifest-recorded source sha for {key} in {manifest.name}",
    ):
        return False
    keys = parse_source_keys(source_line)
    if key not in keys:
        print(f"SKIP {manifest.name}: key {key} not on source-sha line")
        return False
    src_file = SOURCE_KEY_TO_FILE.get(key) or key
    decision = ss.repin_decision(old_sha, REPO / src_file, src_file)
    if decision.reason == "already clear":
        print(f"SKIP {manifest.name}: key {key} prefix {old_sha} already matches committed {new_sha}")
        return False
    if not decision.eligible:
        print(f"SKIP {manifest.name}: key {key} not eligible under shared stale rule ({decision.reason})")
        return False
    if decision.target_sha != new_sha:
        print(
            f"SKIP {manifest.name}: key {key} target identity mismatch "
            f"({decision.target} expects {decision.target_sha}, got {new_sha})"
        )
        return False

    # Replace only the stale key prefix with the full committed sha256, keep
    # the proof sha and any other keys on the line untouched.
    new_line = re.sub(
        rf"({re.escape(key)})=[0-9a-f]{{12,64}}",
        f"{key}={new_sha}",
        source_line,
        count=1,
    )
    if new_line == source_line:
        print(f"SKIP {manifest.name}: pattern did not match (unexpected)")
        return False

    lines = text.splitlines()
    lines[source_line_idx] = new_line

    # Add a one-line RE-PINNED note above [pins] if missing.
    if not has_repinned_note(text):
        pins_idx = None
        for i, line in enumerate(lines):
            if line.strip() == "[pins]":
                pins_idx = i
                break
        if pins_idx is None:
            pins_idx = len(lines)
        note = _repin_note(
            key, old_sha, new_sha, manifest.name, decision=decision, manifest_path=manifest
        )
        if not _enforce_repin_note_contract(note, decision):
            print(f"ABORT {manifest.name}: RE-PINNED note failed required-evidence contract")
            return False
        lines.insert(pins_idx, note)

    manifest.write_text("\n".join(lines) + "\n")
    return True


REPIN_NOTE_REQUIRED_EVIDENCE = (
    "# RE-PINNED",
    "target identity:",
    "stale_state.source_state",
    "worktree clean via stale_state.source_worktree_clean",
    "sibling proof",
    "evidence:",
)


def _enforce_repin_note_contract(
    note: str, decision: ss.RepinDecision | None = None
) -> bool:
    """Required-evidence contract enforced for every RE-PINNED note.

    Every note must name the target identity, the shared stale decision and
    worktree-clean evidence, and the sibling proof path + recorded/live sha.
    A note for a LIVE_WORKTREE target must also carry the explicit uncommitted
    worktree provenance warning.
    """
    missing = [token for token in REPIN_NOTE_REQUIRED_EVIDENCE if token not in note]
    if decision is not None and decision.target is ss.RepinState.LIVE_WORKTREE:
        for token in (
            "PROVENANCE:",
            "UNCOMMITTED worktree state",
            "names no committed repository blob",
        ):
            if token not in note:
                missing.append(token)
    if missing:
        print(f"FAIL: RE-PINNED note violates required-evidence contract; missing: {missing}")
        return False
    return True


def _repin_note(
    key: str,
    old_sha: str,
    new_sha: str,
    manifest_name: str,
    decision: ss.RepinDecision | None = None,
    manifest_path: pathlib.Path | None = None,
) -> str:
    """RE-PINNED note that states the exact target identity being recorded and the
    evidence behind the re-pin under the required-evidence contract.

    The target identity comes from the named shared rule `stale_state.repin_decision`
    (`RepinState.COMMITTED_HEAD` for every bulk repin), and the note names it
    explicitly: committed blob sha256 at HEAD, NOT the live worktree digest and,
    for cohort rows, NOT the c_backend cohort identity sha 88bbfbdb90cd.
    A LIVE_WORKTREE target adds a distinct PROVENANCE warning that it came from
    an uncommitted worktree state and names no committed repository blob.
    """
    src_file = SOURCE_KEY_TO_FILE.get(key) or key
    if decision is None:
        decision = ss.repin_decision(old_sha, REPO / src_file, src_file)
    if manifest_path is None:
        manifest_path = REPO / "proofs/verus" / manifest_name
    target_text = decision.target_identity_text()
    if key in _SHARED_SOURCE_KEYS():
        target_text += (
            f"; cohort identity sha {ss.COHORT_IDENTITY_SHA} is a cohort-level marker, "
            f"NOT the manifest-recorded source sha {new_sha}"
        )
    diagnosis = (
        f"source RECORDED {old_sha} is stale for {src_file} under the shared "
        "authoritative stale decision (stale_state.source_state == ''); "
        f"named repin rule selected {decision.target.value if decision.target else 'none'}."
    )

    proof_name = (
        manifest_name[: -len("_sync.txt")] + ".rs"
        if manifest_name.endswith("_sync.txt")
        else manifest_name
    )
    proof_rel = f"proofs/verus/{proof_name}"
    proof_path = REPO / proof_rel
    recorded_proof_sha = (
        _recorded_proof_sha(manifest_path) if manifest_path.is_file() else None
    )
    live_proof_sha = (
        ss.sha256_bytes(proof_path.read_bytes()) if proof_path.is_file() else ""
    )
    proof_match = bool(
        recorded_proof_sha and live_proof_sha.startswith(recorded_proof_sha)
    )
    sibling_evidence = (
        f"sibling proof {proof_rel}: recorded proof sha {recorded_proof_sha or '<none>'}, "
        f"live sha256 {live_proof_sha[:12] if live_proof_sha else '<missing>'} "
        f"(exists={proof_path.is_file()}, matches_recorded={proof_match})"
    )
    evidence = (
        f"evidence: target identity {target_text}; committed source sha256 {new_sha} "
        f"from `git show HEAD:{src_file}` (sha256 via stale_state.sha256_bytes); "
        f"worktree clean via stale_state.source_worktree_clean({src_file}) == True; "
        f"stale via stale_state.source_state({old_sha!r}, {src_file}, {src_file}) == ''; "
        f"{sibling_evidence}"
    )
    provenance = ""
    if decision.target is ss.RepinState.LIVE_WORKTREE:
        header = f"source re-pinned to LIVE_WORKTREE worktree state {src_file}"
        provenance = (
            f" PROVENANCE: repin target came from an UNCOMMITTED worktree state "
            f"(LIVE_WORKTREE sha256 {new_sha} of {src_file}); this target names "
            "no committed repository blob"
        )
    else:
        target_name = decision.target.value if decision.target else "NONE"
        header = f"source re-pinned to {target_name} committed blob {src_file}"
    note = (
        f"# RE-PINNED {_dt.date.today().isoformat()}: {header} "
        f"(target identity: {target_text}); {diagnosis} {evidence}{provenance}"
    )
    _enforce_repin_note_contract(note, decision)
    return note


def _repin_note_blocks(text: str) -> list[tuple[int, str]]:
    """Return (line_number, block_text) for every RE-PINNED note header.

    A block starts at a comment line whose stripped form begins "# RE-PINNED"
    and includes following contiguous comment lines (the note body/evidence)
    until a blank/non-comment line or the next RE-PINNED header.
    """
    lines = text.splitlines()
    blocks: list[tuple[int, str]] = []
    i = 0
    while i < len(lines):
        if lines[i].lstrip().startswith("# RE-PINNED"):
            start = i
            block = [lines[i]]
            j = i + 1
            while (
                j < len(lines)
                and lines[j].lstrip().startswith("#")
                and not lines[j].lstrip().startswith("# RE-PINNED")
            ):
                block.append(lines[j])
                j += 1
            blocks.append((start + 1, "\n".join(block)))
            i = j
        else:
            i += 1
    return blocks


# Explicit, tooling-checked exceptions for historical RE-PINNED prose annotations
# that are not pass-written "# RE-PINNED" note headers. Each entry is keyed by
# (manifest filename, stripped line text) and must carry a reason. A listed
# exception is accepted only for a line that still exists; missing exceptions
# and undocumented notes both fail validation.
REPIN_NOTE_DOCUMENTED_EXCEPTIONS: dict[tuple[str, str], str] = {
    (
        "analysis_sync.txt",
        "#   RE-PINNED 2026-11-30: the prior row named `22a7b4a6d9b8`, which is",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract re-audit rationale and has no pass-generated evidence block",
    (
        "arith_folds_sync.txt",
        "#   RE-PINNED 2026-11-28 (pin reproducibility): b872f6c06797 -> c5767ccaaa36,",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract pin-reproducibility rationale",
    (
        "capture_folds_sync.txt",
        "#   RE-PINNED 2026-11-28 (pin reproducibility): f76d26e31190 -> 79d9e2520f57,",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract pin-reproducibility rationale",
    (
        "elim_trio_sync.txt",
        "#   RE-PINNED 2026-11-28 (pin reproducibility): 3adb4e485152 -> 21dacdcb3df8,",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract pin-reproducibility rationale",
    (
        "escape_classes_sync.txt",
        "#   RE-PINNED 2026-11-28 (pin reproducibility): b1298e8ba779 is the blob of",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract pin-reproducibility rationale",
    (
        "list_folds_sync.txt",
        "#   RE-PINNED 2026-11-28 (pin reproducibility), both rows:",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract pin-reproducibility rationale",
    (
        "status_reads_sync.txt",
        "#   RE-PINNED 2026-11-29 (source moved by fd9e0015 \"Carry arithmetic source",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract source-move audit rationale",
    (
        "status_reads_traversal_sync.txt",
        "#   RE-PINNED 2026-11-29 (source moved by fd9e0015 \"Carry arithmetic source",
    ): "historical indented prose audit annotation, not a pass-written RE-PINNED note header; it records the pre-contract source-move audit rationale",
}


def validate_all_repin_notes(manifests_dir: pathlib.Path | None = None) -> bool:
    """Mechanically validate the required-evidence contract for ALL existing
    RE-PINNED notes in the manifests, not only newly generated notes.

    A note header is a comment line whose stripped form begins "# RE-PINNED".
    Its block (following contiguous comment lines) must satisfy the contract.
    Explicit historical exceptions must be listed in
    REPIN_NOTE_DOCUMENTED_EXCEPTIONS with a reason and must still exist.
    """
    root = manifests_dir or (REPO / "proofs/verus")
    ok = True
    checked = 0
    used_exceptions: set[tuple[str, str]] = set()
    for mf in sorted(root.glob("*_sync.txt")):
        text = mf.read_text()
        lines = text.splitlines()
        block_line_idxs: set[int] = set()
        blocks = _repin_note_blocks(text)
        for lineno, block in blocks:
            block_line_idxs.add(lineno - 1)
            # Mark all contiguous continuation lines consumed by this block.
            k = lineno
            while k < len(lines) and lines[k].lstrip().startswith("#") and not lines[k].lstrip().startswith("# RE-PINNED"):
                block_line_idxs.add(k)
                k += 1
            checked += 1
            if not _enforce_repin_note_contract(block, None):
                print(f"FAIL: {mf.name}:{lineno}: non-compliant RE-PINNED note")
                ok = False
        for idx, line in enumerate(lines):
            if idx in block_line_idxs:
                continue
            if "RE-PINNED" not in line:
                continue
            key = (mf.name, line.strip())
            if key in REPIN_NOTE_DOCUMENTED_EXCEPTIONS:
                used_exceptions.add(key)
                continue
            print(
                f"FAIL: {mf.name}:{idx + 1}: undocumented RE-PINNED annotation "
                f"(not in REPIN_NOTE_DOCUMENTED_EXCEPTIONS): {line.strip()}"
            )
            ok = False
    scanned_names = {mf.name for mf in root.glob("*_sync.txt")}
    stale_exceptions = {
        key for key in REPIN_NOTE_DOCUMENTED_EXCEPTIONS
        if key[0] in scanned_names
    } - used_exceptions
    for mf_name, line_text in sorted(stale_exceptions):
        print(
            f"FAIL: documented exception no longer matches a manifest line: "
            f"{mf_name}: {line_text}"
        )
        ok = False
    for key, reason in sorted(REPIN_NOTE_DOCUMENTED_EXCEPTIONS.items()):
        if key in used_exceptions and not reason.strip():
            print(f"FAIL: documented exception has empty reason: {key[0]}: {key[1]}")
            ok = False
    print(
        f"RE-PINNED note contract: {checked} note(s) checked, "
        f"{len(used_exceptions)} documented exception(s) used"
    )
    return ok


def _cohort_cards() -> dict[str, dict[str, object]]:
    """One cohort card per shared-source key that currently triggers cohort
    handling instead of per-row handling.

    A shared source is a source file named by at least
    `stale_state.SHARED_SOURCE_COHORT_MANIFEST_THRESHOLD` manifests on their
    `# source sha:` lines today. When a source is shared, re-pinning it is one
    coordinated logical change (one commit, one proof set, one verification
    run), not folded into the per-row bulk pass. The threshold and its recorded
    decision for c_backend and shir_native_stmt live in scripts/stale_state.py.

    Each card lists the fields an authorizer needs to decide:
      * manifest count
      * shared file
      * live committed sha256 (committed blob at HEAD today)
      * recorded prefix (the sha currently recorded on the cohort rows today)
      * refusal reason
      * authorization state (refused / approved)
      * approval note (only when approved)
      * manifest names
    """
    cards: dict[str, dict[str, object]] = {}
    seen: dict[str, list[str]] = {}
    for mf in sorted((REPO / "proofs/verus").glob("*_sync.txt")):
        for line in mf.read_text().splitlines():
            if line.lstrip().startswith("# source sha:"):
                for k, _ in parse_source_keys(line).items():
                    if k in SOURCE_KEY_TO_FILE:
                        seen.setdefault(k, []).append(mf.name)
                break
    for key, names in seen.items():
        if len(names) < ss.SHARED_SOURCE_COHORT_MANIFEST_THRESHOLD:
            continue
        f = SOURCE_KEY_TO_FILE[key]
        live_committed_sha256 = _live_committed_sha(f)
        recorded_prefix = ""
        for n in names:
            mf = REPO / "proofs/verus" / n
            source_line = next(
                (
                    line
                    for line in mf.read_text().splitlines()
                    if line.lstrip().startswith("# source sha:")
                ),
                None,
            )
            if source_line is not None:
                parsed = parse_source_keys(source_line)
                if key in parsed:
                    recorded_prefix = parsed[key]
                    break
        cards[key] = {
            "shared_file": f,
            "manifest_count": len(names),
            "live_committed_sha256": live_committed_sha256,
            "recorded_prefix": recorded_prefix,
            "cohort_identity_sha": ss.COHORT_IDENTITY_SHA if key in _SHARED_SOURCE_KEYS() else "",
            "refusal_reason": _cohort_refusal_reason(key, f, len(names)),
            "authorization_state": _cohort_authorization_state(key),
            "authorization_record": APPROVED_STATE_PATH.relative_to(REPO).as_posix(),
            "approval_note": _cohort_approval_note(key),
            "manifest_names": sorted(names),
        }
    return cards


def _cohort_refusal_reason(key: str, shared_file: str, manifest_count: int) -> str:
    """Why this shared source is NOT folded into the bulk repin pass.

    The reason is the same idea that already existed as refusal text; here it is
    a first-class field so the tooling can print, compare, and act on it.
    """
    if cohort_approved_for_one_coordinated_commit(key):
        return "none: cohort is approved for one coordinated commit"
    if key in _SHARED_SOURCE_KEYS():
        return (
            "c_backend cohort: shared-source re-pinning of "
            f"{shared_file} across {manifest_count} manifests is one coordinated "
            "logical change (one commit, one proof set, one verification run), "
            "not folded into this bulk pass. Not approved as one logical change "
            "inside this bulk pass."
        )
    return (
        f"shared-source re-pinning of {shared_file} across {manifest_count} "
        "manifests is one coordinated logical change, not folded into this bulk pass."
    )


def _cohort_authorization_state(key: str) -> str:
    """Current authorization state for a cohort.

    'approved' when approved_state.json marks the key approved; 'refused' for a
    shared-source cohort that is not approved; 'not-a-cohort' otherwise. The
    approval path is `mark_cohort_approved` and the query is
    `cohort_approved_for_one_coordinated_commit`.
    """
    if key in _APPROVED_COHORTS():
        return "approved"
    if key in _SHARED_SOURCE_KEYS():
        return "refused"
    return "not-a-cohort"


def _cohort_approval_note(key: str) -> str:
    """When a cohort is approved, the one-line authorization artifact the tooling
    can act on. When refused, empty.
    """
    if key not in _APPROVED_COHORTS():
        return ""
    record = APPROVED_STATE_PATH.relative_to(REPO).as_posix()
    return (
        f"cohort approved for one coordinated commit: shared source "
        f"{SOURCE_KEY_TO_FILE[key]} is approved by record {record} "
        f"(cohort id {key}); scope_report treats these rows as repin candidates "
        "instead of refusing them."
    )


def _live_committed_sha(rel: str) -> str:
    """Live committed sha256 for a source path, or empty when no blob exists."""
    blob = ss.committed_bytes(rel)
    return ss.sha256_bytes(blob) if blob is not None else ""


def _print_compact_dry_run_line(
    touched: list[tuple[pathlib.Path, str, str, str, str]],
    reported_count: int,
    held_count: int,
) -> None:
    """Compact, independent dry-run summary of what the pass would touch.

    This is separate from the full printed table so scope review is easier.
    It lists the shared-source cohorts, the per-row repin counts, and one
    small 'this pass would touch' line with the count and manifest names (or
    'none') derived from the touched rows, not from the printed table.
    """
    cards = _cohort_cards()
    if cards:
        names = ", ".join(sorted(cards.keys()))
        counts = ", ".join(f"{k}={c['manifest_count']}" for k, c in sorted(cards.items()))
        print(
            f"cohorts (one coordinated change each, NOT in bulk pass): "
            f"keys=[{names}] counts=[{counts}]"
        )
    else:
        print("cohorts (one coordinated change each, NOT in bulk pass): none")
    print(
        f"bulk repin candidates (reported scope): {reported_count} "
        f"(held out of reported scope: {held_count})"
    )
    manifest_names = sorted({mf.name for mf, _key, _old, _new, _f in touched})
    if manifest_names:
        print(
            f"this pass would touch ({len(manifest_names)} manifests): "
            f"{', '.join(manifest_names)}"
        )
    else:
        print("this pass would touch: none")


def _SHARED_SOURCE_KEYS() -> set[str]:
    return {"c_backend", "c_backend-walkers"}


def _APPROVED_COHORTS() -> set[str]:
    """Live mutable set of approved cohort keys, read from approved_state.json."""
    if not APPROVED_STATE_PATH.is_file():
        return set()
    try:
        data = json.loads(APPROVED_STATE_PATH.read_text())
    except (OSError, json.JSONDecodeError):
        return set()
    approved = data.get("approved", {})
    if not isinstance(approved, dict):
        return set()
    return {key for key, value in approved.items() if value}


def _write_approved_cohorts(approved: set[str]) -> None:
    """Persist approved cohort keys to approved_state.json."""
    APPROVED_STATE_PATH.parent.mkdir(parents=True, exist_ok=True)
    data = {"approved": {key: True for key in sorted(approved)}}
    APPROVED_STATE_PATH.write_text(json.dumps(data, indent=2) + "\n")


def mark_cohort_approved(key: str) -> str:
    """Explicit, visible authorization signal: mark a cohort approved for one
    coordinated commit.

    Persists the approval to approved_state.json and returns the approval note.
    Once a cohort is approved, scope_report treats its rows as repin candidates
    instead of refusing them.
    """
    if key not in _SHARED_SOURCE_KEYS():
        raise ValueError(f"not a shared-source cohort key: {key!r}")
    approved = _APPROVED_COHORTS()
    approved.add(key)
    _write_approved_cohorts(approved)
    return _cohort_approval_note(key)


def cohort_approved_for_one_coordinated_commit(key: str) -> bool:
    """Query-only authorization check: is this cohort approved for one
    coordinated commit?
    """
    return key in _APPROVED_COHORTS()




def _recorded_proof_sha(manifest: pathlib.Path) -> str | None:
    """Read the manifest's recorded `proof sha:` value, if any.

    Returns the hex proof sha from the manifest's `# source sha:` line, or None
    when the line is absent or carries no `proof sha:`. This is the recorded
    value the sibling-proof gate hashes the live proof file against before
    invoking Verus.
    """
    text = manifest.read_text()
    for line in text.splitlines():
        if line.lstrip().startswith("# source sha:"):
            m = re.search(r"proof sha:\s*([0-9a-f]{12,64})", line)
            if m:
                return m.group(1)
            return None
    return None


def apply_repins(touched):
    for mf, key, old, new, f in touched:
        decision = ss.repin_decision(old, REPO / f, f)
        if not decision.eligible or decision.target_sha != new:
            print(f"ABORT {mf.name}: source file {f} no longer eligible under the shared stale rule — bailing")
            return False
        if not repin_manifest(mf, key, new, old):
            return False
        # stage only that manifest
        run(["git", "add", str(mf)])
    return True


def verify_one_proof(proof_rel: str, recorded_proof_sha: str | None = None) -> bool:
    """Verify a sibling proof with a pre-invocation gate.

    Before invoking Verus, this verifies the sibling proof file still EXISTS on
    disk and still hashes to the manifest's RECORDED proof sha. The gate fails
    the repin pass (returns False) when either check fails, because a manifest
    that no longer matches its sibling proof is not evidence and must not be
    invoked against.

    The recorded proof sha is taken from the manifest's `# source sha:` line
    (`proof sha: <hex>`). When the manifest carries no valid recorded proof sha,
    the gate fails clearly and refuses to invoke Verus.

    Parameters
    ----------
    proof_rel : str
        Repository-relative path to the sibling `.rs` proof file.
    recorded_proof_sha : str | None
        The manifest's recorded `proof sha:` value, when available.

    Returns
    -------
    bool
        True when the sibling proof file exists, its sha matches the recorded
        proof sha (when one was recorded), and Verus reports success.
    """
    p = REPO / proof_rel
    if not p.is_file():
        print(f"FAIL: sibling proof {proof_rel} does not exist on disk")
        return False

    if recorded_proof_sha is None:
        print(
            f"FAIL: sibling proof {proof_rel} has no manifest-recorded proof sha "
            "to verify against; refusing to invoke Verus"
        )
        return False
    if not _validate_hex_recorded(recorded_proof_sha, f"recorded proof sha for {proof_rel}"):
        return False
    actual = ss.sha256_bytes(p.read_bytes())
    if not ss.digest_matches(recorded_proof_sha, p):
        print(
            f"FAIL: sibling proof {proof_rel} sha256 {actual[:12]}... "
            f"does not match recorded proof sha {recorded_proof_sha}"
        )
        return False
    print(f"sibling proof gate ok: {proof_rel} matches recorded proof sha {recorded_proof_sha}")

    r = run([VERUS, "--triggers-mode", "silent", "--rlimit", "40", proof_rel], check=False)
    line = r.stdout.strip() or "(no output)"
    print(f"verus {proof_rel}: {line}  exit={r.returncode}")
    return r.returncode == 0


def _stale_source_failure_keys(running: subprocess.CompletedProcess) -> set[tuple[str, str]]:
    """Extract the stale-source failure set from a `check_sync --no-tests`
    run, kept to the proof/verus stale rows only.

    Each failure is keyed by (manifest_stem, stale_source_key) so the
    regression guard can compare sets of stale-source rows without reaching
    into unrelated verification kinds (sha, pins, unrun, counts, etc.).
    """
    keys: set[tuple[str, str]] = set()
    for ln in running.stdout.splitlines():
        if not ln.startswith("FAIL"):
            continue
        m = re.match(r"^FAIL\s+(\S+):\s+\[stale-source\]\s+(\S+)=", ln)
        if m:
            keys.add((m.group(1), m.group(2)))
    return keys


def _stale_source_regression_guard(
    before_run: subprocess.CompletedProcess,
    after_run: subprocess.CompletedProcess,
    touched: list[tuple[pathlib.Path, str, str, str, str]],
) -> bool:
    """Mechanical no-new-regression guard for stale-source rows.

    Fails the repin pass (prints and returns False) when the stale-source
    failure set after staging is NOT a strict subset of the stale-source
    failure set before staging. A touched row that repinned correctly must
    leave the stale-source failure set strictly smaller than before, and any
    new stale-source failure anywhere in proof/verus is a regression.
    """
    before = _stale_source_failure_keys(before_run)
    after = _stale_source_failure_keys(after_run)

    print("=== stale-source regression check ===")
    print(f"stale-source failures before staging: {len(before)}")
    print(f"stale-source failures after staging:  {len(after)}")

    staged = bool(touched)
    if after == before:
        if not staged:
            print("OK: nothing was staged; stale-source failure set unchanged")
            return True
        print("FAIL: stale-source failure set did not shrink after staging (not a strict subset)")
        expected = {
            (mf.name[: -len("_sync.txt")] if mf.name.endswith("_sync.txt") else mf.name, key)
            for mf, key, _old, _new, _f in touched
        }
        stalled = sorted((expected & after) or (before & after) or after)
        for mf, key in stalled:
            print(f"  REGRESSING stale-source failure after staging: {mf} [{key}]")
        return False

    if not before.issuperset(after):
        new = after - before
        print("FAIL: stale-source failure set is not a subset of the pre-staging set")
        for mf, key in sorted(new):
            print(f"  NEW/REGRESSING stale-source failure: {mf} [{key}]")
        return False

    cleared = before - after
    print(f"stale-source failures cleared by staging: {len(cleared)}")
    for mf, key in sorted(cleared):
        print(f"  cleared stale-source failure: {mf} [{key}]")
    return True


def verify(touched):
    print("=== verification ===")
    before = run(["python3", "proofs/verus/check_sync.py", "--no-tests"], check=False)
    print("check_sync --no-tests exit (before):", before.returncode)
    failures = [ln for ln in before.stdout.splitlines() if ln.startswith("FAIL")]
    print(f"failures (before): {len(failures)}")
    for ln in failures[:80]:
        print("  ", ln)
    if len(failures) > 80:
        print(f"  ... +{len(failures)-80} more")

    print()
    for mf, key, old, comm, f in touched:
        proof_name = mf.name.replace("_sync.txt", ".rs")
        recorded_proof_sha = _recorded_proof_sha(mf)
        if not verify_one_proof(f"proofs/verus/{proof_name}", recorded_proof_sha):
            return False

    after = run(["python3", "proofs/verus/check_sync.py", "--no-tests"], check=False)
    print("check_sync --no-tests exit (after):", after.returncode)
    failures = [ln for ln in after.stdout.splitlines() if ln.startswith("FAIL")]
    print(f"failures (after): {len(failures)}")
    for ln in failures[:80]:
        print("  ", ln)
    if len(failures) > 80:
        print(f"  ... +{len(failures)-80} more")

    if not _stale_source_regression_guard(before, after, touched):
        return False

    print()
    print("=== cargo build (repo is debashl lib crate) ===")
    r = run(["cargo", "build"], check=False)
    print("cargo build exit:", r.returncode)
    if r.returncode != 0 and r.stderr:
        for ln in r.stderr.splitlines():
            if "error" in ln.lower():
                print("  ", ln)
    return r.returncode == 0


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--apply", action="store_true", help="perform repins + staging")
    ap.add_argument("--verify", action="store_true", help="run check_sync + sibling proofs + cargo build")
    args = ap.parse_args()

    if not validate_all_repin_notes():
        print("ABORT: existing RE-PINNED notes violate the required-evidence contract")
        return 1
    touched = scope_report()
    if args.apply:
        if not touched:
            print("Nothing to repin in scope. Stopping.")
            return 0
        print("=== applying ===")
        if not apply_repins(touched):
            return 1
        return 0
    if args.verify:
        ok = verify(touched)
        return 0 if ok else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
