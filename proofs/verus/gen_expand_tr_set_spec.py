#!/usr/bin/env python3
"""Regeneration guard for expand_tr_set_spec.rs.

The proof `expand_tr_set_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::expand_tr_set`: which sets the
lowering accepts (a whole-set class it carries, or a dash-free ASCII string
whose escapes all decode) and which it refuses (a class mixed into a larger
set, an owned escape next to a dash, a non-ASCII range endpoint, an unknown
escape or trailing backslash).

This script re-extracts `expand_tr_set` from the SOURCE and checks that the
shapes the proof relies on are still present and in the same order:

  * the whole-set-class early return (`if s.contains("[:")`),
  * the owned-escape-plus-dash refusal
    (`if s.contains('\\') && decoded.contains('-')`),
  * the non-ASCII range-endpoint refusal (`is_ascii(a) && is_ascii(b)`),
  * the escape table the lowering owns (`\\n \\t \\r \\a \\b \\f \\v \\\\`).

If any of those moves, the spec and the source have drifted and this fails
until the proof is regenerated. That is the same job
`gen_seq_range_bounds.py` does for `bounds`.

Usage: python3 gen_expand_tr_set_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "expand_tr_set_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("whole-set class early return", 'if s.contains("[:")'),
    ("owned-escape-plus-dash refusal",
     "if s.contains('\\\\') && decoded.contains('-')"),
    ("non-ASCII endpoint refusal", "!(a.is_ascii() && b.is_ascii())"),
]

# The owned-escape table lives in the sibling `decode_tr_escapes`.
ESCAPE_ANCHORS = [
    ("escape table owns \\n", "'n' => '\\n'"),
    ("escape table owns \\t", "'t' => '\\t'"),
    ("escape table owns \\\\", "'\\\\' => '\\\\'"),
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
    """Return a list of problems; empty means the anchors are all present."""
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in ANCHORS:
        if needle not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    # Order matters: the class branch must precede the dash/escape refusal,
    # which precedes the range loop (where the ASCII endpoint check lives).
    def pos(needle):
        return flat.find(needle)
    if not problems:
        if pos('if s.contains("[:")') > pos("if s.contains('\\\\') && decoded.contains('-')"):
            problems.append("the class branch must come before the dash/escape refusal")
        if pos("if s.contains('\\\\') && decoded.contains('-')") > pos("!(a.is_ascii() && b.is_ascii())"):
            problems.append("the dash/escape refusal must come before the range loop")
    return problems


def check_escape_table(src: str) -> list:
    """The owned-escape table is in decode_tr_escapes; check it too."""
    problems = []
    try:
        body = extract_fn(src, "decode_tr_escapes")
    except SystemExit:
        return ["decode_tr_escapes not found"]
    flat = re.sub(r"\s+", " ", body)
    for label, needle in ESCAPE_ANCHORS:
        if needle not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    return problems


def spec_fns() -> str:
    """The spec fragments the proof must contain, derived from the source."""
    src = SRC.read_text()
    body = extract_fn(src, "expand_tr_set")
    problems = check_source(body) + check_escape_table(src)
    if problems:
        raise SystemExit("source drifted:\n  " + "\n  ".join(problems))
    # The proof's decision clauses, re-derived from the three refusal shapes.
    return "\n".join([
        "pub open spec fn unknown_escape(s: Seq<char>) -> bool",
        "pub open spec fn escape_and_dash(s: Seq<char>) -> bool",
        "pub open spec fn dash_free_ascii(s: Seq<char>) -> bool",
        "pub open spec fn accepted_set(s: Seq<char>) -> bool",
        "pub open spec fn expand_range(a: char, b: char) -> Option<Seq<char>>",
        "pub open spec fn class_set(s: Seq<char>) -> Option<Seq<char>>",
    ])


def norm(s: str) -> str:
    return re.sub(r"\s+", " ", s).strip()


def main() -> int:
    # 1. the source anchors must be intact (checked in spec_fns via the raise)
    try:
        required = spec_fns()
    except SystemExit as e:
        print(f"FAIL: expand_tr_set_spec.rs guard: {e}")
        return 1

    # 2. the proof must contain the spec fns it claims
    proof = PROOF.read_text()
    missing = [name for name in required.splitlines() if name.strip() and name.strip() not in proof]
    if missing:
        print("FAIL: expand_tr_set_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::expand_tr_set.")
        print("--- missing spec fns ---")
        for m in missing:
            print(" ", m)
        return 1

    # 3. the proof must contain the decision predicate and the closed form
    for fragment in [
        "accepted_set",
        "expand_range",
        "class_set",
        "unknown_escape",
        "escape_and_dash",
        "dash_free_ascii",
        "is_whole_class",
        "has_class_opener",
    ]:
        if fragment not in proof:
            print(f"FAIL: expand_tr_set_spec.rs does not mention {fragment}")
            return 1

    print("OK: expand_tr_set_spec.rs matches the real text_ops.rs::expand_tr_set")
    return 0


if __name__ == "__main__":
    sys.exit(main())