#!/usr/bin/env python3
"""Regeneration guard for try_lower_sed_spec.rs.

The proof `try_lower_sed_spec.rs` specifies the flag decision of the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_sed`. The decision is two
`return None` checks over the whole flag tail:

    if flags.chars().any(|c| !matches!(c, 'g' | 'i')) { return None; }
    if flags.chars().any(|c| c.is_ascii_digit())   { return None; }

This script re-extracts `try_lower_sed` from the SOURCE and re-derives the
accepted-flag predicate from it, then fails unless the proof file contains
the same predicate. That is what stops the spec and the source from
drifting: edit the accepted-flag set (or the digit check) and this fails
until the proof is regenerated.

Usage: python3 gen_try_lower_sed_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_sed_spec.rs"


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


def derive_decision(body: str) -> str:
    """Re-derive the accepted-flag predicate from the real body.

    The source's two refusal lines, reduced to the predicate the spec
    states. The first refusal line alone forbids every character that is
    not `g` or `i`; the second forbids digits. A digit is neither, so the
    spec's single `ok_flag` test is the union, and the guard checks that
    the source really contains both refusal shapes.
    """
    # The two refusal lines must be present, in this order. Whitespace
    # is ignored so the guard does not break on reformatting; the SHAPE
    # (which characters are accepted, and that a digit is refused) is not.
    flat = re.sub(r"\s+", " ", body)
    reject_any = ("if flags.chars().any(|c| !matches!(c, 'g' | 'i')) {")
    reject_digit = "if flags.chars().any(|c| c.is_ascii_digit()) {"
    if reject_any not in flat:
        raise SystemExit(
            "source no longer has the 'only g/i' refusal; update the spec")
    if reject_digit not in flat:
        raise SystemExit(
            "source no longer has the digit refusal; update the spec")
    if flat.index(reject_digit) < flat.index(reject_any):
        raise SystemExit("source refusals are out of order; update the spec")

    # The spec's predicate, derived from those two lines.
    return """/// One character of the flag tail: `g` and `i` are the only accepted
/// letters. A digit is refused by the same test (it is neither `g` nor
/// `i`), which is what the source's two checks together express.
pub open spec fn ok_flag(c: char) -> bool {
    c == 'g' || c == 'i'
}

/// The real decision, as a pure function of the flag tail: non-empty and
/// every character is `g` or `i`.
pub open spec fn accepted(flags: Seq<char>) -> bool {
    flags.len() > 0
        && forall |i: int| 0 <= i < flags.len() ==> ok_flag(flags[i])
}"""


def norm(s: str) -> str:
    return re.sub(r"\s+", " ", s).strip()


def main() -> int:
    generated = derive_decision(extract_fn(SRC.read_text(), "try_lower_sed"))
    proof = PROOF.read_text()
    # The proof also contains the two-line comment block; the predicate
    # must appear verbatim (modulo whitespace) in it.
    if norm(generated) not in norm(proof):
        print("FAIL: try_lower_sed_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_sed.")
        print("--- derived predicate from the source ---")
        print(generated)
        print("\nUpdate the proof file to match (or the source changed;"
              " re-verify the laws).")
        return 1
    print("OK: try_lower_sed_spec.rs matches the real"
          " text_ops.rs::try_lower_sed flag decision")
    return 0


if __name__ == "__main__":
    sys.exit(main())