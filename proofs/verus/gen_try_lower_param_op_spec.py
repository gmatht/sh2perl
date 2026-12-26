#!/usr/bin/env python3
"""Regeneration guard for try_lower_param_op_spec.rs.

The proof `try_lower_param_op_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_param_op` (and its helper
`param_var_read`): which `param` ops lower to `CaseTransform` or
`SubStrExtract` and which refuse.

This script re-extracts both functions from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * `param_var_read`: only `IrExpr::Str` is accepted; anything else refuses.
  * `try_lower_param_op`:
      - the arity guard (`args.len() < 2`),
      - literal op extraction (`IrExpr::Str(s, _) => s.as_str(), _ => return None`),
      - `let var = param_var_read(&args[1])?;`,
      - the `",,"` arm (`CaseTransform { upper: false }` + offered filter),
      - the `"^^"` arm (`CaseTransform { upper: true }` + offered filter),
      - the `"slice" if args.len() >= 4` arm,
      - the literal `raw_name` extraction and base-name split,
      - the array census refusal (`if arrays.contains(base) { return None; }`),
      - the `args[2]` / `args[3]` i64 parses,
      - the negative refusal (`if off < 0 || len < 0`),
      - the `SubStrExtract` node + `offered("SubStrExtract")` filter,
      - the final `_ => None,`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_param_op_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_param_op_spec.rs"

# ── param_var_read anchors ────────────────────────────────────────────
PVR_ANCHORS = [
    ("pvr match", "match name {"),
    ("pvr literal", 'IrExpr::Str(s, _) => Some(IrExpr::Call { func: "param".to_string(),'),
    ("pvr import", "args: vec![IrExpr::Str(String::new(), StrStyle::DoubleQuoted), IrExpr::Str(s.clone(), StrStyle::DoubleQuoted)] }),"),
    ("pvr refusal", "_ => None,"),
]

PVR_ORDER = ["pvr match", "pvr literal", "pvr import", "pvr refusal"]

# ── try_lower_param_op anchors ────────────────────────────────────────
ANCHORS = [
    ("arity guard", "if args.len() < 2 { return None; }"),
    ("op literal",
     "let op = match &args[0] { IrExpr::Str(s, _) => s.as_str(), _ => return None };"),
    ("var read", "let var = param_var_read(&args[1])?;"),
    ("case lower",
     '",," => Some(IrExpr::Ext(Box::new(CaseTransform { text: var, upper: false })))'
     ' .filter(|_| offered("CaseTransform")),'),
    ("case upper",
     '"^^" => Some(IrExpr::Ext(Box::new(CaseTransform { text: var, upper: true })))'
     ' .filter(|_| offered("CaseTransform")),'),
    ("slice guard", '"slice" if args.len() >= 4 => {'),
    ("slice raw name",
     "let raw_name = match &args[1] { IrExpr::Str(s, _) => s.as_str(), _ => return None };"),
    ("slice base", "let base = raw_name.split('[').next().unwrap_or(raw_name);"),
    ("slice array check", "if arrays.contains(base) { return None; }"),
    ("slice off parse",
     "let off = match &args[2] { IrExpr::Str(s, _) => s.parse::<i64>().ok()?, _ => return None };"),
    ("slice len parse",
     "let len = match &args[3] { IrExpr::Str(s, _) => s.parse::<i64>().ok()?, _ => return None };"),
    ("slice negative check", "if off < 0 || len < 0 { return None; }"),
    ("slice node", "Some(IrExpr::Ext(Box::new(SubStrExtract {"),
    ("slice offered", '.filter(|_| offered("SubStrExtract"))'),
    ("final none", "_ => None,"),
]

ORDER = [
    "arity guard",
    "op literal",
    "var read",
    "case lower",
    "case upper",
    "slice guard",
    "slice raw name",
    "slice base",
    "slice array check",
    "slice off parse",
    "slice len parse",
    "slice negative check",
    "slice node",
    "slice offered",
    "final none",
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


def check_source(body: str, anchors: list, order: list) -> list:
    """Return a list of problems; empty means the anchors are all present."""
    flat = re.sub(r"\s+", " ", body)
    problems = []
    for label, needle in anchors:
        if re.sub(r"\s+", " ", needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: re.sub(r"\s+", " ", needle) for label, needle in anchors}
    last = -1
    for label in order:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub open spec fn parse_i64(",
        "pub open spec fn base_name(",
        "pub open spec fn in_seq(",
        "pub enum ParamOut",
        "pub open spec fn slice_branch(",
        "pub open spec fn try_lower_param_op_spec(",
        "pub proof fn accepted_means_literal_head(",
        "pub proof fn accepted_op_is_supported(",
        "pub proof fn accepted_case_shape(",
        "pub proof fn accepted_slice_means(",
        "pub proof fn non_literal_op_refuses(",
        "pub proof fn non_literal_var_refuses(",
        "pub proof fn array_base_slice_refuses(",
        "pub proof fn bad_slice_operand_refuses(",
        "pub proof fn unsupported_op_refuses(",
        "pub proof fn accepted_case_pins(",
        "pub proof fn accepted_slice_pins(",
        "pub proof fn accepted_parse_pins(",
        "pub proof fn accepted_array_census_pin(",
        "pub proof fn refusal_head_pins(",
        "pub proof fn refusal_slice_shape_pins(",
        "pub proof fn refusal_substr_offered_pin(",
        "pub proof fn refusal_operand_pins(",
        "pub proof fn refusal_overflow_pin(",
        "pub proof fn refusal_array_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    pvr = extract_fn(src, "param_var_read")
    op = extract_fn(src, "try_lower_param_op")
    problems = check_source(pvr, PVR_ANCHORS, PVR_ORDER)
    problems += check_source(op, ANCHORS, ORDER)
    if problems:
        print("FAIL: try_lower_param_op_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_param_op_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_param_op.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_param_op_spec.rs matches the real"
          " text_ops.rs::try_lower_param_op")
    return 0


if __name__ == "__main__":
    sys.exit(main())
