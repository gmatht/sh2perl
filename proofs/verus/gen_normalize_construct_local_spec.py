#!/usr/bin/env python3
"""Regeneration guard for normalize_construct_local_spec.rs.

The proof `normalize_construct_local_spec.rs` specifies ONLY the
`if cmd == "local" { ... }` arm of the REAL
`sh2perl/src/transforms/text_ops.rs::try_normalize_construct_stmt`.

This script re-extracts `try_normalize_construct_stmt` from the SOURCE and
checks that the shapes, guards and order the proof relies on are still
present in the local arm, in source order:

  * the positional form: `Str(s)` ending in '=' with a following word,
    name = s without the last char, non-empty ASCII-alphanumeric/`_` name
    or `return None`, `skip_next = true`, value = the next word;
  * the plain `Str` arm: `split_once('=')` into `(name, Str(value))`, or
    bare name with no value;
  * the `Interpolate(parts)` arm: first literal with '=' names the
    variable; its suffix plus all following parts are the value; a
    dynamic part before any '=' or a literal without '=' is ambiguous
    (`failed_words`); no parts or an invalid name refuses (`return None`);
    value construction for 0 / 1 / many rest pieces (left-associative
    `BinOpKind::Concat`);
  * the complex-word fallback (`"\\u{0}FAILED"` sentinel), the assignment
    emission, `skip_next` advance, and the final Block: assignments only,
    or assignments followed by the residual `exec("local", [Array(failed)])`;
  * the next arm (`if cmd == "read"`) still follows the local arm.

If any anchor moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_normalize_construct_local_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "normalize_construct_local_spec.rs"

# Anchors for the local arm, in source order. Raw strings keep `\u{0}` literal.
ANCHORS = [
    ("local arm", 'if cmd == "local" {'),
    ("stmts vec", "let mut stmts: Vec<IrStmt> = Vec::new();"),
    ("failed vec", "let mut failed_words: Vec<IrExpr> = Vec::new();"),
    ("word index", "let mut wi = 0usize;"),
    ("loop", "while wi < cmd_args.len() {"),
    ("skip init", "let mut skip_next = false;"),
    ("tuple destructure",
     "let (name, value): (String, Option<IrExpr>) = match &cmd_args[wi] {"),
    ("positional guard",
     "IrExpr::Str(s, _) if s.ends_with('=') && wi + 1 < cmd_args.len() => {"),
    ("positional name", "let n = s[..s.len() - 1].to_string();"),
    ("positional valid check",
     "if n.is_empty() || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')"),
    ("positional refuse", "return None;"),
    ("positional skip", "skip_next = true;"),
    ("positional value", "(n, Some(cmd_args[wi + 1].clone()))"),
    ("plain str arm", "IrExpr::Str(s, _) => {"),
    ("split once", "match s.split_once('=') {"),
    ("split some", "Some((n, v)) => ("),
    ("split value", "Some(IrExpr::Str(v.to_string(), StrStyle::DoubleQuoted)),"),
    ("split none", "None => (s.clone(), None),"),
    ("interp arm", "IrExpr::Interpolate(parts) => {"),
    ("interp name", "let mut name: Option<String> = None;"),
    ("interp rest", "let mut rest: Vec<InterpPart> = Vec::new();"),
    ("interp ambiguous init", "let mut ambiguous = false;"),
    ("interp parts loop", "for p in parts.iter() {"),
    ("interp break", "if ambiguous { break; }"),
    ("interp rest branch", "if name.is_some() {"),
    ("interp rest push", "rest.push(p.clone());"),
    ("interp lit arm", "if let InterpPart::Lit(s) = p {"),
    ("interp find eq", "match s.find('=') {"),
    ("interp eq some", "Some(eq) => {"),
    ("interp name set", "name = Some(s[..eq].to_string());"),
    ("interp suffix guard", "if eq + 1 < s.len() {"),
    ("interp suffix push", "rest.push(InterpPart::Lit(s[eq + 1..].to_string()));"),
    ("interp lit none", "None => { ambiguous = true; }"),
    ("interp expr ambiguous", "} else { ambiguous = true; }"),
    ("interp fail check", "if ambiguous {"),
    ("interp fail push", "failed_words.push(cmd_args[wi].clone());"),
    ("interp fail advance", "wi += 1; continue;"),
    ("interp match name", "match name {"),
    ("interp valid name",
     "Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>"),
    ("interp rest zero", "0 => None,"),
    ("interp rest one", "1 => match &rest[0] {"),
    ("interp rest one lit",
     "InterpPart::Lit(s) => Some(IrExpr::Str( s.clone(), StrStyle::DoubleQuoted, )),"),
    ("interp rest one expr", "InterpPart::Expr(x) => Some(x.as_ref().clone()),"),
    ("interp rest many", "let mut it = rest.into_iter();"),
    ("interp many first", "let first = it.next().unwrap();"),
    ("interp many acc", "let mut acc = match first {"),
    ("interp many loop", "for part in it {"),
    ("interp many concat", "acc = IrExpr::BinOp {"),
    ("interp concat op", "op: crate::ir::BinOpKind::Concat,"),
    ("interp many some", "Some(acc)"),
    ("interp value emit", "(n, Some(value.unwrap_or_else(|| {"),
    ("interp invalid name", "_ => return None,"),
    ("complex word fallback", r'_ => ("\u{0}FAILED".to_string(), None),'),
    ("sentinel check", r'if name == "\u{0}FAILED" {'),
    ("sentinel push", "failed_words.push(cmd_args[wi].clone());"),
    ("sentinel advance", "wi += 1; continue;"),
    ("assign push", "stmts.push(IrStmt::Assign {"),
    ("assign var", "var: name,"),
    ("assign value", "expr: value.unwrap_or_else(|| {"),
    ("assign empty", "IrExpr::Str(String::new(), StrStyle::DoubleQuoted)"),
    ("skip advance", "if skip_next { wi += 1; }"),
    ("word advance", "wi += 1;"),
    ("failed empty check", "if failed_words.is_empty() {"),
    ("first block return", "return Some(IrStmt::Block(stmts));"),
    ("residual push", "stmts.push(IrStmt::Expr(IrExpr::Call {"),
    ("residual func", 'func: "exec".to_string(),'),
    ("residual args", "args: vec!["),
    ("residual local", 'IrExpr::Str("local".to_string(), StrStyle::DoubleQuoted),'),
    ("residual failed", "IrExpr::Array(failed_words),"),
    ("final block return", "return Some(IrStmt::Block(stmts));"),
    ("next arm read", 'if cmd == "read" {'),
]

SPEC_FRAGMENTS = [
    "pub enum Part {",
    "pub enum Word {",
    "pub enum Piece {",
    "pub enum Val {",
    "pub enum Stmt {",
    "pub enum WordRes {",
    "pub enum LoopOut {",
    "pub enum InterpParse {",
    "pub open spec fn is_ascii_alphanumeric(",
    "pub open spec fn is_name_char(",
    "pub open spec fn valid_name(",
    "pub open spec fn ends_eq(",
    "pub open spec fn find_eq(",
    "pub open spec fn piece_of(",
    "pub open spec fn pieces_of(",
    "pub open spec fn value_of_pieces(",
    "pub open spec fn parse_interp(",
    "pub open spec fn parse_word(",
    "pub open spec fn normalize_words(",
    "pub open spec fn local_result(",
    "pub open spec fn all_assigns(",
    "pub open spec fn is_assign_stmt(",
    "pub open spec fn is_residual_stmt(",
    "pub open spec fn has_residual_tail(",
    "pub open spec fn well_formed_block(",
    "pub proof fn find_eq_some_first(",
    "pub proof fn find_eq_none_no_eq(",
    "pub proof fn valid_name_nonempty(",
    "pub proof fn valid_name_chars(",
    "pub proof fn pieces_of_len(",
    "pub proof fn all_assigns_prepend(",
    "pub proof fn normalize_words_assigns(",
    "pub proof fn local_result_well_formed(",
    "pub proof fn residual_rule(",
    "pub proof fn empty_commands(",
    "pub proof fn skip_consumes_word(",
    "pub proof fn find_eq_pins(",
    "pub proof fn parse_word_pins_pos(",
    "pub proof fn parse_word_pins_kv(",
    "pub proof fn parse_word_pins_bare(",
    "pub proof fn parse_word_pins_last_eq(",
    "pub proof fn parse_word_pins_interp(",
    "pub proof fn parse_word_pins_no_val(",
    "pub proof fn parse_word_pins_dyn_val(",
    "pub proof fn parse_word_pins_ambiguous(",
    "pub proof fn parse_word_pins_invalid_positional(",
    "pub proof fn parse_word_pins_empty_interp(",
    "pub proof fn parse_word_pins_invalid_interp(",
    "pub proof fn local_result_pin_positional(",
    "pub proof fn local_result_pin_order(",
    "pub proof fn local_result_pin_interp(",
    "pub proof fn local_result_pin_bare(",
    "pub proof fn local_result_pin_empty(",
    "pub proof fn residual_pin_mixed(",
    "pub proof fn residual_pin_complex(",
    "pub proof fn residual_pin_two_failed(",
    "pub proof fn residual_pin_complex_two_failed(",
    "pub proof fn refusal_pin_invalid_positional(",
    "pub proof fn refusal_pin_empty_interp(",
    "pub proof fn refusal_pin_invalid_interp(",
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
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in anchors:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(
                f"local/{label}: source no longer has `{needle}`"
            )
    if problems:
        return problems
    last = -1
    for label, _ in anchors:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(
                f"local/order: `{label}` is missing or moved before an earlier arm"
            )
            break
        last = pos
    return problems


def main() -> int:
    src = SRC.read_text()
    func = extract_fn(src, "try_normalize_construct_stmt")
    problems = check_source(func, ANCHORS)
    if "if cmd == \"local\"" not in func:
        problems.append("local arm: `if cmd == \"local\"` is gone")

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: normalize_construct_local_spec.rs is out of sync with the"
              " real src/transforms/text_ops.rs::try_normalize_construct_stmt"
              " local arm:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: normalize_construct_local_spec.rs matches the real"
          " text_ops.rs::try_normalize_construct_stmt local arm")
    return 0


if __name__ == "__main__":
    sys.exit(main())
