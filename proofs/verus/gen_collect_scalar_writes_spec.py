#!/usr/bin/env python3
"""Regeneration guard for collect_scalar_writes_spec.rs.

The proof `collect_scalar_writes_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::collect_scalar_writes` and
`collect_scalar_writes_expr`: the verdict plus the names appended before a
refusal, matching the source's match arms, short-circuit order, and quirks.

This script re-extracts both functions from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present.

Usage: python3 gen_collect_scalar_writes_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "collect_scalar_writes_spec.rs"

# collect_scalar_writes anchors, in source order.
STMT_ANCHORS = [
    ("signature",
     "fn collect_scalar_writes(stmts: &[IrStmt], out: &mut Vec<String>) -> bool {"),
    ("assign arm", "IrStmt::Assign { targets, expr, .. } => {"),
    ("target refusal guard",
     "if !tgt.indices.is_empty() || tgt.sigil.is_some() {"),
    ("target refusal return", "return false;"),
    ("target push", "out.push(tgt.var.clone());"),
    ("assign rhs check", "collect_scalar_writes_expr(expr, out)"),
    ("expr arm", "IrStmt::Expr(e) => collect_scalar_writes_expr(e, out),"),
    ("output arm",
     "IrStmt::Output { value, .. } => collect_scalar_writes_expr(value, out),"),
    ("if arm", "IrStmt::If { cond, then, elsifs, else_, .. } => {"),
    ("if cond", "collect_scalar_writes_expr(cond, out)"),
    ("if then", "&& collect_scalar_writes(then, out)"),
    ("if else-all quirk", "&& else_.iter().all(|_| true)"),
    ("if else", "&& collect_scalar_writes(else_, out)"),
    ("if elsifs",
     "&& elsifs.iter().map(|(_, b)| b).all(|b| collect_scalar_writes(b, out))"),
    ("loop arm",
     "IrStmt::While { cond, body, .. } | IrStmt::DoWhile { body, cond, .. } => {"),
    ("loop cond+body",
     "collect_scalar_writes_expr(cond, out) && collect_scalar_writes(body, out)"),
    ("for arm", "IrStmt::For { var, iter, body } => {"),
    ("for var push", "out.push(var.clone());"),
    ("for checks",
     "collect_scalar_writes_expr(iter, out) && collect_scalar_writes(body, out)"),
    ("block arm",
     "IrStmt::Block(b) | IrStmt::Subshell(b) => collect_scalar_writes(b, out),"),
    ("pipeline arm",
     "IrStmt::Pipeline { stages, .. } => stages.iter().all(|st| collect_scalar_writes(st, out)),"),
    ("refuse arms",
     "IrStmt::Function { .. } | IrStmt::Declare { .. } | IrStmt::DeclareArray { .. } => false,"),
    ("wildcard arm", "_ => false,"),
]

# collect_scalar_writes_expr anchors, in source order.
EXPR_ANCHORS = [
    ("signature", "fn collect_scalar_writes_expr(e: &IrExpr, out: &mut Vec<String>) -> bool {"),
    ("call arm", "IrExpr::Call { func, args } => {"),
    ("dynamic store guard",
     'if func == "setVar" || func == "setArray" || func == "setArrayAppend" {'),
    ("dynamic store refusal", "return false;"),
    ("assign arm", 'if func == "assign" {'),
    ("first str guard", "if let Some(IrExpr::Str(name, _)) = args.first() {"),
    ("assign push", "out.push(name.clone());"),
    ("args recursion", "args.iter().all(|a| collect_scalar_writes_expr(a, out))"),
    ("literal arm",
     "IrExpr::Var(_, _) | IrExpr::Str(_, _) | IrExpr::Int(_) | IrExpr::Bool(_) => true,"),
    ("arith arm", "IrExpr::Arith(a, _) => {"),
    ("arith refusal match",
     "!matches!(a.as_ref(), ArithAst::Assign { .. } | ArithAst::IncDec { .. })"),
    ("arith refusal return", "return false;"),
    ("binop arm", "IrExpr::BinOp { lhs, rhs, .. } => {"),
    ("binop recursion",
     "collect_scalar_writes_expr(lhs, out) && collect_scalar_writes_expr(rhs, out)"),
    ("interp arm", "IrExpr::Interpolate(parts) => parts.iter().all(|p| match p {"),
    ("interp lit", "InterpPart::Lit(_) => true,"),
    ("interp expr", "InterpPart::Expr(x) => collect_scalar_writes_expr(x, out),"),
    ("ext arm",
     "IrExpr::Ext(n) => n.children().iter().all(|c| collect_scalar_writes_expr(c, out)),"),
    ("capture arm", "IrExpr::Capture { .. } => false,"),
    ("wildcard arm", "_ => true,"),
]

SPEC_TYPES = ["Target", "Expr", "Stmt", "Outcome"]
SPEC_FUNCS = [
    "ok", "names", "seq_compose", "is_dynamic_store", "is_assign_call",
    "first_str_name", "targets_from", "targets_out", "expr_out", "exprs_from",
    "stmts_out", "stmts_from", "stmt_out", "may_write_expr", "may_write_exprs",
    "target_has_plain_from", "target_has_plain", "may_write_stmt",
    "may_write_stmts",
]
PROOF_FUNCS = [
    "seq_add_contains", "compose_ok_iff", "compose_refuse_sticks",
    "compose_contains", "targets_from_sound", "targets_from_plain_only",
    "targets_accept_plain_only", "nonplain_assign_refuses",
    "dynamic_store_refuses", "for_records_loop_var",
    "exprs_from_sound", "expr_out_sound", "stmts_from_sound", "stmt_out_sound",
    "accepted_names_are_sources", "pins_accepted", "pins_refused",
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


def check_source(body: str, anchors: list) -> list:
    """Return problems for missing or reordered anchors; anchors are in order."""
    flat = flatten(body)
    missing = [
        f"{label}: source no longer has `{needle}`"
        for label, needle in anchors
        if flatten(needle) not in flat
    ]
    if missing:
        return missing
    problems = []
    last = -1
    for label, needle in anchors:
        pos = flat.find(flatten(needle), last + 1)
        if pos < 0:
            problems.append(
                f"order: `{label}` is missing or moved before an earlier branch"
            )
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Required proof fragments: model types, spec helpers, laws and pins."""
    return (
        [f"pub enum {name} {{" for name in SPEC_TYPES]
        + [f"pub open spec fn {name}(" for name in SPEC_FUNCS]
        + [f"pub proof fn {name}(" for name in PROOF_FUNCS]
    )


def main() -> int:
    src = SRC.read_text()
    stmt_fn = extract_fn(src, "collect_scalar_writes")
    expr_fn = extract_fn(src, "collect_scalar_writes_expr")

    problems = check_source(stmt_fn, STMT_ANCHORS)
    problems += check_source(expr_fn, EXPR_ANCHORS)
    # The function must end with the per-statement refusal guard and final true.
    if not flatten(stmt_fn).rstrip().endswith("if !ok { return false; } } true }"):
        problems.append(
            "final return: collect_scalar_writes no longer ends with the "
            "`if !ok { return false; }` guard and final `true`"
        )

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print(
            "FAIL: collect_scalar_writes_spec.rs is out of sync with the real"
            " src/transforms/text_ops.rs::collect_scalar_writes /"
            " collect_scalar_writes_expr:"
        )
        for p in problems:
            print(" ", p)
        return 1

    print(
        "OK: collect_scalar_writes_spec.rs matches the real"
        " text_ops.rs::collect_scalar_writes and collect_scalar_writes_expr"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
