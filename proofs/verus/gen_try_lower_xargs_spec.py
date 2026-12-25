#!/usr/bin/env python3
"""Regeneration guard for try_lower_xargs_spec.rs.

The proof `try_lower_xargs_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_xargs`: which `xargs` shapes
it accepts (a bare `xargs` with no arguments, a literal word, a trimmed text
with no internal newline, tab, vertical tab, form feed, or double space, and
an offered `StringTrim`)
and which it refuses (any argument, a dynamic word, a non-literal text, a
forbidden whitespace run, and an unoffered `StringTrim`).

This script re-extracts `try_lower_xargs` from the SOURCE and checks that
the shapes and order the proof relies on are still present:

  * the empty-argument guard (`if !args.is_empty()`),
  * the literal-word guard (`if !is_literal`),
  * the literal extraction (`if let IrExpr::Str(t, _) = &text`),
  * the trim over the six POSIX isspace bytes
    (`let inner = t.trim_matches(|c: char| c == ' ' || c == '\\t' ||
    c == '\\n' || c == '\\r' || c == '\\u{0b}' || c == '\\u{0c}');`),
  * the forbidden-run check (`contains('\\n')`, `contains('\\t')`,
    `contains('\\u{0b}')`, `contains('\\u{0c}')`, `contains("  ")`),
  * the non-literal refusal (`else { return None; }`),
  * the `StringTrim { text, leading: true, trailing: true }` node, and
    the `offered("StringTrim")` filter.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_xargs_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_xargs_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("empty args guard", "if !args.is_empty() {"),
    ("empty args refusal", "return None;"),
    ("is_literal guard", "if !is_literal {"),
    ("literal extraction", "if let IrExpr::Str(t, _) = &text {"),
    ("trim six-byte class", "let inner = t.trim_matches(|c: char| c == ' ' || c == '\\t' || c == '\\n' || c == '\\r' || c == '\\u{0b}' || c == '\\u{0c}');"),
    ("forbidden whitespace check", "if inner.contains('\\n') || inner.contains('\\t') || inner.contains('\\u{0b}') || inner.contains('\\u{0c}') || inner.contains(\"  \") {"),
    ("non-literal refusal", "} else { return None; }"),
    ("trim node", "Some(IrExpr::Ext(Box::new(StringTrim {"),
    ("leading trim", "leading: true,"),
    ("trailing trim", "trailing: true,"),
    ("offered filter", '.filter(|_| offered("StringTrim"))'),
]

ORDER = [
    "empty args guard",
    "is_literal guard",
    "literal extraction",
    "trim six-byte class",
    "forbidden whitespace check",
    "non-literal refusal",
    "trim node",
    "leading trim",
    "trailing trim",
    "offered filter",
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
        "pub open spec fn is_ws(c: char) -> bool",
        "pub open spec fn trim_start_from(",
        "pub open spec fn trim_end_from(",
        "pub open spec fn inner_start(",
        "pub open spec fn inner_end(",
        "pub open spec fn has_forbidden_range(",
        "pub open spec fn inner_clean(",
        "pub open spec fn try_lower_xargs_spec(",
        "pub proof fn accepted_means_ok(",
        "pub proof fn accepted_shape(",
        "pub proof fn clean_accepts(",
        "pub proof fn dirty_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_xargs")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_xargs_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_xargs_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_xargs.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_xargs_spec.rs matches the real"
          " text_ops.rs::try_lower_xargs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
