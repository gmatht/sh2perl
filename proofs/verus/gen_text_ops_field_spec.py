#!/usr/bin/env python3
"""Regeneration guard for text_ops_field_spec.rs.

The proof `text_ops_field_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::parse_field_spec`: the `cut -f LIST`
decision — split on commas, refuse an empty part, split the first `-`, parse
u32 endpoints (open start is 1; open end needs a known count; a reversed open
range is skipped), refuse field 0 / reversed / non-numeric / open-without-count,
deduplicate range members, sort the index list, and clamp to the field count.

This script re-extracts `parse_field_spec` from the SOURCE and checks that the
shapes and order the proof relies on are still present:

  * the comma split and the empty-part refusal,
  * the first-dash split, the `1` open start, the `parse().ok()?` endpoints,
    the count branch (`Some(c) => c as u32` / `None => return None`),
    and the skipped reversed OPEN range (`b.is_empty() && start > end`),
  * the zero / reversed refusal (`start == 0 || end == 0 || end < start`),
  * the deduplicating push (`!idx.contains(&n)`), `sort_unstable` and the
    `retain` clamp (`(*n as usize) <= c`).

If any of those moves, the spec and the source have drifted and this fails
until the proof is regenerated. The proof unfolds the source primitives
(`str::split(',')` / `split_once('-')` / `u32::parse`) into explicit
`Seq<char>` decisions; there is no unstated parser assumption.

Usage: python3 gen_text_ops_field_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "text_ops_field_spec.rs"

# (label, whitespace-ignored source text), in the order the source runs them.
ANCHORS = [
    ("comma split", "for part in spec.split(',')"),
    ("empty-part refusal", "if part.is_empty()"),
    ("first-dash split", "match part.split_once('-')"),
    ("open start is 1 / checked u32 start",
     "let start: u32 = if a.is_empty() { 1 } else { a.parse().ok()? };"),
    ("open end needs count", "if b.is_empty()"),
    ("count cast", "Some(c) => c as u32"),
    ("open unknown-count refusal", "None => return None"),
    ("reversed open range skipped",
     "if b.is_empty() && start > end"),
    ("checked u32 end", "b.parse().ok()?"),
    ("plain field is a point range", "let n: u32 = part.parse().ok()?;"),
    ("zero/reversed refusal", "if start == 0 || end == 0 || end < start"),
    ("inclusive range walk", "for n in start..=end"),
    ("deduplicating push", "if !idx.contains(&n)"),
    ("sort", "idx.sort_unstable();"),
    ("clamp to count", "idx.retain(|n| (*n as usize) <= c);"),
]

# The proof's decision functions that must still be present.
SPEC_FNS = [
    "pub open spec fn parse_u32(s: Seq<char>) -> Option<nat>",
    "pub open spec fn split_comma(s: Seq<char>, fuel: nat) -> Seq<Seq<char>>",
    "pub open spec fn parse_part(part: Seq<char>, count: Option<nat>) -> Option<Seq<nat>>",
    "pub open spec fn parse_parts(parts: Seq<Seq<char>>, i: int, count: Option<nat>, acc: Seq<nat>)",
    "pub open spec fn sort_nat(s: Seq<nat>) -> Seq<nat>",
    "pub open spec fn retain_le(s: Seq<nat>, c: nat) -> Seq<nat>",
    "pub open spec fn parse_field_spec_spec(s: Seq<char>, count: Option<nat>) -> Option<Seq<nat>>",
    "proof fn range_seq_is_sorted_unique(start: nat, end: nat)",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    b = src.index("{", i)
    depth = 0
    for j in range(b, len(src)):
        if src[j] == "{":
            depth += 1
        elif src[j] == "}":
            depth -= 1
            if depth == 0:
                return src[i:j + 1]
    raise SystemExit(f"could not brace-match {name}")


def check_source(body: str) -> list:
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in ANCHORS:
        if needle not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    # The refusal / range / dedup / sort / clamp order is the decision order.
    order = [
        "if part.is_empty()",
        "if start == 0 || end == 0 || end < start",
        "for n in start..=end",
        "idx.sort_unstable();",
        "idx.retain(|n| (*n as usize) <= c);",
    ]
    for a, b in zip(order, order[1:]):
        if flat.find(a) > flat.find(b):
            problems.append(f"source order drifted: `{a}` must precede `{b}`")
    return problems


def main() -> int:
    src = SRC.read_text()
    try:
        body = extract_fn(src, "parse_field_spec")
    except SystemExit:
        print("FAIL: text_ops_field_spec.rs guard: parse_field_spec not found")
        return 1
    problems = check_source(body)
    if problems:
        print("FAIL: text_ops_field_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1
    proof = PROOF.read_text()
    missing = [fn for fn in SPEC_FNS if fn not in proof]
    if missing:
        print("FAIL: text_ops_field_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::parse_field_spec.")
        print("--- missing spec fns ---")
        for fn in missing:
            print(" ", fn)
        return 1
    print("OK: text_ops_field_spec.rs matches the real text_ops.rs::parse_field_spec")
    return 0


if __name__ == "__main__":
    sys.exit(main())
