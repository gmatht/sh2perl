#!/usr/bin/env python3
"""Regeneration guard for normalize_frontend_constructs_spec.rs.

The proof `normalize_frontend_constructs_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs` helpers nested inside
`normalize_frontend_constructs`:

  * `normalize_read`: `exec`/`builtin` call `[Str("read"), Array([Str(v)])]`
    with a non-dash word becomes a ReadLine assignment; everything else
    refuses.
  * `cond_let`: `exec`/`builtin` call `[Str("let"), Array([Str(text)])]`
    in condition position is accepted only when `let_cond_from_text` accepts.
  * `wrap_unquoted_vars`: in an `exec`/`builtin` statement call, a bare
    `getVar` element of the argument array at position 1 becomes
    `split(getVar)`; the changed flag is true iff at least one was wrapped.

This script re-extracts the three nested functions plus the outer walker from
the SOURCE and checks that the shapes, guards and order the proof relies on
are still present. It also checks that the proof still contains every spec
and law fragment.

Usage: python3 gen_normalize_frontend_constructs_spec.py
       (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "normalize_frontend_constructs_spec.rs"

# normalize_read anchors, in source order.
READ_ANCHORS = [
    ("read stmt call", "if let IrStmt::Expr(IrExpr::Call { func, args }) = s {"),
    ("read shell func", 'if func == "exec" || func == "builtin" {'),
    ("read argv shape",
     "if let [IrExpr::Str(n, _), IrExpr::Array(wa)] = args.as_slice() {"),
    ("read name", 'if n == "read"'),
    ("read single word", "&& wa.len() == 1"),
    ("read non-dash Str word",
     "&& matches!(&wa[0], IrExpr::Str(v, _) if !v.starts_with('-'))"),
    ("read assignment target",
     "targets: vec![AssignTarget { var, sigil: None, indices: vec![] }],"),
    ("read expr", "expr: IrExpr::Ext(Box::new(ReadLine {})),"),
    ("read return true", "return true;"),
    ("read refusal", "false"),
]
# cond_let anchors, in source order.
COND_ANCHORS = [
    ("cond cond call", "if let IrExpr::Call { func, args } = cond {"),
    ("cond shell func", 'if func == "exec" || func == "builtin" {'),
    ("cond argv shape",
     "if let [IrExpr::Str(n, _), IrExpr::Array(wa)] = args.as_slice() {"),
    ("cond let name", 'if n == "let" {'),
    ("cond single word", "if let [IrExpr::Str(tx, _)] = wa.as_slice() {"),
    ("cond parser call", "if let Some(repl) = let_cond_from_text(tx) {"),
    ("cond replace", "*cond = repl;"),
    ("cond return true", "return true;"),
]
# wrap_unquoted_vars anchors, in source order.
WRAP_ANCHORS = [
    ("wrap changed flag", "let mut changed = false;"),
    ("wrap shell func", 'if func == "exec" || func == "builtin" {'),
    ("wrap arg array at 1",
     "if let Some(IrExpr::Array(items)) = args.get_mut(1) {"),
    ("wrap loop", "for it in items.iter_mut() {"),
    ("wrap call pattern", "if let IrExpr::Call { func: f, .. } = it {"),
    ("wrap getVar name", 'if f == "getVar" {'),
    ("wrap replacement call", "*it = IrExpr::Call {"),
    ("wrap split name", 'func: "split".to_string(),'),
    ("wrap split args", "args: vec![it.clone()],"),
    ("wrap set changed", "changed = true;"),
]
# normalize_frontend_constructs walker anchors, in source order.
WALK_ANCHORS = [
    ("walk read first", "if normalize_read(&mut s[i]) {"),
    ("walk read continue", "i += 1;"),
    ("walk wrap", "wrap_unquoted_vars(&mut s[i]);"),
    ("walk match", "match &mut s[i] {"),
    ("walk if arm", "IrStmt::If { cond, then, elsifs, else_, .. } => {"),
    ("walk if cond_let", "cond_let(cond);"),
    ("walk while arm", "IrStmt::While { cond, body, .. } | IrStmt::DoWhile { body, cond, .. } => {"),
    ("walk block arm", "IrStmt::Block(b) | IrStmt::Subshell(b) => walk(b),"),
    ("walk function arm", "IrStmt::Function { body, .. } => walk(body),"),
]


def extract_fn(src: str, name: str, prefix: str = "fn ") -> str:
    """Return the text of `<prefix><name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"{prefix}{name}(")
    # Find the opening brace after the signature's closing paren.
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


def check_source(body: str, anchors: list, fname: str) -> list:
    """Return a list of problems; empty means every anchor is present in order."""
    flat = flatten(body)
    last = -1
    for label, needle in anchors:
        pos = flat.find(flatten(needle), last + 1)
        if pos < 0:
            return [f"{fname}/{label}: missing or out of order: `{needle}`"]
        last = pos
    return []


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Arg {",
        "pub enum Expr {",
        "pub enum Stmt {",
        "pub open spec fn is_shell_func(",
        "pub open spec fn is_read_name(",
        "pub open spec fn is_let_name(",
        "pub open spec fn starts_with_dash(",
        "pub open spec fn normalize_read_spec(",
        "pub open spec fn cond_let_spec(",
        "pub open spec fn wrap_item(",
        "pub open spec fn wrap_items(",
        "pub open spec fn has_get_var(",
        "pub open spec fn wrap_args_changed_cond(",
        "pub open spec fn wrap_args(",
        "pub open spec fn wrap_unquoted_vars_spec(",
        "pub open spec fn read_shape_ok(",
        "pub proof fn read_accepted_iff(",
        "pub open spec fn cond_let_shape_ok(",
        "pub proof fn cond_let_accepted_iff(",
        "pub proof fn cond_let_parser_refusal_blocks(",
        "pub proof fn wrap_item_not_get_var(",
        "pub proof fn wrap_item_idempotent(",
        "pub proof fn wrap_items_len(",
        "pub proof fn wrap_items_index(",
        "pub proof fn wrap_items_no_get_var(",
        "pub proof fn wrap_items_idempotent(",
        "pub proof fn wrap_args_len(",
        "pub proof fn wrap_args_changed_iff(",
        "pub proof fn wrap_args_head_unchanged(",
        "pub proof fn wrap_call_with_array(",
        "pub proof fn wrap_args_twice_no_change(",
        "pub proof fn wrap_unquoted_vars_non_shell_unchanged(",
        "pub proof fn wrap_unquoted_vars_non_call_unchanged(",
        "pub proof fn wrap_unquoted_vars_changed_iff(",
        "pub open spec fn read_stmt(",
        "pub proof fn read_pins(",
        "pub open spec fn cond_call(",
        "pub proof fn cond_let_pins(",
        "pub open spec fn wrap_call(",
        "pub proof fn wrap_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    outer = extract_fn(src, "normalize_frontend_constructs", "pub fn ")
    read = extract_fn(src, "normalize_read", "    fn ")
    cond = extract_fn(src, "cond_let", "    fn ")
    wrap = extract_fn(src, "wrap_unquoted_vars", "    fn ")

    problems = check_source(outer, WALK_ANCHORS, "walk")
    problems += check_source(read, READ_ANCHORS, "normalize_read")
    problems += check_source(cond, COND_ANCHORS, "cond_let")
    problems += check_source(wrap, WRAP_ANCHORS, "wrap_unquoted_vars")

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: normalize_frontend_constructs_spec.rs is out of sync with"
              " the real src/transforms/text_ops.rs helpers:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: normalize_frontend_constructs_spec.rs matches the real"
          " text_ops.rs normalize_read, cond_let and wrap_unquoted_vars")
    return 0


if __name__ == "__main__":
    sys.exit(main())
