#!/usr/bin/env python3
"""Regeneration guard for try_lower_grep_wc_spec.rs.

The proof `try_lower_grep_wc_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_grep_wc`: which
`grep P F | wc -l` pipelines lower to a streaming filtered count and which
keep the original command.

This script re-extracts the function from the SOURCE and checks that the
shapes, order, and offered gate the proof relies on are still present:

  * stage 2: one `exec`/`builtin` call `wc` with exactly one literal arg
    `-l`,
  * stage 1: one `exec`/`builtin` call `grep` with exactly two args, each
    literal `Str` or single-literal `Interpolate`,
  * the non-dash path check (`starts_with('-') { return None; }`),
  * the `streaming_line_count(path, Some(pat))` call,
  * the final `None`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_grep_wc_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_grep_wc_spec.rs"

ANCHORS = [
    ("wc stage2 call shape",
     "[IrStmt::Expr(IrExpr::Call { func, args })]\n"
     "        if (func == \"exec\" || func == \"builtin\")\n"
     "            && matches!(args.as_slice(),\n"
     "                [IrExpr::Str(n, _), IrExpr::Array(wa)] if n == \"wc\" && wa.len() == 1\n"
     "                    && matches!(&wa[0], IrExpr::Str(f, _) if f.as_str() == \"-l\"))"),
    ("wc guard",
     "if !wc_args_ok { return None; }"),
    ("stage1 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func, args })] = stage1 else { return None };"),
    ("stage1 shell call",
     "if !(func == \"exec\" || func == \"builtin\") { return None; }"),
    ("stage1 argv shape",
     "let [IrExpr::Str(n, _), IrExpr::Array(a)] = args.as_slice() else { return None };"),
    ("grep name and arity",
     "if n != \"grep\" || a.len() != 2 { return None; }"),
    ("literal str arm",
     "IrExpr::Str(s, _) => strs.push(s.as_str()),"),
    ("interpolate arm",
     "IrExpr::Interpolate(p) if p.len() == 1 => {"),
    ("interpolate lit arm",
     "match &p[0] { InterpPart::Lit(s) => strs.push(s.as_str()), _ => return None }"),
    ("non-literal refusal",
     "_ => return None,"),
    ("literal count check",
     "if strs.len() != 2 || strs[1].starts_with('-') { return None; }"),
    ("pattern construction",
     "let pat = IrExpr::Str(strs[0].to_string(), StrStyle::DoubleQuoted);"),
    ("path construction",
     "let path = IrExpr::Str(strs[1].to_string(), StrStyle::DoubleQuoted);"),
    ("streaming call",
     "streaming_line_count(path, Some(pat))"),
]

ORDER = [label for label, _ in ANCHORS]

# streaming_line_count anchors: the offered gate the model takes as input.
STREAM_ANCHORS = [
    ("foreachline gate", "if !offered(\"ForEachLine\") { return None; }"),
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
    """Return a list of problems; empty means the anchors are all present."""
    flat = flatten(body)
    problems = []
    for label, needle in ANCHORS:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: flatten(needle) for label, needle in ANCHORS}
    last = -1
    for label in ORDER:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    # The function must end with the streaming_line_count call.
    if not body.rstrip().endswith("streaming_line_count(path, Some(pat))\n}"):
        problems.append("final call: try_lower_grep_wc no longer ends with"
                        " streaming_line_count(path, Some(pat))")
    return problems


def check_stream(body: str) -> list:
    flat = flatten(body)
    problems = []
    for label, needle in STREAM_ANCHORS:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    return problems


SPEC_FRAGMENTS = [
    "pub enum Arg {",
    "pub open spec fn starts_with_dash(",
    "pub open spec fn literal_arg(",
    "pub open spec fn wc_l_stage(",
    "pub open spec fn grep_pat_path(",
    "pub open spec fn try_lower_grep_wc_spec(",
    "pub proof fn accepted_iff(",
    "pub proof fn accepted_returns_grep_path_pattern(",
    "pub proof fn accepted_pins(",
    "pub proof fn refusal_pins(",
]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_grep_wc")
    stream = extract_fn(src, "streaming_line_count")
    problems = check_source(body) + check_stream(stream)

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_grep_wc_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_grep_wc /"
              " streaming_line_count:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_grep_wc_spec.rs matches the real"
          " text_ops.rs::try_lower_grep_wc")
    return 0


if __name__ == "__main__":
    sys.exit(main())
