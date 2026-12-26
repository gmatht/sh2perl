#!/usr/bin/env python3
"""Regeneration guard for try_lower_printf_repeat_spec.rs.

The proof `try_lower_printf_repeat_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_printf_repeat`: which
`printf FORMAT ARGS...` shapes it accepts (format ending in `%.0s` with a
`%`-free unit, literal/all-literal/brace-range arguments, positive total, an
offered `RepeatStr`) and which it refuses (non-literal format, missing
suffix, `%` in the unit, refused argument, total < 1, unoffered node).

This script re-extracts `try_lower_printf_repeat` from the SOURCE and checks
that the shapes and order the proof relies on are still present.

Usage: python3 gen_try_lower_printf_repeat_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_printf_repeat_spec.rs"

ANCHORS = [
    ("first arg", "let fmt = match args.first()? {"),
    ("Str fmt", "IrExpr::Str(s, _) => s.as_str(),"),
    ("Interpolate single", "IrExpr::Interpolate(parts) if parts.len() == 1 => match &parts[0] {"),
    ("literal part", "InterpPart::Lit(s) => s.as_str(),"),
    ("suffix", 'let suffix = "%.0s";'),
    ("suffix check", "if !fmt.ends_with(suffix) { return None; }"),
    ("unit", "let unit = &fmt[..fmt.len() - suffix.len()];"),
    ("percent check", "if unit.contains('%') { return None; } // other conversions — bail"),
    ("total init", "let mut total = 0;"),
    ("arg loop", "for a in &args[1..] {"),
    ("Str arg", "IrExpr::Str(..) => total += 1,"),
    ("Interpolate arg", "IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) => total += 1,"),
    ("brace arg", 'IrExpr::Call { func, args: ba } if func == "brace" => {'),
    ("groups", "let groups = ba.get(1)?;"),
    ("json", "let gv = match groups { IrExpr::Json(v) => v, _ => return None };"),
    ("outer", "let outer = gv.as_array()?;"),
    ("outer len", "if outer.len() != 1 { return None; }"),
    ("group", "let group = outer[0].as_array()?;"),
    ("group len", "if group.len() != 1 { return None; }"),
    ("range spec", 'let spec = group[0].get("range")?.as_array()?;'),
    ("spec len", "if spec.len() < 2 { return None; }"),
    ("start", "let s = spec[0].as_str()?.parse().ok()?;"),
    ("end", "let e: i64 = spec[1].as_str()?.parse().ok()?;"),
    ("step null", "if !spec.get(2)?.is_null() { return None; } // step unsupported"),
    ("range add", "if e >= s { total += e - s + 1; }"),
    ("positive check", "if total < 1 { return None; }"),
    ("RepeatStr node", "RepeatStr {"),
    ("unit text", "text: IrExpr::Str(unit.to_string(), StrStyle::DoubleQuoted),"),
    ("count", "count: IrExpr::Int(total),"),
    ("offered filter", '.filter(|_| offered("RepeatStr"))'),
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
        "pub open spec fn ends_with_repeat_suffix(",
        "pub open spec fn prefix_has_percent(",
        "pub open spec fn printf_fmt_ok(",
        "pub open spec fn describe_args(",
        "pub open spec fn try_lower_printf_repeat_spec(",
        "pub proof fn accepted_means_ok(",
        "pub proof fn accepted_is_clean_sum(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_printf_repeat")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_printf_repeat_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_printf_repeat_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_printf_repeat.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_printf_repeat_spec.rs matches the real"
          " text_ops.rs::try_lower_printf_repeat")
    return 0


if __name__ == "__main__":
    sys.exit(main())
