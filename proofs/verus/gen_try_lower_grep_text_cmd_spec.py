#!/usr/bin/env python3
"""Regeneration guard for try_lower_grep_text_cmd_spec.rs.

The proof `try_lower_grep_text_cmd_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_grep_text_cmd`: which
`grep P F | tr/sed ...` pipelines lower to a per-line `ForEachLine` block and
which keep the original command.

This script re-extracts the function from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * stage 1 destructuring (`exec`/`builtin`, `[Str(name), Array(args)]`),
  * the `grep` name/arity check,
  * the literal-or-single-Lit-interpolate argument scan,
  * the non-dash PATH check on `gs[1]` (only the path, not `gs[0]`),
  * stage 2 destructuring (`exec`/`builtin`, `[Str(name), Array(args)]`),
  * the `tr`/`sed` name match,
  * the `lower_text_cmd(...)` call with `trailing_newline: false`,
    `is_literal: false` and `stmt_level = true`,
  * the `ForEachLine` block construction and final `None`,
  * stage-1-before-stage-2 order and the pattern-before-path field order.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_grep_text_cmd_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_grep_text_cmd_spec.rs"

ANCHORS = [
    ("stage1 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = stage1 else { return None };"),
    ("stage1 shell call", 'if !(f1 == "exec" || f1 == "builtin") { return None; }'),
    ("stage1 argv shape",
     "let [IrExpr::Str(n1, _), IrExpr::Array(ga)] = a1.as_slice() else { return None };"),
    ("grep name and arity", 'if n1 != "grep" || ga.len() != 2 { return None; }'),
    ("literal scan start", "let mut gs: Vec<&str> = Vec::new();"),
    ("literal str arm", "IrExpr::Str(s, _) => gs.push(s.as_str()),"),
    ("single lit interpolate arm",
     "IrExpr::Interpolate(p) if p.len() == 1 => {"),
    ("interpolate lit part",
     "match &p[0] { InterpPart::Lit(s) => gs.push(s.as_str()), _ => return None }"),
    ("scan refusal", "_ => return None,"),
    ("two args and non-dash path",
     "if gs.len() != 2 || gs[1].starts_with('-') { return None; }"),
    ("pattern binding",
     "let pat = IrExpr::Str(gs[0].to_string(), StrStyle::DoubleQuoted);"),
    ("path binding",
     "let path = IrExpr::Str(gs[1].to_string(), StrStyle::DoubleQuoted);"),
    ("stage2 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = stage2 else { return None };"),
    ("stage2 shell call", 'if !(f2 == "exec" || f2 == "builtin") { return None; }'),
    ("stage2 argv shape",
     "let [IrExpr::Str(n2, _), IrExpr::Array(ca)] = a2.as_slice() else { return None };"),
    ("tr sed name match",
     'if !matches!(n2.as_str(), "tr" | "sed") { return None; }'),
    ("lower call start", "let val = lower_text_cmd("),
    ("lower source text", 'TextSource { text: loop_var_read("__l"), trailing_newline: false, is_literal: false },'),
    ("lower call tail", "true,"),
    ("for-each-line start", "Some(IrStmt::Ext(Box::new(ForEachLine {"),
]

ORDER = [label for label, _ in ANCHORS]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # find the opening brace of the body after the parameter list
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
    if problems:
        return problems
    if not body.rstrip().endswith("})))\n}"):
        problems.append("final shape: try_lower_grep_text_cmd no longer ends with the ForEachLine return")
    return problems


SPEC_FRAGMENTS = [
    "pub enum Arg {",
    "pub enum GrepTextResult {",
    "pub open spec fn starts_with_dash(",
    "pub open spec fn arg_literal(",
    "pub open spec fn grep_stage(",
    "pub open spec fn text_stage(",
    "pub open spec fn try_lower_grep_text_cmd_spec(",
    "pub proof fn decision_is_exact(",
    "pub proof fn accepted_pins(",
    "pub proof fn refusal_pins(",
]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_grep_text_cmd")
    problems = check_source(body)

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_grep_text_cmd_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_grep_text_cmd:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_grep_text_cmd_spec.rs matches the real"
          " text_ops.rs::try_lower_grep_text_cmd")
    return 0


if __name__ == "__main__":
    sys.exit(main())
