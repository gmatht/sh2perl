#!/usr/bin/env python3
"""Regeneration guard for capture_trim_one_newline_spec.rs.

The proof `capture_trim_one_newline_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::capture_trim_one_newline`: which
`RepeatStr` captures fold to a literal (literal unit ending in `\\n`, integer
non-negative count) and which refuse (other node tags, non-literal or
newline-less units, non-Int or negative counts).

This script re-extracts `capture_trim_one_newline` from the SOURCE and checks
that the shapes and order the proof relies on are still present:

  * the `IrExpr::Ext(n)` unpack and early `None`,
  * the `tag() != "RepeatStr"` refusal,
  * the `downcast_ref::<RepeatStr>` and literal unit extraction,
  * the `strip_suffix('\\n')` body extraction,
  * the `IrExpr::Int(k)` count match, non-Int refusal and `k < 0` refusal,
  * the `0..k` loop with `i + 1 < k` pushing the unit or the body,
  * the `IrExpr::Str(out, StrStyle::DoubleQuoted)` result.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_capture_trim_one_newline_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "capture_trim_one_newline_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("ext unpack", "let IrExpr::Ext(n) = e else { return None };"),
    ("tag guard", 'if n.tag() != "RepeatStr" {'),
    ("tag refusal", "return None;"),
    ("repeat downcast", "let r = n.as_any().downcast_ref::<crate::shir_nodes::RepeatStr>()?;"),
    ("literal unit", "let unit = literal_text(&r.text)?;"),
    ("strip newline", "let body = unit.strip_suffix('\\n')?;"),
    ("count match", "let k: i64 = match &r.count {"),
    ("int arm", "IrExpr::Int(k) => *k,"),
    ("non-int refusal", "_ => return None,"),
    ("negative guard", "if k < 0 {"),
    ("output buffer", "let mut out = String::new();"),
    ("loop", "for i in 0..k {"),
    ("not last", "if i + 1 < k {"),
    ("push unit", "out.push_str(&unit);"),
    ("push body", "out.push_str(body);"),
    ("result", "Some(IrExpr::Str(out, StrStyle::DoubleQuoted))"),
]

ORDER = [
    "ext unpack",
    "tag guard",
    "tag refusal",
    "repeat downcast",
    "literal unit",
    "strip newline",
    "count match",
    "int arm",
    "non-int refusal",
    "negative guard",
    "output buffer",
    "loop",
    "not last",
    "push unit",
    "push body",
    "result",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    b = src.index("{", src.index(")", i))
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
    """Return a list of problems; empty means the anchors are all present."""
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in ANCHORS:
        if re.sub(r"\s+", " ", needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: re.sub(r"\s+", " ", needle) for label, needle in ANCHORS}
    last = -1
    for label in ORDER:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub open spec fn ends_with_newline(",
        "pub open spec fn strip_newline(",
        "pub open spec fn repeat_seq(",
        "pub open spec fn capture_output(",
        "pub open spec fn capture_trim_one_newline_spec(",
        "pub proof fn accepted_means_tag_ok(",
        "pub proof fn accepted_has_newline_and_count(",
        "pub proof fn output_law(",
        "pub proof fn negative_count_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "capture_trim_one_newline")
    problems = check_source(body)
    if problems:
        print("FAIL: capture_trim_one_newline_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: capture_trim_one_newline_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::capture_trim_one_newline.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: capture_trim_one_newline_spec.rs matches the real"
          " text_ops.rs::capture_trim_one_newline")
    return 0


if __name__ == "__main__":
    sys.exit(main())
