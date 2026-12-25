#!/usr/bin/env python3
"""Regeneration guard for try_lower_uniq_spec.rs.

The proof `try_lower_uniq_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_uniq`: which `uniq ARGS`
shapes it accepts (`-c`, `-s N` with a non-negative `i64`, both together,
a later `-s` overwriting an earlier skip) and which it refuses
(non-literal arguments, file operands, combined forms like `-cs3`, filter
flags `-d`/`-u`, unknown flags, a missing `-s` operand, a leading-dash
operand such as `-0`, and a negative or non-numeric `-s` value).

This script re-extracts `try_lower_uniq` from the SOURCE and checks that
the shapes and order the proof relies on are still present:

  * the literal extraction (`IrExpr::Str(s, _)`; any other expression
    refuses),
  * the scan loop (`while i < args.len()`),
  * the `-c` branch (`count = true`),
  * the `-s` branch (`args.get(i + 1)?` literal operand, the
    leading-dash refusal `if n.starts_with('-')`, the parse, the negative
    refusal `if skip < 0`, and the operand advance `i += 1`),
  * the combined-form refusal (`starts_with('-') && len() > 2`),
  * the file-operand refusal, and
  * the final `UniqLines { text, source: None, skip, count }` node.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_uniq_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_uniq_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("scan loop", "while i < args.len() {"),
    ("literal extraction", "let IrExpr::Str(s, _) = &args[i] else { return None };"),
    ("flag -c", '"-c" => count = true,'),
    ("-s branch", '"-s" => {'),
    ("-s operand", "let IrExpr::Str(n, _) = args.get(i + 1)? else { return None };"),
    ("-s leading-dash refusal", "if n.starts_with('-') {"),
    ("-s parse", "skip = n.parse::<i64>().ok()?;"),
    ("-s negative refusal", "if skip < 0 {"),
    ("-s operand advance", "i += 1;"),
    ("combined refusal", "_ if s.starts_with('-') && s.len() > 2 => {"),
    ("file operand refusal", "_ => return None, // a file operand"),
    ("uniq node", "Some(IrExpr::Ext(Box::new(UniqLines { text, source: None, skip, count })))"),
]

ORDER = [
    "scan loop",
    "literal extraction",
    "flag -c",
    "-s branch",
    "-s operand",
    "-s leading-dash refusal",
    "-s parse",
    "-s negative refusal",
    "-s operand advance",
    "combined refusal",
    "file operand refusal",
    "uniq node",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # skip the signature (it contains no braces in this function)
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
        "pub open spec fn parse_mag_from(",
        "pub open spec fn parse_signed_i64(",
        "pub open spec fn uniq_scan(",
        "pub open spec fn args_are_literal(",
        "pub open spec fn literal_prefix(",
        "pub open spec fn try_lower_uniq_spec(",
        "pub proof fn scan_laws(",
        "pub proof fn accepted_args_are_literal(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_uniq")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_uniq_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_uniq_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_uniq.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_uniq_spec.rs matches the real"
          " text_ops.rs::try_lower_uniq")
    return 0


if __name__ == "__main__":
    sys.exit(main())
