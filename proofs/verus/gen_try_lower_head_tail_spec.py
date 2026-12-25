#!/usr/bin/env python3
"""Regeneration guard for try_lower_head_tail_spec.rs.

The proof `try_lower_head_tail_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_head_tail`: which
`head ARGS` / `tail ARGS` shapes it accepts (`-n N`, `-c N`, attached
`-5` / `-c5`, plain-digit counts, the default 10, a trailing `-n`/`-c`
with no operand, line-mode overflow as a string count) and which it
refuses (non-literal arguments, bare words/operands, lone `-`, signed or
non-numeric counts, `-c 0`, byte-mode overflow).

This script re-extracts `try_lower_head_tail` from the SOURCE and checks
that the decision branches and order the proof relies on are still present.

Usage: python3 gen_try_lower_head_tail_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_head_tail_spec.rs"

ANCHORS = [
    ("literal extraction", "let args_str: Vec<&str> = args.iter().filter_map(|a| {"),
    ("all-literal guard", "if args_str.len() != args.len() {"),
    ("default count", 'let mut count_str = "10"; // default'),
    ("bytes flag", "let mut bytes = false;"),
    ("scan loop", "while i < args_str.len() {"),
    ("-n/-c branch", 'if args_str[i] == "-n" || args_str[i] == "-c" {'),
    ("-c sets bytes", 'if args_str[i] == "-c" { bytes = true; }'),
    ("operand take", "if let Some(c) = args_str.get(i + 1) {"),
    ("count assign", "count_str = c;"),
    ("advance two", "i += 2;"),
    ("attached branch", "} else if args_str[i].starts_with('-') && args_str[i].len() > 1 {"),
    ("rest strip", "let rest = &args_str[i][1..];"),
    ("rest c form", "if rest.starts_with('c') { bytes = true; count_str = &rest[1..]; }"),
    ("rest lines form", "else { count_str = rest; }"),
    ("bare word refusal", "return None;"),
    ("digit check", "if count_str.is_empty() || !count_str.bytes().all(|b| b.is_ascii_digit()) {"),
    ("bytes branch", "if bytes {"),
    ("bytes parse", "let n: i64 = count_str.parse().ok()?;"),
    ("bytes positive", "if n <= 0 {"),
    ("line count", "let count = count_str.parse::<i64>().ok().map(|n| IrExpr::Int(n))"),
]

ORDER = [label for label, _ in ANCHORS]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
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


def check_source(body: str) -> list:
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in ANCHORS:
        if re.sub(r"\s+", " ", needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: re.sub(r"\s+", " ", needle) for label, needle in ANCHORS}
    last = -1
    for label in ORDER:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    return [
        "pub open spec fn digit(",
        "pub open spec fn all_digits_from(",
        "pub open spec fn all_digits(",
        "pub open spec fn parse_digits_from(",
        "pub open spec fn parse_digits(",
        "pub open spec fn headtail_scan(",
        "pub open spec fn headtail_finish(",
        "pub open spec fn try_lower_head_tail_spec(",
        "pub open spec fn args_are_literal(",
        "pub proof fn scan_laws(",
        "pub proof fn accepted_args_are_literal(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_head_tail")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_head_tail_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_head_tail_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_head_tail.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_head_tail_spec.rs matches the real"
          " text_ops.rs::try_lower_head_tail")
    return 0


if __name__ == "__main__":
    sys.exit(main())
