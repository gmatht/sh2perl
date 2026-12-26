#!/usr/bin/env python3
"""Regeneration guard for try_lower_cat_pipe_spec.rs.

The proof `try_lower_cat_pipe_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_cat_pipe` together with
`streaming_line_count`: which `cat F | wc -l` and `cat F | cut ...`
pipelines lower to streaming `ForEachLine` forms and which keep the original
command.

This script re-extracts both functions from the SOURCE and checks that the
shapes, order, and offered gate the proof relies on are still present:

  * stage 1 destructuring (`exec`/`builtin`, `[Str(name), Array(args)]`),
    the `cat` name/arity check, and the literal non-dash path match,
  * the `wc` stage-2 branch: destructuring, `wc`, one `-l` literal arg,
    and the `streaming_line_count(path, None)` call,
  * the `cut` stage-2 branch: destructuring, `cut`, the
    `try_lower_cut(loop_var_read("__l"), ca)` call, the returned
    `ForEachLine` block, and its position after the wc branch,
  * the final `None`,
  * `streaming_line_count`'s `if !offered("ForEachLine") { return None; }`
    gate.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_cat_pipe_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_cat_pipe_spec.rs"

# try_lower_cat_pipe anchors, in source order.
ANCHORS = [
    ("stage1 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = stage1 else { return None };"),
    ("stage1 shell call", 'if !(f1 == "exec" || f1 == "builtin") { return None; }'),
    ("stage1 argv shape",
     "let [IrExpr::Str(n1, _), IrExpr::Array(a1a)] = a1.as_slice() else { return None };"),
    ("cat name and arity", 'if n1 != "cat" || a1a.len() != 1 { return None; }'),
    ("path match start", "let path = match &a1a[0] {"),
    ("path literal guard", "IrExpr::Str(s, _) if !s.starts_with('-') =>"),
    ("path literal clone", "IrExpr::Str(s.clone(), StrStyle::DoubleQuoted),"),
    ("path refusal", "_ => return None,"),
    # wc branch
    ("wc stage2 destructure",
     "if let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = stage2 {"),
    ("wc shell call", 'if f2 == "exec" || f2 == "builtin" {'),
    ("wc argv shape",
     "if let [IrExpr::Str(n2, _), IrExpr::Array(wa)] = a2.as_slice() {"),
    ("wc -l condition",
     'if n2 == "wc" && wa.len() == 1 && matches!(&wa[0], IrExpr::Str(f, _) if f.as_str() == "-l") {'),
    ("wc streaming call", "return streaming_line_count(path, None);"),
    # cut branch
    ("cut stage2 destructure",
     "if let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = stage2 {"),
    ("cut shell call", 'if f2 == "exec" || f2 == "builtin" {'),
    ("cut argv shape",
     "if let [IrExpr::Str(n2, _), IrExpr::Array(ca)] = a2.as_slice() {"),
    ("cut name guard", 'if n2 == "cut" {'),
    ("cut lower call",
     'if let Some(field) = try_lower_cut(loop_var_read("__l"), ca) {'),
    ("cut for-each-line start", "return Some(IrStmt::Ext(Box::new(ForEachLine {"),
    ("cut source", "source: path,"),
    ("cut loop var", 'var: "__l".to_string(),'),
    ("cut limit", "limit: None,"),
    ("cut output", "body: vec![IrStmt::Output {"),
    ("cut output value", "value: field, newline: true, target: None,"),
]

ORDER = [label for label, _ in ANCHORS]

# streaming_line_count anchors.
STREAM_ANCHORS = [
    ("foreachline gate", 'if !offered("ForEachLine") { return None; }'),
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # find the opening brace of the body after the parameter list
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
    # The function must end with the final `None`.
    if not body.rstrip().endswith("None\n}"):
        problems.append("final None: try_lower_cat_pipe no longer ends with None")
    return problems


def check_stream(body: str) -> list:
    flat = flatten(body)
    problems = []
    for label, needle in STREAM_ANCHORS:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Arg {",
        "pub open spec fn starts_with_dash(",
        "pub open spec fn cat_path(",
        "pub open spec fn wc_l_stage(",
        "pub open spec fn cut_stage(",
        "pub open spec fn try_lower_cat_pipe_spec(",
        "pub proof fn accepted_means_cat_path(",
        "pub proof fn accepted_shape(",
        "pub proof fn accepted_wc_needs_offered(",
        "pub proof fn accepted_cut_needs_cut(",
        "pub proof fn cut_needs_no_offered(",
        "pub proof fn no_cat_path_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_cat_pipe")
    stream = extract_fn(src, "streaming_line_count")
    problems = check_source(body) + check_stream(stream)

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_cat_pipe_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_cat_pipe /"
              " streaming_line_count:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_cat_pipe_spec.rs matches the real"
          " text_ops.rs::try_lower_cat_pipe and streaming_line_count")
    return 0


if __name__ == "__main__":
    sys.exit(main())
