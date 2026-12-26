#!/usr/bin/env python3
"""Regeneration guard for try_lower_yes_head_spec.rs.

The proof specifies the REAL `sh2perl/src/transforms/text_ops.rs::
try_lower_yes_head` and `head_count`: `yes X | head ARGS` lowers to
`RepeatStr("X\\n", K)` only for the accepted stage shape, a literal or
single-literal-interpolate `yes` argument, a parsed `head` count, and the
`RepeatStr` offer gate. It pins the known quirks (`-c` as line count,
negative counts accepted, `-1x` skipped, non-literal head args dropped).

This script re-extracts both source functions and checks the shapes, order,
and required proof fragments.

Usage: python3 gen_try_lower_yes_head_spec.py   (exit 0 = in sync)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_yes_head_spec.rs"

YES_HEAD_ANCHORS = [
    ("stage destructure", "let [IrStmt::Expr(IrExpr::Call { func, args })] = stage1 else { return None };"),
    ("func exec builtin", 'if !(func == "exec" || func == "builtin") { return None; }'),
    ("args destructure", 'let [IrExpr::Str(cmd, _), IrExpr::Array(yes_args)] = args.as_slice() else { return None };'),
    ("cmd yes", 'if cmd != "yes" { return None; }'),
    ("first arg match", "let text = match yes_args.first() {"),
    ("Str arm", "Some(IrExpr::Str(s, _)) => s.clone(),"),
    ("Interpolate single arm", "Some(IrExpr::Interpolate(p)) if p.len() == 1 => {"),
    ("Lit arm", "if let InterpPart::Lit(s) = &p[0] { s.clone() } else { return None }"),
    ("head count call", "let k = head_count(head_args)?;"),
    ("RepeatStr ext", "Some(IrExpr::Ext(Box::new(RepeatStr {"),
    ("newline format", 'text: IrExpr::Str(format!("{}\\n", text), StrStyle::DoubleQuoted),'),
    ("RepeatStr offered", '.filter(|_| offered("RepeatStr"))'),
]

HEAD_COUNT_ANCHORS = [
    ("literal filter", "let strs: Vec<&str> = head_args.iter().filter_map(|a| match a {"),
    ("Str only", "IrExpr::Str(s, _) => Some(s.as_str()),"),
    ("other none", "_ => None,"),
    ("scan loop", "while i < strs.len() {"),
    ("-n/-c", 'if strs[i] == "-n" || strs[i] == "-c" {'),
    ("next parse", "if let Some(c) = strs.get(i + 1) { return c.parse::<i64>().ok(); }"),
    ("attached", "} else if let Some(rest) = strs[i].strip_prefix('-') {"),
    ("digit test", "if rest.len() >= 1 && !rest.chars().all(|c| !c.is_ascii_digit()) {"),
    ("attached parse", "if let Ok(n) = rest.parse::<i64>() { return Some(n); }"),
    ("advance", "i += 1;"),
    ("final none", "None"),
]


def extract_fn(src: str, name: str) -> str:
    i = src.index(f"fn {name}(")
    # find the function body `{` after the signature paren
    p = src.index(")", i)
    b = src.index("{", p)
    depth = 0
    for j in range(b, len(src)):
        if src[j] == "{":
            depth += 1
        elif src[j] == "}":
            depth -= 1
            if depth == 0:
                return src[i:j + 1]
    raise SystemExit(f"could not brace-match {name}")


def norm(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check_anchors(body: str, anchors: list) -> list:
    flat = norm(body)
    problems = []
    for label, needle in anchors:
        if norm(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    last = -1
    for label, needle in anchors:
        pos = flat.find(norm(needle), last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    return [
        "pub open spec fn parse_i64(",
        "pub open spec fn lits_of(",
        "pub open spec fn strip_minus(",
        "pub open spec fn head_count_scan(",
        "pub open spec fn head_count_spec(",
        "pub open spec fn try_lower_yes_head_spec(",
        "pub proof fn accepted_requires_guards(",
        "pub proof fn accepted_requires_yes_arg(",
        "pub proof fn accepted_requires_head_count(",
        "pub proof fn accepted_shape(",
        "pub proof fn unoffered_refuses(",
        "pub proof fn bare_yes_refuses(",
        "pub proof fn extra_yes_args_ignored(",
        "pub proof fn non_literal_yes_arg_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn quirk_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    problems = []
    problems += [f"try_lower_yes_head: {p}" for p in check_anchors(extract_fn(src, "try_lower_yes_head"), YES_HEAD_ANCHORS)]
    problems += [f"head_count: {p}" for p in check_anchors(extract_fn(src, "head_count"), HEAD_COUNT_ANCHORS)]
    if problems:
        print("FAIL: try_lower_yes_head_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_yes_head_spec.rs is out of sync with the real"
              " text_ops.rs::try_lower_yes_head/head_count.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_yes_head_spec.rs matches the real"
          " text_ops.rs::try_lower_yes_head and head_count")
    return 0


if __name__ == "__main__":
    sys.exit(main())
