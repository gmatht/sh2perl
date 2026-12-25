#!/usr/bin/env python3
"""Regeneration guard for parse_find_args_spec.rs.

The proof `parse_find_args_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::parse_find_args`: which `find ARGS`
shapes it accepts (one path, `-type f|d`, `-maxdepth N` parsed as i64,
a single `-name GLOB`) and which it refuses (no path, a second path,
a second `-name`, an unknown flag, a bad `-type`, a non-numeric
`-maxdepth`, a missing operand, a non-literal argument).

This script re-extracts `parse_find_args` from the SOURCE and checks that
the shapes and order the proof relies on are still present:

  * the literal extraction (`IrExpr::Str(s, _)` and the one-part
    `Interpolate` literal; any other expression refuses),
  * the `-maxdepth` branch (`strs.get(i + 1)?.parse::<i64>().ok()?`,
    `md = Some(v)`),
  * the `-type` branch (`matches!(*v, "f" | "d")`, `tf = Some(...)`),
  * the `-name` branch (`if nf.is_some() { return None; }`,
    `nf = Some(strs.get(i + 1)?.to_string())`),
  * the unknown-flag refusal (`s if s.starts_with('-') => return None`),
  * the single-path check (`if path.is_some() { return None; }`),
  * the final `Some((path?, tf, md, nf))` requiring a path.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_parse_find_args_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "parse_find_args_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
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

# The anchors that must appear in this order in the live body.
ORDER = [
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
    # skip the signature (it contains no braces in this function)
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
        pos = flat.find(by_label[label])
        if pos < last:
            problems.append(f"order: `{label}` moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub open spec fn parse_i64(s: Seq<char>) -> Option<int>",
        "pub open spec fn find_scan(",
        "pub open spec fn parse_find_args_spec(",
        "pub open spec fn path_from_args(",
        "pub proof fn scan_path_is_an_arg(",
        "pub proof fn accepted_path_is_an_arg(",
        "pub open spec fn maxdepth_kw() -> Seq<char>",
        "pub open spec fn type_kw() -> Seq<char>",
        "pub open spec fn name_kw() -> Seq<char>",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "parse_find_args")
    problems = check_source(body)
    if problems:
        print("FAIL: parse_find_args_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: parse_find_args_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::parse_find_args.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: parse_find_args_spec.rs matches the real"
          " text_ops.rs::parse_find_args")
    return 0


if __name__ == "__main__":
    sys.exit(main())
