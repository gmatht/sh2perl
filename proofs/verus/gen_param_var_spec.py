#!/usr/bin/env python3
"""Drift guard for param_var_spec.rs.

Re-extracts the REAL `param_var` from
`sh2perl/src/transforms/text_ops.rs` and checks that the decision shapes,
order and proof anchors are still present. Exits 1 on drift.

Usage: python3 gen_param_var_spec.py
"""
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "param_var_spec.rs"

ANCHORS = [
    ("signature", "fn param_var(name: &IrExpr) -> Option<IrExpr> {"),
    ("Str arm", "IrExpr::Str(s, _) => Some(IrExpr::Call { func: \"param\".to_string(),"),
    ("args", "args: vec![IrExpr::Str(String::new(), StrStyle::DoubleQuoted), "
             "IrExpr::Str(s.clone(), StrStyle::DoubleQuoted)] }),"),
    ("refusal arm", "_ => None,"),
]

PROOF_FRAGMENTS = [
    "pub enum IrShape",
    "pub struct ParamCall",
    "pub open spec fn param_name(",
    "pub open spec fn param_var_spec(",
    "pub proof fn accepted_iff_is_str(",
    "pub proof fn accepted_is_param_call(",
    "pub proof fn accepted_pins(",
    "pub proof fn refusal_pins(",
]


def extract_fn(src, name):
    i = src.index(f"fn {name}(")
    b = src.index("{", src.index(")", i))
    depth = 0
    for k in range(b, len(src)):
        if src[k] == "{":
            depth += 1
        elif src[k] == "}":
            depth -= 1
            if depth == 0:
                return src[i:k + 1]
    raise ValueError("unterminated " + name)


def main():
    src = SRC.read_text()
    proof = PROOF.read_text()
    fn = extract_fn(src, "param_var")

    if "#[allow(dead_code)]" not in src[:src.index("fn param_var(")]:
        print("FAIL: param_var lost its #[allow(dead_code)] annotation")
        return 1

    pos = -1
    for label, anchor in ANCHORS:
        idx = fn.find(anchor, pos + 1)
        if idx < 0:
            print(f"FAIL: {label} missing or out of order in source: {anchor!r}")
            return 1
        pos = idx

    for frag in PROOF_FRAGMENTS:
        if frag not in proof:
            print(f"FAIL: proof fragment missing from param_var_spec.rs: {frag!r}")
            return 1

    print("OK: param_var_spec.rs matches the real text_ops.rs::param_var")
    return 0


if __name__ == "__main__":
    sys.exit(main())
