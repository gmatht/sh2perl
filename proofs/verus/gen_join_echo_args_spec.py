#!/usr/bin/env python3
"""Regeneration guard for join_echo_args_spec.rs.

The proof `join_echo_args_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::join_echo_args`: which `echo`
argument shapes join into one text expression, how the single space
separator and trailing `pop()` work, and which shapes refuse.

This script re-extracts `join_echo_args` from the SOURCE and checks that
the shapes, guards and order the proof relies on are still present.

Usage: python3 gen_join_echo_args_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "join_echo_args_spec.rs"

# Anchors in source order.
ANCHORS = [
    ("part enum", "enum Part { Lit(String), Expr(IrExpr) }"),
    ("top str", "IrExpr::Str(s, _) => parts.push(Part::Lit(s.clone())),"),
    ("top var", "IrExpr::Var(..) => parts.push(Part::Expr(a.clone())),"),
    ("top param(getVar)",
     'IrExpr::Call { func, .. } if func == "param" || func == "getVar" => {'),
    ("interp arm", "IrExpr::Interpolate(interp) => {"),
    ("interp lit", "InterpPart::Lit(s) => parts.push(Part::Lit(s.clone())),"),
    ("interp expr", "InterpPart::Expr(e) => match e.as_ref() {"),
    ("interp var",
     "IrExpr::Var(..) => parts.push(Part::Expr((**e).clone())),"),
    ("interp param(getVar)",
     'IrExpr::Call { func, .. } if func == "param" || func == "getVar" => {'),
    ("interp refusal", "_ => return None,"),
    ("top refusal", "_ => return None,"),
    ("space separator", 'parts.push(Part::Lit(" ".to_string()));'),
    ("trailing pop", "parts.pop();"),
    ("empty result", "return Some(IrExpr::Str(String::new(), StrStyle::DoubleQuoted));"),
    ("all lit", "if parts.iter().all(|p| matches!(p, Part::Lit(_))) {"),
    ("joined str",
     "return Some(IrExpr::Str(joined, StrStyle::DoubleQuoted));"),
    ("single expr", "if parts.len() == 1 {"),
    ("single expr arm", "if let Part::Expr(e) = &parts[0] {"),
    ("single expr result", "return Some(e.clone());"),
    ("fallback interp", "Some(IrExpr::Interpolate(interp))"),
]

ENUMS = ["E", "InPart", "InArg", "Part", "Out"]
SPEC_FUNCS = [
    "space", "is_lit", "flat_interp", "flat_arg", "raw_parts", "join_parts",
    "all_lit", "concat_lits", "join_echo_args_spec",
]
PROOF_FUNCS = [
    "lemma_arg_none_refuses", "other_arg_refuses", "interp_refuses",
    "accepted_pins", "accepted_literal_pins", "accepted_interp_pins",
    "refusal_pins",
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


def check_source(body: str) -> list:
    """Return problems for missing or reordered anchors; anchors are in order."""
    flat = flatten(body)
    missing = [
        f"{label}: source no longer has `{needle}`"
        for label, needle in ANCHORS
        if flatten(needle) not in flat
    ]
    if missing:
        return missing
    problems = []
    last = -1
    for label, needle in ANCHORS:
        pos = flat.find(flatten(needle), last + 1)
        if pos < 0:
            problems.append(
                f"order: `{label}` is missing or moved before an earlier branch"
            )
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Required proof fragments: model types, spec helpers, laws and pins."""
    return (
        [f"pub enum {name} {{" for name in ENUMS]
        + [f"pub open spec fn {name}(" for name in SPEC_FUNCS]
        + [f"pub proof fn {name}(" for name in PROOF_FUNCS]
    )


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "join_echo_args")
    problems = check_source(body)

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print(
            "FAIL: join_echo_args_spec.rs is out of sync with the real"
            " src/transforms/text_ops.rs::join_echo_args:"
        )
        for p in problems:
            print(" ", p)
        return 1

    print(
        "OK: join_echo_args_spec.rs matches the real"
        " text_ops.rs::join_echo_args"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
