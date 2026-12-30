#!/usr/bin/env python3
"""Regeneration guard for try_lower_command_spec.rs.

The proof `try_lower_command_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_command`, `path_operand`, and
`arg_to_expr`.

This script re-extracts the three functions from the SOURCE and checks that
the shapes, guards and order the proof relies on are still present:

  * `try_lower_command`:
      - the `basename` arm building `PathName { which: "basename" }`,
      - the `dirname` arm building `PathName { which: "dirname" }`,
      - the fallback normalizing through `literal_text`: `Some` becomes
        `(Str(s, DoubleQuoted), true)`, `None` becomes `(text, false)`,
      - then `lower_text_cmd(TextSource { text, trailing_newline: true,
        is_literal }, cmd_name, cmd_args, true)`.
  * `path_operand`:
      - arity guard `cmd_args.len() != 1` returning `None`,
      - `cmd_args.first()?`,
      - dash-leading `Str` refusal,
      - every other expression accepted as `Some(a)`.
  * `arg_to_expr`:
      - `Str` -> fresh `Str(s, DoubleQuoted)`,
      - single-part `Interpolate` with `Lit` -> fresh literal,
      - single-part non-Lit -> `Some(arg.clone())`,
      - `Var` and `getVar`/`param` calls pass through,
      - final `_ => None`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_command_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_command_spec.rs"

CMD_ANCHORS = [
    ("basename arm", '"basename" => Some(IrExpr::Ext(Box::new(PathName {'),
    ("basename which", 'which: "basename".to_string(),'),
    ("dirname arm", '"dirname" => Some(IrExpr::Ext(Box::new(PathName {'),
    ("dirname which", 'which: "dirname".to_string(),'),
    ("fallback arm", "_ => {"),
    ("literal_text match", "let (text, is_literal) = match literal_text(&text) {"),
    ("literal some", "Some(s) => (IrExpr::Str(s, StrStyle::DoubleQuoted), true),"),
    ("literal none", "None => (text, false),"),
    ("lower call", "lower_text_cmd("),
    ("lower source", "TextSource { text, trailing_newline: true, is_literal },"),
]
PATH_ANCHORS = [
    ("arity guard", "if cmd_args.len() != 1 {"),
    ("arity refusal", "return None;"),
    ("first operand", "match cmd_args.first()? {"),
    ("dash guard", "IrExpr::Str(s, _) if s.starts_with('-') => None,"),
    ("accept other", "a => Some(a),"),
]
ARG_ANCHORS = [
    ("str arm", "IrExpr::Str(s, _) => Some(IrExpr::Str(s.clone(), StrStyle::DoubleQuoted)),"),
    ("interp guard", "IrExpr::Interpolate(parts) if parts.len() == 1 => {"),
    ("interp lit", "InterpPart::Lit(s) => Some(IrExpr::Str(s.clone(), StrStyle::DoubleQuoted)),"),
    ("interp pass", "_ => Some(arg.clone()),"),
    ("var arm", "IrExpr::Var(..) => Some(arg.clone()),"),
    ("read calls",
     'IrExpr::Call { func, .. } if func == "getVar" || func == "param" => Some(arg.clone()),'),
    ("refusal", "_ => None,"),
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


def check_source(body: str, anchors: list, fname: str) -> list:
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in anchors:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"{fname}/{label}: source no longer has `{needle}`")
    if problems:
        return problems
    last = -1
    for label, _ in anchors:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"{fname}/order: `{label}` is moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Expr",
        "pub enum ArgOut",
        "pub enum CmdOut",
        "pub open spec fn starts_with_dash(",
        "pub open spec fn literal_text_spec(",
        "pub open spec fn path_operand_spec(",
        "pub open spec fn arg_to_expr_spec(",
        "pub open spec fn is_basename(",
        "pub open spec fn is_dirname(",
        "pub open spec fn try_lower_command_spec(",
        "pub proof fn basename_always(",
        "pub proof fn dirname_always(",
        "pub proof fn other_accepts_iff_lower(",
        "pub proof fn accepted_iff(",
        "pub proof fn basename_dirname_distinct(",
        "pub proof fn path_operand_accepted_iff(",
        "pub proof fn arg_accepted_iff(",
        "pub proof fn literal_text_pins(",
        "pub proof fn command_pins(",
        "pub proof fn path_operand_pins(",
        "pub proof fn arg_to_expr_pins(",
        "pub proof fn arg_to_expr_refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    cmd = extract_fn(src, "try_lower_command")
    path = extract_fn(src, "path_operand")
    arg = extract_fn(src, "arg_to_expr")
    problems = check_source(cmd, CMD_ANCHORS, "try_lower_command")
    problems += check_source(path, PATH_ANCHORS, "path_operand")
    problems += check_source(arg, ARG_ANCHORS, "arg_to_expr")

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_command_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_command / path_operand /"
              " arg_to_expr:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_command_spec.rs matches the real"
          " text_ops.rs::try_lower_command / path_operand / arg_to_expr")
    return 0


if __name__ == "__main__":
    sys.exit(main())
