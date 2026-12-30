#!/usr/bin/env python3
"""Regeneration guard for literal_text_spec.rs.

The proof `literal_text_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::literal_text` decision: a plain `Str`
is literal; an `Interpolate` is literal exactly when its parts list is
non-empty and every part is `Lit`, returning the concatenated part bytes;
empty interpolations, interpolations with an `Expr` part, and all other
expression shapes refuse.

This script re-extracts `literal_text` from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * the `IrExpr::Str(s, _)` arm returns `Some(s.clone())`;
  * the `IrExpr::Interpolate(parts)` arm's guard is
    `!parts.is_empty() && parts.iter().all(|p| matches!(p, InterpPart::Lit(_)))`;
  * the arm maps every part through `InterpPart::Lit(s) => s.as_str()` and
    collects the result into `Some(...)`;
  * the `_ => None` fallback is last.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_literal_text_spec.py   (exit 0 = in sync, 1 = drifted)
"""

import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "literal_text_spec.rs"

# literal_text anchors, in source order.
ANCHORS = [
    ("fn signature", "fn literal_text(e: &IrExpr) -> Option<String> {"),
    ("match arm start", "IrExpr::Str(s, _) => Some(s.clone()),"),
    ("interpolate arm", "IrExpr::Interpolate(parts)"),
    ("non-empty guard", "if !parts.is_empty()"),
    ("all-lit guard",
     "parts.iter().all(|p| matches!(p, InterpPart::Lit(_)))"),
    ("lit map arm", "InterpPart::Lit(s) => s.as_str(),"),
    ("unreachable arm", "_ => unreachable!(),"),
    ("collect", ".collect(),"),
]

SPEC_FRAGMENTS = [
    "pub enum Part {",
    "Lit(Seq<char>),",
    "ExprPart,",
    "pub enum Expr {",
    "Str(Seq<char>),",
    "Interp(Seq<Part>),",
    "Other,",
    "pub open spec fn all_lit(",
    "pub open spec fn has_expr_part(",
    "pub open spec fn concat_lits(",
    "pub open spec fn literal_text_spec(",
    "pub proof fn str_accepts(",
    "pub proof fn other_refuses(",
    "pub proof fn interp_empty_refuses(",
    "pub proof fn interp_accepts_concat(",
    "pub proof fn interp_refuses_with_expr_part(",
    "pub proof fn all_lit_iff_no_expr_part(",
    "pub proof fn accepted_interp_is_literal(",
    "pub proof fn pins_accepted(",
    "pub proof fn pins_refused(",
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


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "literal_text")
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in ANCHORS:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"literal_text/{label}: source no longer has `{needle}`")
    if not problems:
        last = -1
        for label, _ in ANCHORS:
            pos = flat.find(by_label[label], last + 1)
            if pos < 0:
                problems.append(
                    f"literal_text/order: `{label}` is missing or moved"
                )
                break
            last = pos
    if not flat.rstrip().endswith("_ => None, } }"):
        problems.append(
            "final fallback: literal_text no longer ends with the `_ => None` arm"
        )

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: literal_text_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::literal_text:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: literal_text_spec.rs matches the real text_ops.rs::literal_text")
    return 0


if __name__ == "__main__":
    sys.exit(main())
