#!/usr/bin/env python3
"""Regeneration guard for try_lower_grep_count_spec.rs.

The proof `try_lower_grep_count_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_grep_count`: which
`grep -c PAT PATH | cat` pipelines fold to a streaming count and which keep
the original command.

This script re-extracts the function from the SOURCE and checks that the
shapes, order, and `offered("ForEachLine")` gate the proof relies on are
still present:

  * stage 2 destructuring (`exec`/`builtin`, `[Str(name), Array(args)]`),
    the `cat` name check and the empty-argv check,
  * stage 1 destructuring, the `grep` name and arity check,
  * the literal `-c` flag check,
  * the pattern match: `Str`, single-part `Interpolate` with `Lit` part,
    and the refusal arm,
  * the path match: literal non-dash `Str` and the refusal arm,
  * the `streaming_line_count(path, Some(pat))` call,
  * `streaming_line_count`'s `if !offered("ForEachLine") { return None; }`
    gate.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_grep_count_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_grep_count_spec.rs"

ANCHORS = [
    ("stage2 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = stage2 else { return None };"),
    ("stage2 shell call", 'if !(f2 == "exec" || f2 == "builtin") { return None; }'),
    ("stage2 argv shape",
     "let [IrExpr::Str(n2, _), IrExpr::Array(ca)] = a2.as_slice() else { return None };"),
    ("stage2 cat and empty", 'if !(n2 == "cat" && ca.is_empty()) { return None; }'),
    ("stage1 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = stage1 else { return None };"),
    ("stage1 shell call", 'if !(f1 == "exec" || f1 == "builtin") { return None; }'),
    ("stage1 argv shape",
     "let [IrExpr::Str(n1, _), IrExpr::Array(ga)] = a1.as_slice() else { return None };"),
    ("stage1 grep and arity", 'if n1 != "grep" || ga.len() != 3 { return None; }'),
    ("flag -c check",
     'let is_c = matches!(&ga[0], IrExpr::Str(s, _) if s.as_str() == "-c");'),
    ("flag refusal", "if !is_c { return None; }"),
    ("pattern match start", "let pat = match &ga[1] {"),
    ("pattern literal", "IrExpr::Str(s, _) => IrExpr::Str(s.clone(), StrStyle::DoubleQuoted),"),
    ("pattern interpolate guard", "IrExpr::Interpolate(p) if p.len() == 1 => match &p[0] {"),
    ("pattern interpolate lit",
     "InterpPart::Lit(s) => IrExpr::Str(s.clone(), StrStyle::DoubleQuoted),"),
    ("pattern interpolate refusal", "_ => return None, },"),
    ("pattern refusal", "_ => return None, };"),
    ("path match start", "let path = match &ga[2] {"),
    ("path literal guard", "IrExpr::Str(s, _) if !s.starts_with('-') =>"),
    ("path literal clone", "IrExpr::Str(s.clone(), StrStyle::DoubleQuoted),"),
    ("path refusal", "_ => return None,"),
    ("streaming call", "streaming_line_count(path, Some(pat))"),
]

ORDER = [
    "stage2 destructure",
    "stage2 shell call",
    "stage2 argv shape",
    "stage2 cat and empty",
    "stage1 destructure",
    "stage1 shell call",
    "stage1 argv shape",
    "stage1 grep and arity",
    "flag -c check",
    "flag refusal",
    "pattern match start",
    "pattern literal",
    "pattern interpolate guard",
    "pattern interpolate lit",
    "pattern interpolate refusal",
    "pattern refusal",
    "path match start",
    "path literal guard",
    "path literal clone",
    "streaming call",
]

STREAM_ANCHORS = [
    ("foreachline gate", 'if !offered("ForEachLine") { return None; }'),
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


def flatten(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check_source(body: str) -> list:
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in ANCHORS:
        f = flatten(needle)
        by_label.setdefault(label, f)
        if f not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    last = -1
    for label in ORDER:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier check")
            break
        last = pos
    return problems


def check_stream(body: str) -> list:
    flat = flatten(body)
    problems = []
    for label, needle in STREAM_ANCHORS:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    return problems


SPEC_FRAGMENTS = [
    "pub enum Part {",
    "pub enum Arg {",
    "pub type Cmd =",
    "pub enum GrepCountOut {",
    "pub open spec fn starts_with_dash(",
    "pub open spec fn is_c_flag(",
    "pub open spec fn pattern_of(",
    "pub open spec fn path_of(",
    "pub open spec fn cat_stage(",
    "pub open spec fn grep_count_inputs(",
    "pub open spec fn try_lower_grep_count_spec(",
    "pub proof fn accepted_iff(",
    "pub proof fn accepted_pair_is_extracted(",
    "pub proof fn accepted_pins(",
    "pub proof fn refusal_pins(",
]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_grep_count")
    stream = extract_fn(src, "streaming_line_count")
    problems = check_source(body) + check_stream(stream)

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_grep_count_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_grep_count /"
              " streaming_line_count:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_grep_count_spec.rs matches the real"
          " text_ops.rs::try_lower_grep_count and streaming_line_count")
    return 0


if __name__ == "__main__":
    sys.exit(main())
