#!/usr/bin/env python3
"""Regeneration guard for append_trailing_newline_spec.rs.

The proof `append_trailing_newline_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::append_trailing_newline`.

This script re-extracts `append_trailing_newline` from the SOURCE and checks
that the shapes and order the proof relies on are still present:

  * match on `text`;
  * literal arm: `IrExpr::Str(s, style) => IrExpr::Str(format!("{}\n", s), style)`
    (string gains one newline, style kept);
  * wildcard arm: `IrExpr::Interpolate(vec![InterpPart::Expr(Box::new(text)),
    InterpPart::Lit("\n".to_string())])`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_append_trailing_newline_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "append_trailing_newline_spec.rs"

ANCHORS = [
    ("signature", "fn append_trailing_newline(text: IrExpr) -> IrExpr {"),
    ("match", "match text {"),
    ("literal arm", r'IrExpr::Str(s, style) => IrExpr::Str(format!("{}\n", s), style),'),
    ("wildcard arm",
     r'_ => IrExpr::Interpolate(vec![InterpPart::Expr(Box::new(text)), InterpPart::Lit("\n".to_string())]),'),
]
SPEC_FRAGMENTS = [
    "pub enum Style",
    "pub enum Expr",
    "pub enum Part",
    "pub enum Out",
    "pub open spec fn nl(",
    "pub open spec fn append_nl(",
    "pub open spec fn parts(",
    "pub open spec fn render_expr(",
    "pub open spec fn render_out(",
    "pub proof fn appends_one_newline(",
    "pub proof fn str_keeps_style(",
    "pub proof fn str_is_not_interp(",
    "pub open spec fn is_interp(",
    "pub proof fn non_str_is_wrap(",
    "pub open spec fn is_str(",
    "pub proof fn pin_empty_string(",
    "pub proof fn pin_existing_newline(",
    "pub proof fn pin_style_preserved(",
    "pub proof fn pin_non_string_wraps(",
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
    body = extract_fn(src, "append_trailing_newline")
    flat = flatten(body)
    problems = []
    last = -1
    for label, needle in ANCHORS:
        pos = flat.find(flatten(needle), last + 1)
        if pos < 0:
            problems.append(
                f"append_trailing_newline/{label}: missing or out of order: `{needle}`"
            )
            break
        last = pos

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: append_trailing_newline_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::append_trailing_newline:")
        for p in problems:
            print("  " + p)
        return 1
    print("OK: append_trailing_newline_spec.rs matches the real text_ops.rs::append_trailing_newline")
    return 0


if __name__ == "__main__":
    sys.exit(main())
