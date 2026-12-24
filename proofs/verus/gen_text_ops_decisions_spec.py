#!/usr/bin/env python3
"""Regeneration guard for text_ops_decisions_spec.rs.

The proof `text_ops_decisions_spec.rs` specifies the REAL helper decisions in
`sh2perl/src/transforms/text_ops.rs`:

  * `decode_tr_escapes`  — the owned `\\n \\t \\r \\a \\b \\f \\v \\\\` table;
    every other escape or a trailing backslash refuses.
  * `tr_class_members`   — only the whole-set [:lower:] / [:upper:] /
    [:digit:] classes, with their exact ASCII member strings.
  * `decode_echo_escapes` — fixed escapes, up to three octal digits (NUL
    refuses), `\\x` with up to two hex digits (no digit stays literal `\\x`),
    unknown escapes stay as backslash + char, `\\c`/`\\u`/`\\U` refuse.
  * `seq_text` — the positional shape match (1/2/3 operands), step-0 refusal,
    MAX_LINES=4096 budget, checked_add overflow, empty-range trailing newline.
  * `head_count` — the string-arg filter, `-n`/`-c K` parse-and-return,
    `-K` strip-prefix/digit/parse branch, and the scan increment.

If any anchor or its order moves, the proof and source have drifted and this
guard fails until the proof is regenerated.

Usage: python3 gen_text_ops_decisions_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "text_ops_decisions_spec.rs"

ANCHORS = {
    "decode_tr_escapes": [
        ("escape loop", "while let Some(c) = it.next()"),
        ("non-backslash copy", "if c != '\\\\'"),
        ("checked next char", "out.push(match it.next()?"),
        ("\\n table", "'n' => '\\n'"),
        ("\\t table", "'t' => '\\t'"),
        ("\\r table", "'r' => '\\r'"),
        ("\\a table", "'a' => '\\u{7}'"),
        ("\\b table", "'b' => '\\u{8}'"),
        ("\\f table", "'f' => '\\u{c}'"),
        ("\\v table", "'v' => '\\u{b}'"),
        ("backslash table", "'\\\\' => '\\\\'"),
        ("unknown escape refusal", "_ => return None,"),
    ],
    "tr_class_members": [
        ("lower class", '"[:lower:]" => Some("abcdefghijklmnopqrstuvwxyz")'),
        ("upper class", '"[:upper:]" => Some("ABCDEFGHIJKLMNOPQRSTUVWXYZ")'),
        ("digit class", '"[:digit:]" => Some("0123456789")'),
        ("other class refusal", "_ => None,"),
    ],
    "decode_echo_escapes": [
        ("character vector", "let cs: Vec<char> = s.chars().collect();"),
        ("non-backslash copy", "if cs[i] != '\\\\'"),
        ("checked escape char", "let c = *cs.get(i + 1)?;"),
        ("advance past backslash", "i += 2;"),
        ("\\a table", "'a' => out.push('\\u{7}'),"),
        ("\\b table", "'b' => out.push('\\u{8}'),"),
        ("\\e table", "'e' | 'E' => out.push('\\u{1b}'),"),
        ("\\f table", "'f' => out.push('\\u{c}'),"),
        ("\\n table", "'n' => out.push('\\n'),"),
        ("\\r table", "'r' => out.push('\\r'),"),
        ("\\t table", "'t' => out.push('\\t'),"),
        ("\\v table", "'v' => out.push('\\u{b}'),"),
        ("backslash table", "'\\\\' => out.push('\\\\'),"),
        ("octal arm", "'0'..='7' => {"),
        ("up to two more digits", "while n < 2 {"),
        ("octal/hex NUL refusal", "if val == 0 {"),
        ("scalar push", "out.push(char::from_u32(val)?);"),
        ("hex arm", "'x' => {"),
        ("literal backslash-x", 'out.push_str("\\\\x");'),
        ("c/u/U refusal", "'c' | 'u' | 'U' => return None,"),
        ("unknown escape backslash", "out.push('\\\\');"),
        ("unknown escape char", "out.push(other);"),
    ],
    "seq_text": [
        ("literal operand", "let s = literal_text(a)?;"),
        ("trim + i64 parse", "nums.push(s.trim().parse::<i64>().ok()?);"),
        ("one-operand shape", "[last] => (1, 1, *last),"),
        ("two-operand shape", "[first, last] => (*first, 1, *last),"),
        ("three-operand shape", "[first, step, last] => (*first, *step, *last),"),
        ("arity refusal", "_ => return None,"),
        ("step-zero refusal", "if step == 0 {"),
        ("line budget", "const MAX_LINES: i64 = 4096;"),
        ("active-range loop", "while (step > 0 && v <= last) || (step < 0 && v >= last) {"),
        ("budget refusal", "if lines.len() as i64 >= MAX_LINES {"),
        ("line push", "lines.push(v.to_string());"),
        ("checked step add", "v = v.checked_add(step)?;"),
        ("trailing newline is non-empty", "let trailing_newline = !lines.is_empty();"),
    ],
    "head_count": [
        ("string-arg filter", "let strs: Vec<&str> = head_args.iter().filter_map(|a| match a {"),
        ("string extraction", "IrExpr::Str(s, _) => Some(s.as_str()),"),
        ("scan loop", "while i < strs.len() {"),
        ("-n/-c branch", 'if strs[i] == "-n" || strs[i] == "-c" {'),
        ("next-arg parse and return",
         "if let Some(c) = strs.get(i + 1) { return c.parse::<i64>().ok(); }"),
        ("strip-prefix branch",
         "} else if let Some(rest) = strs[i].strip_prefix('-') {"),
        ("has-ascii-digit guard",
         "if rest.len() >= 1 && !rest.chars().all(|c| !c.is_ascii_digit()) {"),
        ("parse and return",
         "if let Ok(n) = rest.parse::<i64>() { return Some(n); }"),
        ("scan increment", "i += 1;"),
    ],
}

ORDER = {
    "decode_tr_escapes": [
        "while let Some(c) = it.next()",
        "if c != '\\\\'",
        "out.push(match it.next()?",
        "_ => return None,",
    ],
    "tr_class_members": [
        '"[:lower:]" => Some("abcdefghijklmnopqrstuvwxyz")',
        '"[:upper:]" => Some("ABCDEFGHIJKLMNOPQRSTUVWXYZ")',
        '"[:digit:]" => Some("0123456789")',
    ],
    "decode_echo_escapes": [
        "let c = *cs.get(i + 1)?;",
        "'0'..='7' => {",
        "'x' => {",
        "'c' | 'u' | 'U' => return None,",
        "out.push(other);",
    ],
    "seq_text": [
        "let s = literal_text(a)?;",
        "nums.push(s.trim().parse::<i64>().ok()?);",
        "[last] => (1, 1, *last),",
        "if step == 0 {",
        "const MAX_LINES: i64 = 4096;",
        "while (step > 0 && v <= last) || (step < 0 && v >= last) {",
        "if lines.len() as i64 >= MAX_LINES {",
        "lines.push(v.to_string());",
        "v = v.checked_add(step)?;",
        "let trailing_newline = !lines.is_empty();",
    ],
    "head_count": [
        "let strs: Vec<&str> = head_args.iter().filter_map(|a| match a {",
        "while i < strs.len() {",
        'if strs[i] == "-n" || strs[i] == "-c" {',
        "} else if let Some(rest) = strs[i].strip_prefix('-') {",
        "if rest.len() >= 1 && !rest.chars().all(|c| !c.is_ascii_digit()) {",
        "if let Ok(n) = rest.parse::<i64>() { return Some(n); }",
        "i += 1;",
    ],
}

SPEC_FNS = [
    "pub open spec fn parse_i64_from(s: Seq<char>, start: int) -> Option<int>",
    "pub open spec fn tr_decode(s: Seq<char>, i: int) -> Option<Seq<char>>",
    "pub open spec fn decode_tr_escapes_spec(s: Seq<char>) -> Option<Seq<char>>",
    "pub open spec fn tr_class_members_spec(s: Seq<char>) -> Option<Seq<char>>",
    "pub open spec fn echo_decode(s: Seq<char>, i: int) -> Option<Seq<char>>",
    "pub open spec fn decode_echo_escapes_spec(s: Seq<char>) -> Option<Seq<char>>",
    "pub open spec fn seq_loop(first: int, step: int, last: int, budget: nat) -> Option<Seq<int>>",
    "pub open spec fn seq_text_spec(args: Seq<Option<int>>, budget: nat) -> Option<Seq<int>>",
    "pub open spec fn head_count_spec(args: Seq<Option<Seq<char>>>) -> Option<int>",
    "proof fn seq_loop_step1_over_budget(first: int, last: int, fuel: nat)",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    b = src.index("{", i)
    depth = 0
    for j in range(b, len(src)):
        if src[j] == "{":
            depth += 1
        elif src[j] == "}":
            depth -= 1
            if depth == 0:
                return src[i:j + 1]
    raise SystemExit(f"could not brace-match {name}")


def check_fn(src: str, name: str) -> list:
    try:
        body = extract_fn(src, name)
    except SystemExit:
        return [f"{name}: function not found"]
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in ANCHORS[name]:
        if needle not in flat:
            problems.append(f"{name}: {label}: source no longer has `{needle}`")
    if not problems:
        seq = ORDER[name]
        for a, b in zip(seq, seq[1:]):
            if flat.find(a) > flat.find(b):
                problems.append(f"{name}: source order drifted: `{a}` must precede `{b}`")
    return problems


def main() -> int:
    src = SRC.read_text()
    problems = []
    for name in ANCHORS:
        problems.extend(check_fn(src, name))
    if problems:
        print("FAIL: text_ops_decisions_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1
    proof = PROOF.read_text()
    missing = [fn for fn in SPEC_FNS if fn not in proof]
    if missing:
        print("FAIL: text_ops_decisions_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs helper decisions.")
        print("--- missing spec fns ---")
        for fn in missing:
            print(" ", fn)
        return 1
    print("OK: text_ops_decisions_spec.rs matches the real text_ops.rs helper decisions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
