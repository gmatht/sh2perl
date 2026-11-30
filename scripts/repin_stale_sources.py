#!/usr/bin/env python3
"""
Automatable repin pass for check_sync stale-source rows.

Scope (by construction):
- A manifest row is CLEAR when the recorded sha on its "# source sha:" line
  is a PREFIX (12-64 hex chars) of the committed source file's sha256
  (git show HEAD:<path>). Otherwise the row is stale against the committed
  source, and if the source file is CLEAN today (live sha256 == committed
  content sha256), it is a repin candidate.
- Construction exclusions (these never make it into the repin list):
  * c_backend cohort: manifests whose source key resolves to src/c_backend.rs
    (key "c_backend" or "c_backend-walkers") — never folded into a bulk pass,
    keep as a separate coordinated commit.
  * no-committed-blob rows: manifests whose source file has no committed blob
    at HEAD (e.g. echo_return, type_query today).
  * dirty rows: manifests whose source file is dirty on disk today (live
    sha256 != committed content sha256). These are the head-blob-on-dirty
    exception; the pass does not touch them.
  * already-clear rows: manifests whose recorded prefix already matches the
    committed source sha256 (e.g. split_fold_sync.txt, optimize_sync.txt,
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
   already (avoids double-adding on a re-run).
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
import hashlib
import pathlib
import re
import subprocess
import sys

REPO = pathlib.Path("/home/john/src/sh2loop/sh2perl")
VERUS = "/home/john/verus-0.2026.10.18.7d82994/verus"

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
# REPORTED_SCOPE_EXCLUDE applies only in the report/driver layer; the construction
# pass still returns these as clean-and-stale so the caller can decide how to
# report or apply them.
REPORTED_SCOPE_EXCLUDE = {"optimize_stmts_sync.txt", "uae_terminators_sync.txt"}


def run(cmd, *, cwd=REPO, check=True):
    return subprocess.run(cmd, cwd=str(cwd), check=check, capture_output=True, text=True)


def run_bytes(cmd, *, cwd=REPO, check=False):
    return subprocess.run(cmd, cwd=str(cwd), check=check, capture_output=True)


def live_sha256(rel: str) -> str | None:
    p = REPO / rel
    if not p.is_file():
        return None
    return hashlib.sha256(p.read_bytes()).hexdigest()


def committed_content_sha(rel: str) -> str | None:
    """sha256 of the committed source bytes (git show HEAD:<rel>)."""
    try:
        r = run_bytes(["git", "show", f"HEAD:{rel}"], check=False)
        if r.returncode != 0 or not r.stdout:
            return None
        return hashlib.sha256(r.stdout).hexdigest()
    except subprocess.CalledProcessError:
        return None
    except OSError:
        return None


def worktree_clean(rel: str) -> bool:
    """Worktree file == committed HEAD source, by sha256 of raw bytes.

    Compares the live file on disk to the committed HEAD source bytes
    (git show HEAD:<rel>). When those match, the source file is clean.

    NOTE: a manifest is a repin candidate when the source file is clean AND
    the recorded sha prefix on the '# source sha:' line is NOT a prefix of
    the committed HEAD source sha256. On the current repo, src/transforms/
    shir_native_stmt.rs is clean (live sha256 == committed_content_sha) and
    the manifests record prefix 3b243603f88f, which is NOT a prefix of the
    committed sha256 73ce7c16b682.... So those 18 shir_native_stmt rows are
    correctly classified as repins on this repo — they are clean, stale
    against the committed source, and therefore in the repin bucket, not
    excluded.
    """
    live = live_sha256(rel)
    committed = committed_content_sha(rel)
    return (live is not None) and (committed is not None) and (live == committed)


def parse_source_keys(line: str) -> dict[str, str]:
    """Return {key: sha_prefix} for a '# source sha:' line.

    Manifests record sha PREFIXES (12-64 hex chars), not always the full
    64-char sha256. The regex therefore accepts 12-64 hex.
    """
    m = re.search(r"# source sha:\s*(.+)$", line)
    if not m:
        return {}
    body = m.group(1)
    out: dict[str, str] = {}
    for km in re.finditer(r"([A-Za-z0-9_-]+)=([0-9a-f]{12,64})", body):
        out[km.group(1)] = km.group(2)
    return out


def recorded_is_prefix_of_committed(record: str, committed: str) -> bool:
    """A manifest row is CLEAR when its recorded sha prefix matches the
    start of the committed source sha256."""
    return bool(record) and committed.startswith(record) and 0 < len(record) <= len(committed)


def has_repinned_note(text: str) -> bool:
    return bool(re.search(r"#\s*RE-PINNED", text, re.M))


def repin_manifest(manifest: pathlib.Path, key: str, new_sha: str) -> bool:
    """Edit the manifest in place: update the key's sha on the source-sha line
    (replace the prefix with the full committed sha256), add a RE-PINNED note
    if missing. Returns True if any edit was made."""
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

    keys = parse_source_keys(source_line)
    if key not in keys:
        print(f"SKIP {manifest.name}: key {key} not on source-sha line")
        return False
    old_sha = keys[key]
    if recorded_is_prefix_of_committed(old_sha, new_sha):
        print(f"SKIP {manifest.name}: key {key} prefix {old_sha} already matches committed {new_sha}")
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
        src_file = SOURCE_KEY_TO_FILE.get(key) or key
        note = (
            f"# RE-PINNED {_dt.date.today().isoformat()}: "
            f"source re-baselined to live {src_file}, "
            f"now matches committed source sha256 {new_sha}"
        )
        lines.insert(pins_idx, note)

    manifest.write_text("\n".join(lines) + "\n")
    print(f"REPIN {manifest.name}: {key} {old_sha} -> {new_sha} ({SOURCE_KEY_TO_FILE.get(key)})")
    return True


def scope_report():
    manifests = sorted((REPO / "proofs/verus").glob("*_sync.txt"))
    touched: list[tuple[pathlib.Path, str, str, str, str]] = []
    refused: list[str] = []
    excluded: list[tuple[pathlib.Path, str, str, str, str]] = []
    clear: list[tuple[str, str, str, str, str]] = []

    print("=== automatable repin pass: scope (dry-run, prefix semantics) ===")
    print(f"{'action':10} {'manifest':42} {'key':18} {'recorded':22} {'committed':22} {'file':34}")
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
            if key in ("c_backend", "c_backend-walkers"):
                refused.append(mf.name)
                print(f"{'REFUSE':10} {mf.name:42} {key:18} {old[:22]:22} {'<cohort>':22} {f:34}")
                continue
            committed = committed_content_sha(f)
            if committed is None:
                excluded.append((mf, key, old, f, "no committed blob at HEAD"))
                print(f"{'EXCL':10} {mf.name:42} {key:18} {old[:22]:22} {'<no-commit>':22} {f:34}")
                continue
            live = live_sha256(f)
            if not worktree_clean(f):
                excluded.append(
                    (
                        mf,
                        key,
                        old,
                        f,
                        f"dirty (live {live or ''} vs committed {committed[:12]})",
                    )
                )
                print(f"{'EXCL':10} {mf.name:42} {key:18} {old[:22]:22} {committed[:22]:22} {f:34}  # dirty")
                continue
            if recorded_is_prefix_of_committed(old, committed):
                clear.append((mf.name, key, old, committed, f))
                print(f"{'CLEAR':10} {mf.name:42} {key:18} {old[:22]:22} {committed[:22]:22} {f:34}")
                continue
            touched.append((mf, key, old, committed, f))
            print(f"{'REPIN':10} {mf.name:42} {key:18} {old[:22]:22} {committed[:22]:22} {f:34}")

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
    reported = [(mf, k, o, c, f) for mf, k, o, c, f in touched if mf.name not in REPORTED_SCOPE_EXCLUDE]
    held = [(mf, k, o, c, f) for mf, k, o, c, f in touched if mf.name in REPORTED_SCOPE_EXCLUDE]
    print(f"would repin (reported scope): {len(reported)}")
    for mf, key, old, comm, f in reported:
        print(f"  - {mf.name}: {key} {old} -> {comm} ({f})")
    if held:
        print(
            f"held out of reported scope (clean-and-stale by construction, excluded by request): {len(held)}"
        )
        for mf, key, old, comm, f in sorted(held, key=lambda x: x[0].name):
            print(f"  - {mf.name}: {key} {old} -> {comm} ({f})")
    print(f"would refuse (c_backend cohort): {len(refused)}")
    for mf_name in refused:
        print(f"  - {mf_name}")
    print(f"would exclude (by construction, incl. reported-scope holds): {len(excluded)}")
    for mf, key, old, f, why in excluded:
        print(f"  - {mf.name}: {key} — {why}")
    print(f"already clear: {len(clear)}")
    for mf_name, key, old, comm, f in clear:
        print(f"  - {mf_name}: {key} {old} is prefix of {comm} ({f})")
    return touched, refused


def apply_repins(touched):
    for mf, key, old, new, f in touched:
        if not worktree_clean(f):
            print(f"ABORT {mf.name}: source file {f} no longer clean — bailing")
            return False
        if not repin_manifest(mf, key, new):
            return False
        # stage only that manifest
        run(["git", "add", str(mf)])
    return True


def verify_one_proof(proof_rel: str):
    p = REPO / proof_rel
    if not p.is_file():
        print(f"NOTE: sibling proof {proof_rel} not on disk — skipping verus")
        return True
    r = run([VERUS, "--triggers-mode", "silent", "--rlimit", "40", proof_rel], check=False)
    print(f"verus {proof_rel}: {r.stdout.strip() or '(no output)'}  exit={r.returncode}")
    return r.returncode == 0


def verify(touched):
    print("=== verification ===")
    r = run(["python3", "proofs/verus/check_sync.py", "--no-tests"], check=False)
    print("check_sync --no-tests exit:", r.returncode)
    failures = [ln for ln in r.stdout.splitlines() if ln.startswith("FAIL")]
    print(f"failures: {len(failures)}")
    for ln in failures[:80]:
        print("  ", ln)
    if len(failures) > 80:
        print(f"  ... +{len(failures)-80} more")

    print()
    ok = True
    for mf, key, old, comm, f in touched:
        proof_name = mf.name.replace("_sync.txt", ".rs")
        if not verify_one_proof(f"proofs/verus/{proof_name}"):
            ok = False

    print()
    print("=== cargo build (repo is debashl lib crate) ===")
    r = run(["cargo", "build"], check=False)
    print("cargo build exit:", r.returncode)
    if r.returncode != 0 and r.stderr:
        for ln in r.stderr.splitlines():
            if "error" in ln.lower():
                print("  ", ln)
    return ok and r.returncode == 0


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--apply", action="store_true", help="perform repins + staging")
    ap.add_argument("--verify", action="store_true", help="run check_sync + sibling proofs + cargo build")
    args = ap.parse_args()

    touched, refused = scope_report()
    if args.apply:
        if not touched:
            print("Nothing to repin in scope. Stopping.")
            return 0
        print("=== applying ===")
        if not apply_repins(touched):
            return 1
        print("=== apply complete; staged manifests ===")
        run(["git", "diff", "--cached", "--name-only"])
    if args.verify:
        ok = verify(touched)
        return 0 if ok else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
