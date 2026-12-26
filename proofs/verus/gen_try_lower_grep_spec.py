#!/usr/bin/env python3
"""Regeneration guard for try_lower_grep_spec.rs.

The proof `try_lower_grep_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_grep`: which `grep` shapes
it accepts (all arguments literal, exactly two of them, the first `-q`,
and an offered `StringContains`) and which it refuses (any non-literal
argument, any other count or first word, and an unoffered `StringContains`).

This script re-extracts `try_lower_grep` from the SOURCE and checks that the
shapes and order the proof relies on are still present:

  * the literal-argument buffer (`Vec::with_capacity(args.len())`),
  * the literal extraction (`IrExpr::Str` and the single-literal
    `Interpolate` arm),
  * the non-literal refusal (`_ => return None,`),
  * the two-argument, first `-q` shape (`if strs.len() == 2 &&
    strs[0] == "-q" {`),
  * the `StringContains {` node,
  * the `offered("StringContains")` filter,
  * the final `None`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_grep_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_grep_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("literal buffer", "let mut strs: Vec<&str> = Vec::with_capacity(args.len());"),
    ("literal extraction", "IrExpr::Str(s, _) => strs.push(s.as_str()),"),
    ("interpolate single", "IrExpr::Interpolate(p) if p.len() == 1 => {"),
    ("interpolate literal", "if let InterpPart::Lit(s) = &p[0] { strs.push(s.as_str()); } else { return None; }"),
    ("non-literal refusal", "_ => return None,"),
    ("two args guard", 'if strs.len() == 2 && strs[0] == "-q" {'),
    ("contains node", "StringContains {"),
    ("offered filter", '.filter(|_| offered("StringContains"));'),
    ("final none", "None"),
]

ORDER = [
    "literal buffer",
    "literal extraction",
    "interpolate single",
    "interpolate literal",
    "non-literal refusal",
    "two args guard",
    "contains node",
    "offered filter",
    "final none",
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
        "pub open spec fn all_literal(",
        "pub open spec fn try_lower_grep_spec(",
        "pub proof fn accepted_means_ok(",
        "pub proof fn accepted_shape(",
        "pub proof fn accepted_is_q_pair(",
        "pub proof fn non_literal_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_grep")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_grep_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_grep_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_grep.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_grep_spec.rs matches the real"
          " text_ops.rs::try_lower_grep")
    return 0


if __name__ == "__main__":
    sys.exit(main())
