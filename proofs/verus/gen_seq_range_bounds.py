#!/usr/bin/env python3
"""Regeneration guard for seq_range_bounds.rs.

The proof `seq_range_bounds.rs` specifies the REAL
`sh2perl/src/transforms/seq_range_for.rs::bounds` as a pure spec, unfolding
two std primitives into their exact definitions so the body is checkable
(`i64::abs_diff` = |a-b|, `bool::then_some` = if c {Some(v)} else {None}),
and using unbounded `int` for the span.

This script regenerates that spec fn from the SOURCE and fails if the proof
file does not contain it. That is what stops the spec and the source from
drifting: edit `bounds` and this fails until the proof is regenerated.

Usage: python3 gen_seq_range_bounds.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/seq_range_for.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "seq_range_bounds.rs"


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


def unfold(body: str) -> str:
    """Unfold the two std primitives the spec cannot call, to their exact defs."""
    body = body.replace(
        "end.abs_diff(start)",
        "if end >= start { end - start } else { start - end }",
    )
    body = body.replace(
        "(span <= MAX_SPAN as u64).then_some((start, end))",
        "if span <= MAX_SPAN as u64 { Some((start, end)) } else { None }",
    )
    return body


def spec_fn() -> str:
    """The canonical spec fn text, derived from the real body."""
    body = unfold(extract_fn(SRC.read_text(), "bounds"))
    # Rewrite the body into the pure-spec form the proof uses: span as int,
    # compare to MAX_SPAN as int.
    body = body.replace(
        "let span = if end >= start { end - start } else { start - end };",
        "let span: int = if end >= start { (end - start) as int } else { (start - end) as int };",
    )
    body = body.replace(
        "if span <= MAX_SPAN as u64 { Some((start, end)) } else { None }",
        "if span <= MAX_SPAN as int { Some((start, end)) } else { None }",
    )
    # The proof declares it `pub open spec fn bounds(...)`, not `fn bounds`.
    body = body.replace("fn bounds(start: i64, end: i64)",
                        "pub open spec fn bounds(start: i64, end: i64)")
    return body


def norm(s: str) -> str:
    return re.sub(r"\s+", " ", s).strip()


def main() -> int:
    generated = spec_fn()
    proof = PROOF.read_text()
    if norm(generated) not in norm(proof):
        print("FAIL: seq_range_bounds.rs is out of sync with the real"
              " src/transforms/seq_range_for.rs::bounds.")
        print("--- regenerated spec fn from the source ---")
        print(generated)
        print("\nUpdate the proof file's spec fn to match (or the source changed;"
              " re-verify the law).")
        return 1
    print("OK: seq_range_bounds.rs matches the real seq_range_for.rs::bounds")
    return 0


if __name__ == "__main__":
    sys.exit(main())