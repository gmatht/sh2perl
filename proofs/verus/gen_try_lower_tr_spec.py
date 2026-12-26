#!/usr/bin/env python3
"""Regeneration guard for try_lower_tr_spec.rs.

The proof `try_lower_tr_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_tr`: the literal-argument
filter, the `-d`/`-s`/from/to scan, the empty/delete+squeeze/squeeze-dash
refusals, the `expand_tr_set` expansion (classes, escapes, ranges), and the
newline fixed-point rule.

This script re-extracts `try_lower_tr` and its helpers `expand_tr_set`,
`tr_class_members`, and `decode_tr_escapes` from the SOURCE and checks that
the shapes and order the proof relies on are still present.

Usage: python3 gen_try_lower_tr_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_tr_spec.rs"

# Per-function anchors: (label, needle) in expected order.
ANCHORS = {
    "try_lower_tr": [
        ("literal extraction", "IrExpr::Str(s, _) => Some(s.as_str()),"),
        ("interpolate single", "IrExpr::Interpolate(parts) if parts.len() == 1 => {"),
        ("interpolate literal", "InterpPart::Lit(s) => Some(s.as_str()),"),
        ("collect", "}).collect();"),
        ("delete init", "let mut delete = false;"),
        ("squeeze init", "let mut squeeze = false;"),
        ("from init", 'let mut from = "";'),
        ("to init", 'let mut to = "";'),
        ("args loop", "for arg in &args_str {"),
        ("-d branch", 'if arg == &"-d" { delete = true; }'),
        ("-s branch", 'else if arg == &"-s" { squeeze = true; }'),
        ("from take", "else if from.is_empty() { from = arg; }"),
        ("to take", "else if to.is_empty() { to = arg; }"),
        ("from empty refusal", "if from.is_empty() { return None; }"),
        ("delete squeeze refusal", "if delete && squeeze { return None; }"),
        ("squeeze dash refusal", "if squeeze && (from.contains('-') || to.contains('-')) {"),
        ("from expand", "let from = expand_tr_set(from)?;"),
        ("to expand", "let to = if to.is_empty() { String::new() } else { expand_tr_set(to)? };"),
        ("newline check", r"if from.contains('\n') {"),
        ("newline fixed point", "let nl_is_fixed_point = !delete && !squeeze"),
        ("newline refusal", "if !nl_is_fixed_point { return None; }"),
        ("CharTranslate node", "CharTranslate {"),
        ("node delete", "delete,"),
        ("node squeeze", "squeeze,"),
    ],
    "expand_tr_set": [
        ("class marker", 'if s.contains("[:") {'),
        ("class return", "return tr_class_members(s).map(|m| m.to_string());"),
        ("decode", "let decoded = decode_tr_escapes(s)?;"),
        ("escape dash refusal", r"if s.contains('\\') && decoded.contains('-') {"),
        ("chars collect", "let cs: Vec<char> = s.chars().collect();"),
        ("scan loop", "while i < cs.len() {"),
        ("range condition", "if i + 2 < cs.len() && cs[i + 1] == '-' {"),
        ("ascii check", "if !(a.is_ascii() && b.is_ascii()) {"),
        ("ascending check", "if lo <= hi {"),
        ("descending init", "let mut c = lo;"),
        ("advance three", "i += 3;"),
        ("advance one", "i += 1;"),
        ("result", "Some(out)"),
    ],
    "tr_class_members": [
        ("lower", '"[:lower:]" => Some("abcdefghijklmnopqrstuvwxyz"),'),
        ("upper", '"[:upper:]" => Some("ABCDEFGHIJKLMNOPQRSTUVWXYZ"),'),
        ("digit", '"[:digit:]" => Some("0123456789"),'),
        ("other", "_ => None,"),
    ],
    "decode_tr_escapes": [
        ("iterator", "let mut it = s.chars();"),
        ("loop", "while let Some(c) = it.next() {"),
        ("non-escape", r"if c != '\\' {"),
        ("escape next", "out.push(match it.next()? {"),
        ("n", r"'n' => '\n',"),
        ("t", r"'t' => '\t',"),
        ("r", r"'r' => '\r',"),
        ("a", r"'a' => '\u{7}',"),
        ("b", r"'b' => '\u{8}',"),
        ("f", r"'f' => '\u{c}',"),
        ("v", r"'v' => '\u{b}',"),
        ("backslash", r"'\\' => '\\',"),
        ("other", "_ => return None,"),
    ],
}


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # skip the signature (the doc comments above may contain braces)
    b = src.index("{", src.index(")", i))
    depth = 0
    for j in range(b, len(src)):
        if src[j] == "{":
            depth += 1
        elif src[j] == "}":
            depth -= 1
            if depth == 0:
                return src[i:j + 1]
    raise SystemExit(f"could not brace-match {name}")


def check_fn(body: str, anchors: list) -> list:
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in anchors:
        if re.sub(r"\s+", " ", needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: re.sub(r"\s+", " ", needle) for label, needle in anchors}
    last = -1
    for label, _ in anchors:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    return [
        "pub open spec fn filtered(",
        "pub open spec fn contains_char(",
        "pub open spec fn contains_class_marker(",
        "pub open spec fn is_ascii_char(",
        "pub open spec fn tr_escape(",
        "pub open spec fn prepend(",
        "pub open spec fn tr_decode(",
        "pub open spec fn char_run_from(",
        "pub open spec fn char_run(",
        "pub open spec fn tr_class_members(",
        "pub open spec fn inc_from(",
        "pub open spec fn inc_run(",
        "pub open spec fn dec_from(",
        "pub open spec fn dec_run(",
        "pub open spec fn expand_tr_ranges(",
        "pub open spec fn expand_tr_set(",
        "pub open spec fn tr_scan(",
        "pub open spec fn position_of(",
        "pub open spec fn nth_char(",
        "pub open spec fn newline_fixed_point(",
        "pub open spec fn try_lower_tr_spec(",
        "pub proof fn accepted_has_config(",
        "pub proof fn accepted_newline_is_fixed_point(",
        "pub proof fn accepted_bind_pin(",
        "pub proof fn accepted_literal_words_pin(",
        "pub proof fn accepted_delete_pin(",
        "pub proof fn accepted_squeeze_pin(",
        "pub proof fn accepted_squeeze_space_pin(",
        "pub proof fn accepted_repeat_flag_pin(",
        "pub proof fn accepted_extra_word_pin(",
        "pub proof fn accepted_empty_word_pin(",
        "pub proof fn accepted_drop_nonliteral_pin(",
        "pub proof fn accepted_literal_dash_pin(",
        "pub proof fn accepted_backslash_pin(",
        "pub proof fn accepted_range_pin(",
        "pub proof fn accepted_desc_pin(",
        "pub proof fn accepted_trailing_dash_range_pin(",
        "pub proof fn accepted_class_pin(",
        "pub proof fn accepted_lower_upper_class_pin(",
        "pub proof fn accepted_newline_pin(",
        "pub proof fn accepted_tab_pin(",
        "pub proof fn refused_no_args_pin(",
        "pub proof fn refused_flag_only_pin(",
        "pub proof fn refused_empty_only_pin(",
        "pub proof fn refused_delete_squeeze_pin(",
        "pub proof fn refused_squeeze_dash_from_pin(",
        "pub proof fn refused_squeeze_dash_to_pin(",
        "pub proof fn refused_newline_to_other_pin(",
        "pub proof fn refused_delete_newline_pin(",
        "pub proof fn refused_squeeze_newline_pin(",
        "pub proof fn refused_unknown_escape_pin(",
        "pub proof fn refused_trailing_backslash_pin(",
        "pub proof fn refused_escape_dash_pin(",
        "pub proof fn refused_nonascii_range_pin(",
        "pub proof fn refused_mixed_class_pin(",
        "pub proof fn refused_unknown_class_pin(",
        "pub proof fn refused_unknown_alpha_class_pin(",
    ]


def main() -> int:
    src = SRC.read_text()
    problems = []
    for fn, anchors in ANCHORS.items():
        problems.extend(f"{fn}: {p}" for p in check_fn(extract_fn(src, fn), anchors))
    if problems:
        print("FAIL: try_lower_tr_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_tr_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_tr.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_tr_spec.rs matches the real"
          " text_ops.rs::try_lower_tr")
    return 0


if __name__ == "__main__":
    sys.exit(main())
