#!/usr/bin/env python3
"""Regeneration guard for try_lower_grep_cond_spec.rs.

The proof `try_lower_grep_cond_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_grep_cond` together with
`peel_to_cmd_arrow` and `with_status_zero`: which two-stage grep pipelines in
condition position lower to `StringContains`, which refuse, how wrappers are
peeled, and how the status-zero wrapper is built.

This script re-extracts all three functions from the SOURCE and checks that
the shapes, guards and order the proof relies on are still present:

  * `peel_to_cmd_arrow`: Arrow single-expression handling, the
    redirect/Capture recursion, the returned Arrow, the Capture arm, the
    redirect first-argument arm, and the final refusal;
  * `try_lower_grep_cond`: peel both stages, match both as Arrow, extract
    stage-1 text, require stage-2 single `exec`/`builtin` call with
    `[Str(name), Array(args)]`, require name `"grep"`, and return
    `try_lower_grep(text, ga)`;
  * `with_status_zero`: the `Block([s, SetChildError(Int(0))])` construction.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_grep_cond_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_grep_cond_spec.rs"

# peel_to_cmd_arrow anchors, in source order.
PEEL_ANCHORS = [
    ("peel match", "match s {"),
    ("peel arrow arm", "IrExpr::Arrow(b) => {"),
    ("peel arrow single stmt", "if b.len() == 1 {"),
    ("peel arrow expr stmt", "if let IrStmt::Expr(e) = &b[0] {"),
    ("peel redirect predicate",
     'if matches!(e, IrExpr::Call { func, .. } if func == "redirect")'),
    ("peel capture predicate", "|| matches!(e, IrExpr::Capture { .. })"),
    ("peel arrow recurse", "return peel_to_cmd_arrow(e);"),
    ("peel arrow return", "return Some(s);"),
    ("peel capture arm", "IrExpr::Capture { expr, .. } => peel_to_cmd_arrow(expr),"),
    ("peel redirect arm",
     'IrExpr::Call { func, args } if func == "redirect" => {'),
    ("peel redirect first arg", "args.first().and_then(|a| peel_to_cmd_arrow(a))"),
    ("peel refusal", "_ => None,"),
]

PEEL_ORDER = [label for label, _ in PEEL_ANCHORS]

# try_lower_grep_cond anchors, in source order.
COND_ANCHORS = [
    ("peel stage1", "let s1 = peel_to_cmd_arrow(stage1)?;"),
    ("peel stage2", "let s2 = peel_to_cmd_arrow(stage2)?;"),
    ("stage1 arrow body",
     "let b1 = match s1 { IrExpr::Arrow(b) => b.as_slice(), _ => return None };"),
    ("stage2 arrow body",
     "let b2 = match s2 { IrExpr::Arrow(b) => b.as_slice(), _ => return None };"),
    ("stage1 text extraction",
     "let TextSource { text, .. } = extract_text_from_stage(b1)?;"),
    ("stage2 single expr",
     "let [IrStmt::Expr(IrExpr::Call { func, args })] = b2 else { return None };"),
    ("stage2 shell call", 'if !(func == "exec" || func == "builtin") { return None; }'),
    ("stage2 argv shape",
     "let [IrExpr::Str(n, _), IrExpr::Array(ga)] = args.as_slice() else { return None };"),
    ("stage2 grep name", 'if n != "grep" { return None; }'),
    ("grep lowering call", "try_lower_grep(text, ga)"),
]

COND_ORDER = [label for label, _ in COND_ANCHORS]

# with_status_zero anchors.
STATUS_ANCHORS = [
    ("with_status_zero body",
     "IrStmt::Block(vec![s, IrStmt::SetChildError(IrExpr::Int(0))])"),
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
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


def check_source(body: str, anchors: list, order: list) -> list:
    """Return a list of problems; empty means the anchors are all present."""
    flat = flatten(body)
    problems = []
    for label, needle in anchors:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: flatten(needle) for label, needle in anchors}
    last = -1
    for label in order:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


SPEC_FRAGMENTS = [
    "pub struct Body {",
    "pub enum W {",
    "pub enum GrepCondResult {",
    "pub enum Stmt {",
    "pub open spec fn peel_spec(",
    "pub open spec fn try_lower_grep_cond_spec(",
    "pub open spec fn with_status_zero_spec(",
    "pub proof fn peel_arrow_plain_returns_body(",
    "pub proof fn peel_requires_nonempty(",
    "pub proof fn accepted_iff(",
    "pub proof fn accepted_shape(",
    "pub proof fn accepted_all_guards_pins(",
    "pub proof fn refusal_pins(",
    "pub proof fn with_status_zero_shape(",
    "pub proof fn with_status_zero_pins(",
]


def main() -> int:
    src = SRC.read_text()
    peel = extract_fn(src, "peel_to_cmd_arrow")
    cond = extract_fn(src, "try_lower_grep_cond")
    status = extract_fn(src, "with_status_zero")

    problems = check_source(peel, PEEL_ANCHORS, PEEL_ORDER)
    problems += check_source(cond, COND_ANCHORS, COND_ORDER)
    for label, needle in STATUS_ANCHORS:
        if flatten(needle) not in flatten(status):
            problems.append(f"{label}: source no longer has `{needle}`")
    if not cond.rstrip().endswith("try_lower_grep(text, ga)\n}"):
        problems.append("final call: try_lower_grep_cond no longer ends with try_lower_grep(text, ga)")

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_grep_cond_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_grep_cond /"
              " peel_to_cmd_arrow / with_status_zero:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_grep_cond_spec.rs matches the real"
          " text_ops.rs::try_lower_grep_cond, peel_to_cmd_arrow and"
          " with_status_zero")
    return 0


if __name__ == "__main__":
    sys.exit(main())
