#!/usr/bin/env python3
"""Regeneration guard for normalize_construct_read_let_spec.rs.

The proof `normalize_construct_read_let_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_normalize_construct_stmt`, ONLY the
`read` and `let` command arms.

This script re-extracts `try_normalize_construct_stmt` from the SOURCE and
checks that the shapes, guards and order the proof relies on are still
present:

  * the argv extraction `(cmd, cmd_args)` and the literal-word flattening
    (`strs: Option<Vec<&str>>` over `Str` or a one-part Lit `Interpolate`);
  * the `read` arm: all words literal, exactly one word not starting with
    '-', producing `Assign { var = word, Expr(Ext(ReadLine)) }`; otherwise
    `return None`;
  * the `let` arm: all words literal; `w.find('=')` with `i > 0`, the name
    characters all ASCII alphanumeric or '_', the three suffix checks
    (`<`, `>`, `!`), splitting into `(name, rhs)`, stripping ONE leading '+'
    for `+=`, `parse_arith(rhs)?` for an assignment, otherwise
    `parse_arith(w).is_some()` -> skip or `return None`; finally
    `Some(IrStmt::Block(stmts))`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated. In particular, a
fix that makes the `let` suffix checks reachable, or changes the `read`
acceptance condition, fails here because the proof's key results
(`assignment_guard_ignores_suffix_checks`, `read_*`) would no longer match.

Usage: python3 gen_normalize_construct_read_let_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "normalize_construct_read_let_spec.rs"

ANCHORS = [
    ("function signature",
     "fn try_normalize_construct_stmt(stmt: &IrStmt) -> Option<IrStmt> {"),
    ("cmd extraction", "let (cmd, cmd_args) = match stmt {"),
    ("cmd destructure",
     "[IrExpr::Str(n, _), IrExpr::Array(a)] => (n.as_str(), a.as_slice()),"),
    ("strs flattening",
     "let strs: Option<Vec<&str>> = cmd_args.iter().map(|a| match a {"),
    ("str word arm", "IrExpr::Str(s, _) => Some(s.as_str()),"),
    ("interp flattening",
     "IrExpr::Interpolate(p) if p.len() == 1 => match &p[0] { "
     "InterpPart::Lit(s) => Some(s.as_str()), _ => None, }, _ => None, }).collect();"),
    ("local arm", 'if cmd == "local" {'),
    ("read arm", 'if cmd == "read" {'),
    ("read words", "let words = strs?;"),
    ("read accept cond", "if words.len() == 1 && !words[0].starts_with('-') {"),
    ("read target",
     "targets: vec![AssignTarget { var: words[0].to_string(), sigil: None, indices: vec![] }],"),
    ("read expr", "expr: IrExpr::Ext(Box::new(ReadLine {})),"),
    ("read refusal", "return None; // multi-var / flag shapes fall back explicitly"),
    ("let arm", 'if cmd == "let" {'),
    ("let words", "let words = strs?;"),
    ("let find eq", "if let Some(eq) = w.find('=').filter(|&i| i > 0"),
    ("let name chars",
     "&& w[..i].chars().all(|c| c.is_ascii_alphanumeric() || c == '_')"),
    ("let suffix lt gt",
     "&& !w[..i].ends_with('<') && !w[..i].ends_with('>')"),
    ("let suffix bang", "&& !w[..i].ends_with('!'))"),
    ("let split", "let (name, rhs) = (&w[..eq], &w[eq + 1..]);"),
    ("let plus strip", "let rhs = rhs.strip_prefix('+').unwrap_or(rhs); // += form"),
    ("let parse rhs", "let ast = crate::shir::parse_arith(rhs)?;"),
    ("let arith expr", "expr: IrExpr::Arith(Box::new(ast), None),"),
    ("let comparison branch",
     "} else if crate::shir::parse_arith(w).is_some() {"),
    ("let comparison skip", "continue;"),
    ("let refusal", "} else { return None; }"),
    ("let block result", "return Some(IrStmt::Block(stmts));"),
]

ORDER = [label for label, _ in ANCHORS]

SPEC_FRAGMENTS = [
    "pub enum WordArg {",
    "pub enum ReadOut {",
    "pub enum LetStep {",
    "pub struct LetAssign {",
    "pub enum ConstructOut {",
    "pub open spec fn is_ascii_alphanumeric(",
    "pub open spec fn is_word_char(",
    "pub open spec fn starts_with_dash(",
    "pub open spec fn starts_with_plus(",
    "pub open spec fn all_word(",
    "pub open spec fn ends_angle_bang(",
    "pub open spec fn assignment_guard(",
    "pub open spec fn assignment_guard_simple(",
    "pub open spec fn eq_split(",
    "pub open spec fn strip_one_plus(",
    "pub open spec fn literal_word(",
    "pub open spec fn flatten_words(",
    "pub open spec fn read_arm(",
    "pub open spec fn word_step(",
    "pub open spec fn collect_lets(",
    "pub open spec fn let_arm(",
    "pub open spec fn is_read_cmd(",
    "pub open spec fn is_let_cmd(",
    "pub open spec fn try_normalize_construct_read_let_spec(",
    "pub proof fn word_char_is_not_angle_bang(",
    "pub proof fn all_word_last(",
    "pub proof fn all_word_excludes_angle_bang(",
    "pub proof fn assignment_guard_ignores_suffix_checks(",
    "pub proof fn flatten_none_refuses(",
    "pub proof fn read_single_non_dash_accepts(",
    "pub proof fn read_bad_shape_refuses(",
    "pub proof fn read_unflattenable_refuses(",
    "pub proof fn let_unflattenable_refuses(",
    "pub proof fn let_len_mismatch_refuses(",
    "pub open spec fn all_words_skip(",
    "pub proof fn all_skip_gives_empty(",
    "pub proof fn collect_lets_fail_at(",
    "pub proof fn collect_lets_cons_assign(",
    "pub proof fn collect_lets_cons_skip(",
    "pub proof fn string_pins(",
    "pub proof fn read_pins(",
    "pub proof fn let_pins(",
    "pub proof fn dispatch_pins(",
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
            problems.append(f"{label}: source no longer has `{needle}`")
    if not problems:
        last = -1
        for label in ORDER:
            pos = flat.find(by_label[label], last + 1)
            if pos < 0:
                problems.append(
                    f"order: `{label}` is missing or moved before an earlier branch"
                )
                break
            last = pos

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: normalize_construct_read_let_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_normalize_construct_stmt read/let arms:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: normalize_construct_read_let_spec.rs matches the real"
          " text_ops.rs::try_normalize_construct_stmt read and let arms")
    return 0


if __name__ == "__main__":
    sys.exit(main())
