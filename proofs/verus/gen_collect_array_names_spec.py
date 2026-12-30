#!/usr/bin/env python3
"""Regeneration guard for collect_array_names_spec.rs.

The proof `collect_array_names_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::collect_array_names` (the
array-variable census).

This script re-extracts `collect_array_names` from the SOURCE and checks that
the shapes, guards and order the proof relies on are still present:

  * `DeclareArray` arm inserts `var`;
  * `Assign` arm: `arr_rhs` is true for `IrExpr::Array` or a `setArray` /
    `setArrayAppend` call, and a target is inserted when its indices are
    non-empty or `arr_rhs` is true;
  * `Expr(Call)` arm matches `setArray`, `setArrayAppend`, `readarray`,
    `mapfile`, and inserts a first `Str` argument with leading dashes
    stripped via `trim_start_matches('-')`;
  * recursion: `If` (then, elsifs, else), `While`/`DoWhile`/`For`/`Function`/
    `Subshell`/`Background`/`Block`/`Try` (body), `Redirect` (inner),
    `ForInit` (init and body), `Case` (clause bodies).

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_collect_array_names_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "collect_array_names_spec.rs"

ANCHORS = [
    ("DeclareArray arm", "IrStmt::DeclareArray { var, .. } => { out.insert(var.clone()); }"),
    ("Assign arm", "IrStmt::Assign { targets, expr, .. } => {"),
    ("array literal rhs", "IrExpr::Array(..) => true,"),
    ("setArray rhs",
     'IrExpr::Call { func, .. } => matches!(func.as_str(), "setArray" | "setArrayAppend"),'),
    ("targets loop", "for t in targets {"),
    ("marker guard", "if !t.indices.is_empty() || arr_rhs {"),
    ("insert target", "out.insert(t.var.clone());"),
    ("ExprCall arm", "IrStmt::Expr(IrExpr::Call { func, args }) => {"),
    ("call names",
     'matches!(func.as_str(), "setArray" | "setArrayAppend" | "readarray" | "mapfile")'),
    ("first arg Str", "if let Some(IrExpr::Str(n, _)) = args.first() {"),
    ("dash strip", 'out.insert(n.trim_start_matches(\'-\').to_string());'),
    ("If arm", "IrStmt::If { then, elsifs, else_, .. } => {"),
    ("If then", "sub.push(then);"),
    ("If elsifs", "for (_, b) in elsifs.iter() { sub.push(b); }"),
    ("If else", "sub.push(else_);"),
    ("body arm",
     "IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. }"),
    ("For body", "| IrStmt::For { body, .. } | IrStmt::Function { body, .. }"),
    ("shell bodies", "| IrStmt::Subshell(body) | IrStmt::Background(body) | IrStmt::Block(body)"),
    ("Try body", "| IrStmt::Try { body, .. } => sub.push(body),"),
    ("Redirect arm", "IrStmt::Redirect { inner, .. } => sub.push(inner),"),
    ("ForInit arm", "IrStmt::ForInit { init, body, .. } => { sub.push(init); sub.push(body); }"),
    ("Case arm", "IrStmt::Case { clauses, .. } => {"),
    ("Case clauses", "for cl in clauses.iter() { sub.push(&cl.body); }"),
    ("recursion", "for b in sub { collect_array_names(b, out); }"),
]
SPEC_FRAGMENTS = [
    "pub enum ExprShape",
    "pub struct Target",
    "pub enum Stmt",
    "pub open spec fn name_set_array(",
    "pub open spec fn name_set_array_append(",
    "pub open spec fn name_readarray(",
    "pub open spec fn name_mapfile(",
    "pub open spec fn strip_dashes(",
    "pub open spec fn is_array_rhs(",
    "pub open spec fn target_marks(",
    "pub open spec fn call_names_array(",
    "pub open spec fn targets_mark(",
    "pub open spec fn stmt_has_marker(",
    "pub open spec fn children(",
    "pub open spec fn census(",
    "pub proof fn seq_len1<T>(",
    "pub proof fn empty_no_census(",
    "pub proof fn other_stmt_no_census(",
    "pub proof fn census_monotone_fuel(",
    "pub proof fn declare_array_marks(",
    "pub proof fn indexed_assign_marks(",
    "pub proof fn indexed_assign_refuses(",
    "pub proof fn plain_scalar_assign_ignored(",
    "pub proof fn array_rhs_marks_all_targets(",
    "pub proof fn expr_call_marks_stripped(",
    "pub proof fn unrelated_call_ignored(",
    "pub proof fn parens_are_searched_through(",
    "pub proof fn strip_dashes_pins(",
    "pub proof fn marker_pins(",
    "pub proof fn recursion_pins(",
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


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "collect_array_names")
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in ANCHORS:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"collect_array_names/{label}: source no longer has `{needle}`")
    if not problems:
        last = -1
        for label, _ in ANCHORS:
            pos = flat.find(by_label[label], last + 1)
            if pos < 0:
                problems.append(
                    f"collect_array_names/order: `{label}` is missing or moved"
                )
                break
            last = pos

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: collect_array_names_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::collect_array_names:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: collect_array_names_spec.rs matches the real"
          " text_ops.rs::collect_array_names")
    return 0


if __name__ == "__main__":
    sys.exit(main())
