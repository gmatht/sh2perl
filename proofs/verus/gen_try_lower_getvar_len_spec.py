#!/usr/bin/env python3
"""Regeneration guard for try_lower_getvar_len_spec.rs.

The proof `try_lower_getvar_len_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_getvar_len`: which
`getVar("##name")` shapes it accepts (exactly one literal argument, a name
starting with `#` and longer than one character, an offered `StrLen`) and
which it refuses.

This script re-extracts `try_lower_getvar_len` from the SOURCE and checks
that the shapes and order the proof relies on are still present.

Usage: python3 gen_try_lower_getvar_len_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_getvar_len_spec.rs"

ANCHORS = [
    ("single Str arm", "[IrExpr::Str(name, _)] => {"),
    ("hash and length check", "if name.starts_with('#') && name.len() > 1 {"),
    ("name slice", "let var_name = &name[1..];"),
    ("param read", "let var = param_var_read(&IrExpr::Str(var_name.to_string(), StrStyle::DoubleQuoted))?;"),
    ("StrLen node", "StrLen { text: var }"),
    ("offered filter", '.filter(|_| offered("StrLen"));'),
    ("else none", "None"),
    ("other args refusal", "_ => None,"),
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
        "pub open spec fn is_len_name(",
        "pub open spec fn try_lower_getvar_len_spec(",
        "pub proof fn accepted_means_ok(",
        "pub proof fn accepted_shape(",
        "pub proof fn accepted_is_hash_name(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_getvar_len")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_getvar_len_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_getvar_len_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_getvar_len.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_getvar_len_spec.rs matches the real"
          " text_ops.rs::try_lower_getvar_len")
    return 0


if __name__ == "__main__":
    sys.exit(main())
