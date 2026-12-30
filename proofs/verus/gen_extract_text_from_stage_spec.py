#!/usr/bin/env python3
"""Regeneration guard for extract_text_from_stage_spec.rs.

The proof `extract_text_from_stage_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::extract_text_from_stage`: which pipeline
stage statements are accepted as a `TextSource` and which refuse.

This script re-extracts the function from the SOURCE and checks that the
shapes, guards, and order the proof relies on are still present:

  * the `printf` arm first: single `Expr`, `const_printf_output`, suffix `\\n`
    stripping, and the returned `TextSource` with `is_literal: true`;
  * the `exec`/`builtin` + `[Str(name), Array(args)]` echo arm: leading flag
    scan (`-n`, `-E`, `-e`, other stops), `join_echo_args(rest)?`,
    `matches!(text, IrExpr::Str(..))`, and the `if escapes` decode branch
    (`literal_text` then `decode_echo_escapes`, literal text, `is_literal`
    true);
  * the `seq` arm returning `seq_text(echo_args)`;
  * the literal single-expression arm: `Str` and all-literal `Interpolate`
    accepted, other expressions refused;
  * the final `_ => None,`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_extract_text_from_stage_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "extract_text_from_stage_spec.rs"

# extract_text_from_stage anchors, in source order.
ANCHORS = [
    ("printf single expr", "if let [IrStmt::Expr(e)] = stmts {"),
    ("printf helper", "if let Some(raw) = crate::transforms::const_capture_fold::const_printf_output(e) {"),
    ("printf strip", "let (text, trailing_newline) = match raw.strip_suffix('\\n') {"),
    ("printf strip some", "Some(body) => (body.to_string(), true),"),
    ("printf strip none", "None => (raw, false),"),
    ("printf return", "return Some(TextSource {"),
    ("printf text literal", "text: IrExpr::Str(text, StrStyle::DoubleQuoted),"),
    ("printf literal flag", "is_literal: true,"),
    ("match stmts", "match stmts {"),
    ("shell arm", 'if func == "exec" || func == "builtin" =>'),
    ("argv shape", "if let [IrExpr::Str(name, _), IrExpr::Array(echo_args)] = args.as_slice() {"),
    ("echo name", 'if name == "echo" {'),
    ("flag loop", "while let Some(IrExpr::Str(flag, _)) = rest.first() {"),
    ("flag -n", '"-n" => { trailing_newline = false; rest = &rest[1..]; }'),
    ("flag -E", '"-E" => { escapes = false; rest = &rest[1..]; }'),
    ("flag -e", '"-e" => { escapes = true; rest = &rest[1..]; }'),
    ("flag stop", "_ => break,"),
    ("join call", "let mut text = join_echo_args(rest)?;"),
    ("is literal", "let mut is_literal = matches!(text, IrExpr::Str(..));"),
    ("escapes if", "if escapes {"),
    ("literal text", "let raw = literal_text(&text)?;"),
    ("decode echoes", "let decoded = decode_echo_escapes(&raw)?;"),
    ("decoded text", "text = IrExpr::Str(decoded, StrStyle::DoubleQuoted);"),
    ("decoded literal", "is_literal = true;"),
    ("echo return", "return Some(TextSource { text, trailing_newline, is_literal });"),
    ("seq name", 'if name == "seq" {'),
    ("seq return", "return seq_text(echo_args);"),
    ("outer none", "} } None }"),
    ("literal arm", "[IrStmt::Expr(e)] => match e {"),
    ("literal str", "IrExpr::Str(..) => Some(TextSource { text: e.clone(), trailing_newline: true, is_literal: true }),"),
    ("literal interp guard", "IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) => {"),
    ("literal interp", "Some(TextSource { text: e.clone(), trailing_newline: true, is_literal: true })"),
    ("literal other", "_ => None,"),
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
    for label, _ in ANCHORS:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    if not flat.endswith("_ => None, } }"):
        problems.append("final None: extract_text_from_stage no longer ends with a None arm")
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Arg {",
        "pub enum TextVal {",
        "pub struct TextSource {",
        "pub enum ExprKind {",
        "pub struct CallShape {",
        "pub enum Shape {",
        "pub enum JoinOut {",
        "pub open spec fn scan_from(",
        "pub open spec fn scan_flags(",
        "pub open spec fn echo_decision(",
        "pub open spec fn printf_decision(",
        "pub open spec fn extract_text_from_stage_spec(",
        "pub proof fn not_single_refuses(",
        "pub proof fn printf_arm_wins(",
        "pub proof fn echo_branch_matches(",
        "pub proof fn seq_branch_matches(",
        "pub proof fn other_call_refuses(",
        "pub proof fn literal_arm_matches(",
        "pub proof fn echo_accepted_guards(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "extract_text_from_stage")
    problems = check_source(body)

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: extract_text_from_stage_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::extract_text_from_stage:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: extract_text_from_stage_spec.rs matches the real"
          " text_ops.rs::extract_text_from_stage")
    return 0


if __name__ == "__main__":
    sys.exit(main())
