#!/usr/bin/env python3
"""Regeneration guard for try_lower_cut_spec.rs.

The proof `try_lower_cut_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_cut`: which `cut` shapes it
accepts (every argument literal, `-d X` / `-dX`, `-f X` / `-fX`, `-s`, a
non-empty field spec that `parse_field_spec` accepts, an optional last
`-o X` / `-oX`) and which it refuses (any non-literal argument, no field
spec, `-c`, `-b`, any `--...` word, and a refused or empty field selection).

This script re-extracts `try_lower_cut` from the SOURCE and checks that the
shapes and order the proof relies on are still present:

  * the literal-argument buffer (`Vec::with_capacity(args.len())`),
  * the literal extraction (`IrExpr::Str`) and the non-literal refusal,
  * the delimiter / field-spec / suppress initial values,
  * the scan loop and its `-d`, `-f`, `-s` branches (attached and separate
    operands),
  * the empty field-spec refusal (`if fields_str.is_empty()`),
  * the `-c`/`-b`/`--` refusal (`args_str.iter().any(...)`),
  * the `parse_field_spec` call and the empty-selection refusal,
  * the `FieldExtract` node with `suppress_no_delim` and `output_delimiter`,
  * the final `-o` loop and its assignment,
  * the accepted `Some(IrExpr::Ext(Box::new(node)))` result.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_cut_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_cut_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("literal buffer", "let mut args_str: Vec<&str> = Vec::with_capacity(args.len());"),
    ("literal extraction", "if let IrExpr::Str(s, _) = a {"),
    ("literal push", "args_str.push(s.as_str());"),
    ("non-literal refusal", "} else { return None; }"),
    ("delimiter default", 'let mut delimiter = ",".to_string();'),
    ("fields init", 'let mut fields_str = "";'),
    ("suppress init", "let mut suppress = false;"),
    ("scan loop", "while i < args_str.len() {"),
    ("-d branch", 'if let Some(d) = arg.strip_prefix("-d") {'),
    ("-d attached", "if !d.is_empty() { delimiter = d.to_string(); }"),
    ("-d next", "} else if let Some(next) = args_str.get(i + 1) { delimiter = next.to_string(); i += 1; }"),
    ("-f branch", '} else if let Some(f) = arg.strip_prefix("-f") {'),
    ("-f attached", "if !f.is_empty() { fields_str = f; }"),
    ("-f next", "} else if let Some(next) = args_str.get(i + 1) { fields_str = next; i += 1; }"),
    ("-s branch", '} else if arg == "-s" { suppress = true; }'),
    ("empty fields refusal", "if fields_str.is_empty() { return None; }"),
    ("unsupported flag check", 'if args_str.iter().any(|a| *a == "-c" || *a == "-b" || a.starts_with("--")) {'),
    ("field spec parse", "let fields = parse_field_spec(fields_str, field_count)?;"),
    ("empty selection refusal", "if fields.is_empty() { return None; }"),
    ("field extract node", "let mut node = FieldExtract {"),
    ("suppress field", "suppress_no_delim: suppress,"),
    ("output delimiter none", "output_delimiter: None,"),
    ("-o loop", 'if let Some(d) = arg.strip_prefix("-o") {'),
    ("output delimiter assign", "node.output_delimiter = Some(d.to_string());"),
    ("accepted result", "Some(IrExpr::Ext(Box::new(node)))"),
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
    """Return a list of problems; empty means the anchors are all present."""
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
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub open spec fn all_literal(",
        "pub open spec fn lits_of(",
        "pub open spec fn strip_prefix_d(",
        "pub open spec fn strip_prefix_f(",
        "pub open spec fn strip_prefix_o(",
        "pub open spec fn unsupported_flag(",
        "pub open spec fn has_unsupported(",
        "pub open spec fn cut_scan(",
        "pub open spec fn last_output_delim(",
        "pub open spec fn try_lower_cut_spec(",
        "pub proof fn accepted_means_ok(",
        "pub proof fn accepted_args_are_literal(",
        "pub proof fn accepted_shape(",
        "pub proof fn non_literal_refuses(",
        "pub proof fn unsupported_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_cut")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_cut_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_cut_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_cut.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_cut_spec.rs matches the real"
          " text_ops.rs::try_lower_cut")
    return 0


if __name__ == "__main__":
    sys.exit(main())
