#!/usr/bin/env python3
"""Regeneration guard for normalize_construct_declare_spec.rs.

The proof `normalize_construct_declare_spec.rs` specifies the REAL head of
`sh2perl/src/transforms/text_ops.rs::try_normalize_construct_stmt`:

  * the Rust-target gate (`target == "rs" | "rust"`):
      - `Declare { local: true, .. }` returns None;
      - `Expr(Call { func: "exec" | "builtin", args })` whose first argument
        is `Str("local" | "declare" | "typeset")` returns None;
      - every other target or shape does not stop at the gate;
  * the `Declare { local: true }` arm: one `Assign` per declaration variable
    in order, target = `v.name` with no sigil/indices, value = `init` if
    present else `Str("")`, returned as `Block(stmts)`.

This script re-extracts `try_normalize_construct_stmt` from the SOURCE and
checks that the shapes, guards and order the proof relies on are still
present:

  * the Rust target match, the local-Declare refusal, the exec/builtin call
    shape, the first-argument `Str` destructure and the three-keyword match;
  * the `Declare { local: true }` arm, the `for v in vars` loop, the
    `init.clone().unwrap_or_else(|| Str(""))` default, the `Assign` push
    with a plain `v.name` target, and the final `Some(Block(stmts))`;
  * the gate block comes BEFORE the declaration lowering arm (order check).

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_normalize_construct_declare_spec.py
       (exit 0 = in sync, 1 = drifted)
"""

import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "normalize_construct_declare_spec.rs"

# try_normalize_construct_stmt head anchors, in source order.
ANCHORS = [
    ("rust target match",
     'if matches!(crate::transforms::target().as_deref(), Some("rs") | Some("rust")) {'),
    ("rust declare refusal",
     "if matches!(stmt, IrStmt::Declare { local: true, .. }) { return None; }"),
    ("exec call shape",
     "if let IrStmt::Expr(IrExpr::Call { func, args }) = stmt {"),
    ("exec/builtin func match",
     'if matches!(func.as_str(), "exec" | "builtin") {'),
    ("first arg str",
     "if let Some(IrExpr::Str(n, _)) = args.first() {"),
    ("decl keyword match",
     'if matches!(n.as_str(), "local" | "declare" | "typeset") { return None; }'),
    ("declare arm",
     "if let IrStmt::Declare { vars, init, local: true } = stmt {"),
    ("vars loop", "for v in vars {"),
    ("init clone", "let expr = init.clone()"),
    ("empty string default",
     '.unwrap_or_else(|| IrExpr::Str(String::new(), StrStyle::DoubleQuoted));'),
    ("assign push", "stmts.push(IrStmt::Assign {"),
    ("plain name target",
     "targets: vec![AssignTarget { var: v.name.clone(), sigil: None, indices: vec![] }],"),
    ("block return", "return Some(IrStmt::Block(stmts));"),
]

SPEC_FRAGMENTS = [
    "pub enum Target {",
    "pub enum Arg {",
    "pub enum Expr {",
    "pub enum Stmt {",
    "pub struct Assign {",
    "pub enum Out {",
    "pub open spec fn is_rs_like(",
    "pub open spec fn is_shell_call(",
    "pub open spec fn is_decl_keyword(",
    "pub open spec fn first_arg_is_decl_keyword(",
    "pub open spec fn is_rs_forbidden_call(",
    "pub open spec fn gate_refuses(",
    "pub open spec fn init_or_default(",
    "pub open spec fn declare_assigns(",
    "pub open spec fn try_normalize_construct_stmt_head(",
    "pub proof fn refuses_iff_gate(",
    "pub proof fn rs_target_refuses_local_declare(",
    "pub proof fn non_rs_lowers_local_declare(",
    "pub proof fn rs_target_refuses_decl_call(",
    "pub proof fn non_rs_decl_call_falls_through(",
    "pub proof fn non_shell_call_falls_through(",
    "pub proof fn non_keyword_call_falls_through(",
    "pub proof fn other_stmt_falls_through(",
    "pub proof fn declare_assigns_len(",
    "pub proof fn declare_assigns_var(",
    "pub proof fn declare_assigns_expr(",
    "pub proof fn empty_declare_is_empty_block(",
    "pub proof fn gate_pins(",
    "pub proof fn declare_pins(",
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
    body = extract_fn(src, "try_normalize_construct_stmt")
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in ANCHORS:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(
                f"{label}: source no longer has `{needle}`")
    if not problems:
        last = -1
        for label, _ in ANCHORS:
            pos = flat.find(by_label[label], last + 1)
            if pos < 0:
                problems.append(
                    f"order: `{label}` is missing or moved before an earlier branch")
                break
            last = pos
    # The declaration lowering arm must still be the first arm after the
    # Rust gate, and the gate must still precede it.
    gate_pos = flat.find(by_label["rust target match"])
    decl_pos = flat.find(by_label["declare arm"])
    if gate_pos >= 0 and decl_pos >= 0 and not (gate_pos < decl_pos):
        problems.append(
            "order: the Rust gate no longer precedes the Declare lowering arm")

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: normalize_construct_declare_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_normalize_construct_stmt gate/Declare arm:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: normalize_construct_declare_spec.rs matches the real"
          " text_ops.rs::try_normalize_construct_stmt gate and Declare arm")
    return 0


if __name__ == "__main__":
    sys.exit(main())
