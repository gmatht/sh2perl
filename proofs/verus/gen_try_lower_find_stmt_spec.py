#!/usr/bin/env python3
"""Regeneration guard for try_lower_find_stmt_spec.rs.

The proof specifies the REAL `sh2perl/src/transforms/text_ops.rs::
try_lower_find_stmt` together with its parser dependency `parse_find_args`:
a statement-level `find ARGS` lowers to a `WalkDir` node only when
`parse_find_args` accepts the argument list (one path, optional `-type f|d`,
optional `-maxdepth N`, optional single `-name GLOB`), and the wrapper
passes the parsed fields through unchanged.

This script re-extracts both source functions and checks the shapes, order,
and required proof fragments (every spec/helper, general law and named pin).

Usage: python3 gen_try_lower_find_stmt_spec.py   (exit 0 = in sync)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_find_stmt_spec.rs"

# try_lower_find_stmt anchors, in source order.
FIND_STMT_ANCHORS = [
    ("parse call", "let (path, tf, md, nf) = parse_find_args(cmd_args)?;"),
    ("walkdir node", "Some(IrStmt::Ext(Box::new(WalkDir {"),
    ("source field", "source: IrExpr::Str(path, StrStyle::DoubleQuoted),"),
    ("loop variable", 'var: "__l".to_string(),'),
    ("output body", "body: vec![IrStmt::Output {"),
    ("output value", 'value: loop_var_read("__l"),'),
    ("output newline", "newline: true,"),
    ("output target", "target: None,"),
    ("type filter", "type_filter: tf,"),
    ("name filter", "name_filter: nf,"),
    ("maxdepth wrap", "maxdepth: md.map(|v| Box::new(IrExpr::Int(v))),"),
]

# parse_find_args anchors, in source order (same shapes as its own guard).
PARSE_ANCHORS = [
    ("literal string push", "IrExpr::Str(s, _) => strs.push(s.as_str()),"),
    ("one-part interpolate", "IrExpr::Interpolate(p) if p.len() == 1 => match &p[0] {"),
    ("interpolate literal push", "InterpPart::Lit(s) => strs.push(s.as_str()),"),
    ("non-literal refusal", "_ => return None,"),
    ("scan loop", "while i < strs.len() {"),
    ("-maxdepth branch", '"-maxdepth" => {'),
    ("-maxdepth i64 parse", "let v = strs.get(i + 1)?.parse::<i64>().ok()?;"),
    ("-maxdepth store", "md = Some(v);"),
    ("-type branch", '"-type" => {'),
    ("-type f|d guard", 'if !matches!(*v, "f" | "d") { return None; }'),
    ("-type store", "tf = Some(v.to_string());"),
    ("-name branch", '"-name" => {'),
    ("second -name refusal", "if nf.is_some() { return None; }"),
    ("-name store", "nf = Some(strs.get(i + 1)?.to_string());"),
    ("unknown flag refusal", "s if s.starts_with('-') => return None,"),
    ("second path refusal", "if path.is_some() { return None; }"),
    ("path store", "path = Some(p.to_string());"),
    ("path required", "Some((path?, tf, md, nf))"),
]

PARSE_ORDER = [
    "literal string push",
    "one-part interpolate",
    "interpolate literal push",
    "scan loop",
    "-maxdepth branch",
    "-maxdepth i64 parse",
    "-maxdepth store",
    "-type branch",
    "-type f|d guard",
    "-type store",
    "-name branch",
    "second -name refusal",
    "-name store",
    "unknown flag refusal",
    "second path refusal",
    "path store",
    "path required",
]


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


def norm(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check_anchors(body: str, anchors: list, order: list, label: str) -> list:
    flat = norm(body)
    problems = []
    for name, needle in anchors:
        if norm(needle) not in flat:
            problems.append(f"{label} {name}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {name: norm(needle) for name, needle in anchors}
    last = -1
    for name in order:
        pos = flat.find(by_label[name], last + 1)
        if pos < 0:
            problems.append(f"{label} order: `{name}` is missing or moved")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    specs = [
        "digit", "digit_val", "parse_mag", "parse_i64_from", "parse_i64",
        "is_dash_flag", "maxdepth_kw", "type_kw", "name_kw", "find_scan",
        "parse_find_args_spec", "try_lower_find_stmt_spec",
    ]
    laws = [
        "accepted_iff_parse_ok", "accepted_result_is_parse", "refusal_is_none",
        "path_from_args_mono", "scan_path_is_an_arg", "accepted_path_is_arg",
    ]
    pins = [
        "accepted_lone_path_pin", "accepted_full_shape_pin",
        "accepted_flags_before_path_pin", "accepted_type_f_pin",
        "accepted_type_d_pin", "accepted_maxdepth_overwrite_pin",
        "accepted_type_overwrite_pin", "accepted_negative_maxdepth_pin",
        "accepted_plus_maxdepth_pin", "accepted_zero_maxdepth_pin",
        "refused_empty_pin", "refused_flags_only_pin",
        "refused_missing_maxdepth_operand_pin", "refused_missing_type_operand_pin",
        "refused_missing_name_operand_pin", "refused_nonnumber_maxdepth_pin",
        "refused_bad_type_pin", "refused_second_name_pin",
        "refused_unknown_flag_pin", "refused_second_path_pin",
        "refused_nonliteral_pin", "refused_missing_path_after_filters_pin",
    ]
    return (
        [f"pub open spec fn {n}(" for n in specs]
        + [f"pub proof fn {n}(" for n in laws]
        + [f"pub proof fn {n}(" for n in pins]
        + ["pub type FindArgs =", "pub open spec fn path_from_args("]
    )


def main() -> int:
    src = SRC.read_text()
    problems = []
    problems += check_anchors(
        extract_fn(src, "try_lower_find_stmt"),
        FIND_STMT_ANCHORS,
        [name for name, _ in FIND_STMT_ANCHORS],
        "try_lower_find_stmt:",
    )
    problems += check_anchors(
        extract_fn(src, "parse_find_args"), PARSE_ANCHORS, PARSE_ORDER, "parse_find_args:"
    )
    if problems:
        print("FAIL: try_lower_find_stmt_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_find_stmt_spec.rs is out of sync with the real"
              " text_ops.rs::try_lower_find_stmt/parse_find_args.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_find_stmt_spec.rs matches the real"
          " text_ops.rs::try_lower_find_stmt and parse_find_args")
    return 0


if __name__ == "__main__":
    sys.exit(main())
