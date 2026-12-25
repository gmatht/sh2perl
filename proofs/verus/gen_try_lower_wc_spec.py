#!/usr/bin/env python3
"""Regeneration guard for try_lower_wc_spec.rs.

The proof `try_lower_wc_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_wc`: every argument must
be a literal word starting with '-', flag letters read after the '-'
select chars (`-c`/`-m`), lines (`-l`) or words (`-w`), and exactly one
mode must be set. This script re-extracts `try_lower_wc` from the SOURCE
and checks the decision branches and their order.

Usage: python3 gen_try_lower_wc_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_wc_spec.rs"

ANCHORS = [
    ("argument loop", "for a in args {"),
    ("literal string word", "IrExpr::Str(s, _) => Some(s.as_str()),"),
    ("interpolate word", "IrExpr::Interpolate(parts) if parts.len() == 1 => match &parts[0] {"),
    ("flag check", "Some(w) if w.starts_with('-') => {}"),
    ("non-flag refusal", "_ => return None,"),
    ("flags collect", "let flags: Vec<&str> = args.iter().filter_map(|a| {"),
    ("lower_c init", "let mut lower_c = false;"),
    ("lower_l init", "let mut lower_l = false;"),
    ("lower_w init", "let mut lower_w = false;"),
    ("flag loop", "for f in &flags {"),
    ("char loop", "for c in f.chars().skip(1) {"),
    ("c/m arm", "'c' | 'm' => lower_c = true,"),
    ("l arm", "'l' => lower_l = true,"),
    ("w arm", "'w' => lower_w = true,"),
    ("other arm", "_ => {}"),
    ("set_count", "let set_count = [lower_c, lower_l, lower_w].iter().filter(|b| **b).count();"),
    ("one mode guard", "if set_count != 1 {"),
]

ORDER = [label for label, _ in ANCHORS]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # the signature `args: &[IrExpr]` has parentheses; find the opening
    # brace after the parameter list closing paren.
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
        "pub open spec fn scan_flag_chars(",
        "pub open spec fn wc_scan(",
        "pub open spec fn wc_finish(",
        "pub open spec fn try_lower_wc_spec(",
        "pub open spec fn args_are_literal(",
        "pub proof fn scan_laws(",
        "pub proof fn accepted_args_are_literal(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_wc")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_wc_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_wc_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_wc.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_wc_spec.rs matches the real"
          " text_ops.rs::try_lower_wc")
    return 0


if __name__ == "__main__":
    sys.exit(main())
