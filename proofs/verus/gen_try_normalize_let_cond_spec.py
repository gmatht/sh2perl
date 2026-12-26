#!/usr/bin/env python3
"""Regeneration guard for try_normalize_let_cond_spec.rs.

The proof `try_normalize_let_cond_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_normalize_let_cond` together with
`let_cond_from_text`: the `[Str("let"), Array([Str(TEXT)])]` argument-shape
gate, the textual "assignment-shaped" guard (which the proof shows is dead
code because `trim_start_matches` strips every leading non-word character,
including '='), and the final `parse_arith` delegation.

This script re-extracts both functions from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * `try_normalize_let_cond`: the two-element `[Str(n, _), Array(wa)]`
    pattern, the `n != "let"` refusal, the one-element
    `[Str(text, _)] = wa.as_slice()` pattern, and the final
    `let_cond_from_text(text)` call (the function's last expression);
  * `let_cond_from_text`: the `contains('=')` and first-char digit condition,
    the `trim_start_matches` predicate over ASCII alphanumeric or '_', the
    `body.starts_with('=')` refusal, the `parse_arith(text)?` call and the
    `Arith` construction.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated. In particular, a fix
that makes the assignment-shaped guard actually work will fail here, because
the proof's key result (`let_cond_ignores_assignment_guard`) would no longer
match the source.

Usage: python3 gen_try_normalize_let_cond_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import hashlib
import os
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_normalize_let_cond_spec.rs"

# try_normalize_let_cond anchors, in source order.
WRAP_ANCHORS = [
    ("signature", "fn try_normalize_let_cond(args: &[IrExpr]) -> Option<IrExpr> {"),
    ("two-element destructure",
     "let [IrExpr::Str(n, _), IrExpr::Array(wa)] = args else { return None };"),
    ("let name check", 'if n != "let" { return None; }'),
    ("one-word destructure",
     "let [IrExpr::Str(text, _)] = wa.as_slice() else { return None };"),
    ("core call", "let_cond_from_text(text)"),
]

WRAP_ORDER = [label for label, _ in WRAP_ANCHORS]

# let_cond_from_text anchors, in source order.
CORE_ANCHORS = [
    ("signature", "fn let_cond_from_text(text: &str) -> Option<IrExpr> {"),
    ("assignment-shape condition",
     "if text.contains('=') && !matches!(text.chars().next(), Some(c) if c.is_ascii_digit()) {"),
    ("trim predicate",
     "let body = text.trim_start_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));"),
    ("body starts with eq refusal", "if body.starts_with('=') { return None; }"),
    ("parse_arith call", "let ast = crate::shir::parse_arith(text)?;"),
    ("arith construction", "Some(IrExpr::Arith(Box::new(ast), None))"),
]

CORE_ORDER = [label for label, _ in CORE_ANCHORS]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # Find the opening brace after the signature's closing paren.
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


def check_source(body: str, anchors: list, order: list) -> list:
    """Return a list of problems; empty means the anchors are all present."""
    flat = flatten(body)
    problems = []
    for label, needle in anchors:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: flatten(needle) for label, needle in anchors}
    last = -1
    for label in order:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Cond {",
        "pub enum Arg {",
        "pub enum TheExpr {",
        "pub open spec fn is_ascii_digit(",
        "pub open spec fn is_ascii_alphanumeric(",
        "pub open spec fn is_word(",
        "pub open spec fn has_eq(",
        "pub open spec fn first_is_digit(",
        "pub open spec fn trim_nons(",
        "pub open spec fn starts_eq(",
        "pub open spec fn let_cond_from_text_spec(",
        "pub open spec fn let_text_of(",
        "pub open spec fn try_normalize_let_cond_spec(",
        "pub open spec fn head_is_let(",
        "pub open spec fn second_is_one_str(",
        "pub proof fn trim_nons_first_is_word(",
        "pub proof fn assignment_guard_is_dead(",
        "pub proof fn let_cond_ignores_assignment_guard(",
        "pub proof fn let_text_implies_shape(",
        "pub proof fn let_text_of_shape(",
        "pub proof fn accepted_means_shape(",
        "pub proof fn accepted_means_parse_ok(",
        "pub proof fn accepted_when_shape_and_parse(",
        "pub proof fn bad_shape_refuses(",
        "pub proof fn parse_refusal_blocks(",
        "pub proof fn core_pins(",
        "pub proof fn wrapper_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    wrap = extract_fn(src, "try_normalize_let_cond")
    core = extract_fn(src, "let_cond_from_text")

    problems = check_source(wrap, WRAP_ANCHORS, WRAP_ORDER)
    problems += check_source(core, CORE_ANCHORS, CORE_ORDER)
    if not wrap.rstrip().endswith("let_cond_from_text(text)\n}"):
        problems.append(
            "final call: try_normalize_let_cond no longer ends with let_cond_from_text(text)"
        )
    if "body.starts_with('=')" in flatten(core) and "trim_start_matches" not in flatten(core):
        problems.append(
            "dead-guard lemma: let_cond_from_text no longer trims leading non-word chars"
        )

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_normalize_let_cond_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_normalize_let_cond /"
              " let_cond_from_text:")
        for p in problems:
            print(" ", p)
        return 1

    out = os.environ.get("OUT_TMP")
    if out:
        src_sha = hashlib.sha256(src.encode()).hexdigest()[:12]
        proof_sha = hashlib.sha256(proof.encode()).hexdigest()[:12]
        lines = [
            f"// GENERATED from sh2perl/src/transforms/text_ops.rs @ {src_sha} proof @ {proof_sha}",
            "[source-anchors]",
        ]
        lines += [f"anchor try_normalize_let_cond:{label}: PRESENT"
                  for label, _ in WRAP_ANCHORS]
        lines += [f"anchor let_cond_from_text:{label}: PRESENT"
                  for label, _ in CORE_ANCHORS]
        lines.append("[proof-fragments]")
        lines += [f"fragment {frag}: PRESENT" for frag in spec_fragments()]
        pathlib.Path(out).write_text("\n".join(lines) + "\n")

    print("OK: try_normalize_let_cond_spec.rs matches the real"
          " text_ops.rs::try_normalize_let_cond and let_cond_from_text")
    return 0


if __name__ == "__main__":
    sys.exit(main())
