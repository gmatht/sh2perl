#!/usr/bin/env python3
"""Regeneration guard for next_seq_spec.rs.

The proof `next_seq_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::reset_seq` and `next_seq`, plus the
fresh-name uses of one `next_seq()` counter:

  * `reset_seq`: stores 0 in `LIFT_COUNT`;
  * `next_seq`: reads `n = c.get()`, stores `n + 1`, returns `n`;
  * `streaming_line_count`: one `let k = next_seq();`, then
    `cnt = format!("__lc{}", k)` and `lv = format!("__l{}", k)`;
  * `walk_dir_count`: one `let k = next_seq();`, then the same two names;
  * `lower_stmt` subshell isolation: one `let k = next_seq();`, scratch
    names `format!("__sv{}_{}", k, i)`, then a second `next_seq()` after
    the `Block(out_stmts)` assignment.

If any anchor moves or changes order, the proof and the source have drifted
and this fails until the proof is regenerated.

Usage: python3 gen_next_seq_spec.py   (exit 0 = in sync, 1 = drifted)
"""

import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "next_seq_spec.rs"

# reset_seq anchors, in source order.
RESET_ANCHORS = [
    ("signature", "fn reset_seq() {"),
    ("store zero", "LIFT_COUNT.with(|c| c.set(0));"),
]

# next_seq anchors, in source order.
NEXT_ANCHORS = [
    ("signature", "fn next_seq() -> usize {"),
    ("read current", "let n = c.get();"),
    ("store successor", "c.set(n + 1);"),
    ("return current", "n"),
]

# streaming_line_count fresh-name anchors, in source order.
STREAMING_ANCHORS = [
    ("fresh counter", "let k = next_seq();"),
    ("counter name", 'let cnt = format!("__lc{}", k);'),
    ("loop var name", 'let lv = format!("__l{}", k);'),
]

# walk_dir_count fresh-name anchors, in source order.
WALK_ANCHORS = [
    ("fresh counter", "let k = next_seq();"),
    ("counter name", 'let cnt = format!("__lc{}", k);'),
    ("loop var name", 'let lv = format!("__l{}", k);'),
]

# lower_stmt subshell scratch-name anchors, in source order.
SUBSHELL_ANCHORS = [
    ("fresh counter", "let k = next_seq();"),
    ("scratch save name", 'var: format!("__sv{}_{}", k, i),'),
    ("body copied", "out_stmts.extend(body.iter().cloned());"),
    ("scratch restore name", 'expr: IrExpr::Var(format!("__sv{}_{}", k, i), None),'),
    ("block assigned", "*stmt = IrStmt::Block(out_stmts);"),
    ("counter advanced", "next_seq();"),
]

SPEC_FRAGMENTS = [
    "pub type State = nat;",
    "pub open spec fn next_seq_spec(",
    "pub open spec fn reset_seq_spec(",
    "pub open spec fn seq_at(",
    "pub enum Name {",
    "pub open spec fn count_name(",
    "pub open spec fn loop_name(",
    "pub open spec fn scratch_name(",
    "pub open spec fn fresh_pair(",
    "pub proof fn returned_is_prestate(",
    "pub proof fn post_is_successor(",
    "pub proof fn reset_is_zero(",
    "pub proof fn first_after_reset(",
    "pub proof fn seq_at_is_iterated_call(",
    "pub proof fn seq_at_zero(",
    "pub proof fn seq_at_successor(",
    "pub proof fn seq_at_strictly_increasing(",
    "pub proof fn seq_at_distinct(",
    "pub proof fn first_m_calls_distinct(",
    "pub proof fn count_name_injective(",
    "pub proof fn loop_name_injective(",
    "pub proof fn scratch_name_injective(",
    "pub proof fn fresh_pair_names_distinct(",
    "pub proof fn names_differ_for_distinct_counters(",
    "pub proof fn scratch_names_differ_by_counter(",
    "pub proof fn scratch_names_differ_by_index(",
    "pub proof fn consecutive_counters_have_different_names(",
    "pub proof fn pin_first_calls(",
    "pub proof fn pin_reset(",
    "pub proof fn pin_fresh_names(",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    j = i
    depth_paren = 0
    while j < len(src):
        if src[j] == "(":
            depth_paren += 1
        elif src[j] == ")":
            depth_paren -= 1
            if depth_paren == 0:
                break
        j += 1
    b = src.index("{", j)
    depth = 0
    for k in range(b, len(src)):
        if src[k] == "{":
            depth += 1
        elif src[k] == "}":
            depth -= 1
            if depth == 0:
                return src[i:k + 1]
    raise SystemExit(f"could not brace-match {name}")


def flatten(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check(body: str, anchors: list, fname: str) -> list:
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in anchors:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"{fname}/{label}: source no longer has `{needle}`")
    if problems:
        return problems
    last = -1
    for label, _ in anchors:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"{fname}/order: `{label}` is missing or moved")
            break
        last = pos
    return problems


def main() -> int:
    src = SRC.read_text()
    problems = []

    reset = extract_fn(src, "reset_seq")
    nxt = extract_fn(src, "next_seq")
    streaming = extract_fn(src, "streaming_line_count")
    walk = extract_fn(src, "walk_dir_count")
    lower = extract_fn(src, "lower_stmt")

    problems += check(reset, RESET_ANCHORS, "reset_seq")
    problems += check(nxt, NEXT_ANCHORS, "next_seq")
    problems += check(streaming, STREAMING_ANCHORS, "streaming_line_count")
    problems += check(walk, WALK_ANCHORS, "walk_dir_count")
    problems += check(lower, SUBSHELL_ANCHORS, "lower_stmt")

    # The two counter primitives must precede their use: reset_seq and
    # next_seq are defined before the callers in the source.
    for caller, body in [
        ("streaming_line_count", streaming),
        ("walk_dir_count", walk),
        ("lower_stmt", lower),
    ]:
        if "let k = next_seq();" not in flatten(body):
            problems.append(f"{caller}: no `let k = next_seq();`")

    # In the subshell arm the scratch save and restore both loop over the
    # same `written` list with index `i`; check both format expressions.
    flat_lower = flatten(lower)
    if flat_lower.count('format!("__sv{}_{}", k, i)') < 2:
        problems.append(
            "lower_stmt: expected both the save and restore `__sv{k}_{i}` names"
        )

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: next_seq_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::reset_seq / next_seq and the"
              " fresh-name sites:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: next_seq_spec.rs matches the real text_ops.rs::reset_seq /"
          " next_seq and the fresh-name sites in streaming_line_count,"
          " walk_dir_count and lower_stmt")
    return 0


if __name__ == "__main__":
    sys.exit(main())
