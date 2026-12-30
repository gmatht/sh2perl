#!/usr/bin/env python3
"""Regeneration guard for streaming_line_count_spec.rs.

The proof `streaming_line_count_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::streaming_line_count` and
`loop_var_read` (the streaming `ForEachLine` line-counter block).

This script re-extracts both functions from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * `loop_var_read`: `IrExpr::Var(lv.to_string(), None)`;
  * `streaming_line_count`: the `offered("ForEachLine")` refusal gate, one
    fresh `next_seq()` id `k`, the `__lc{k}` / `__l{k}` names, the plain
    scalar increment target, `BinOp { Var(cnt), Add, Int(1) }`, the guarded
    `StringContains { text: loop_var_read(&lv), pattern: pat }` inside an
    `If` with empty elsifs/else, the unguarded bare increment, and the final
    `Block` of [Assign cnt=0, Ext ForEachLine { source, var: lv, limit: None,
    body }, Output getVar(cnt) newline=true].

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_streaming_line_count_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "streaming_line_count_spec.rs"

# streaming_line_count anchors, in source order.
ANCHORS = [
    ("offered gate", 'if !offered("ForEachLine") { return None; }'),
    ("fresh id", "let k = next_seq();"),
    ("counter name", 'let cnt = format!("__lc{}", k);'),
    ("loop var name", 'let lv = format!("__l{}", k);'),
    ("increment target", "targets: vec![AssignTarget { var: cnt.clone(), sigil: None, indices: vec![] }],"),
    ("increment binop", "expr: IrExpr::BinOp {"),
    ("increment lhs", "lhs: Box::new(IrExpr::Var(cnt.clone(), None)),"),
    ("increment op", "op: BinOpKind::Add,"),
    ("increment rhs", "rhs: Box::new(IrExpr::Int(1)),"),
    ("increment asm", "asm: None,"),
    ("guard match", "match guard {"),
    ("guard some", "Some(pat) => {"),
    ("guard cond", "let cond = IrExpr::Ext(Box::new(StringContains {"),
    ("guard text", "text: loop_var_read(&lv),"),
    ("guard pattern", "pattern: pat,"),
    ("guard if", "body.push(IrStmt::If { cond, then: vec![incr], elsifs: vec![], else_: vec![] });"),
    ("guard none", "None => body.push(incr),"),
    ("return some", "Some(IrStmt::Block(vec!["),
    ("init assign", "targets: vec![AssignTarget { var: cnt.clone(), sigil: None, indices: vec![] }], expr: IrExpr::Int(0),"),
    ("foreachline", "IrStmt::Ext(Box::new(ForEachLine { source, var: lv, limit: None, body })),"),
    ("output", "IrStmt::Output {"),
    ("output getvar", 'func: "getVar".to_string(),'),
    ("output arg", "args: vec![IrExpr::Str(cnt, StrStyle::DoubleQuoted)],"),
    ("output newline", "newline: true,"),
    ("output target", "target: None,"),
]

# loop_var_read anchors.
LOOP_ANCHORS = [
    ("loop read var", "IrExpr::Var(lv.to_string(), None)"),
]

SPEC_FRAGMENTS = [
    "pub enum VarId {",
    "pub enum Expr {",
    "pub enum Stmt {",
    "pub open spec fn loop_var_read_spec(",
    "pub open spec fn incr_stmt(",
    "pub open spec fn guard_body(",
    "pub open spec fn streaming_line_count_spec(",
    "pub proof fn accepted_iff_offered(",
    "pub proof fn accepted_block_shape(",
    "pub proof fn guard_decides_body(",
    "pub proof fn loop_var_read_is_plain_var(",
    "pub proof fn accepted_pins(",
    "pub proof fn refusal_pins(",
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


def check(body: str, fn_name: str, anchors: list) -> list:
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in anchors:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"{fn_name}/{label}: source no longer has `{needle}`")
    if not problems:
        last = -1
        for label, _ in anchors:
            pos = flat.find(by_label[label], last + 1)
            if pos < 0:
                problems.append(
                    f"{fn_name}/order: `{label}` is missing or moved"
                )
                break
            last = pos
    return problems


def main() -> int:
    src = SRC.read_text()
    stream = extract_fn(src, "streaming_line_count")
    loop_read = extract_fn(src, "loop_var_read")
    problems = check(stream, "streaming_line_count", ANCHORS)
    problems += check(loop_read, "loop_var_read", LOOP_ANCHORS)

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: streaming_line_count_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::streaming_line_count /"
              " loop_var_read:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: streaming_line_count_spec.rs matches the real"
          " text_ops.rs::streaming_line_count and loop_var_read")
    return 0


if __name__ == "__main__":
    sys.exit(main())
