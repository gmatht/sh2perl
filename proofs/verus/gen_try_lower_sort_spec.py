#!/usr/bin/env python3
"""Regeneration guard for try_lower_sort_spec.rs.

The proof `try_lower_sort_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_sort`: which `sort ARGS`
shapes it accepts (`-n`, `-r`, `-u`, `-f`, combined short flags,
`-t X` with a one-character separator, `-kN` with a positive u32 field
and a separator) and which it refuses (non-literal arguments, file
operands, unknown flags, a missing or multi-char `-t` operand, a zero,
non-digit or overflow `-k` field, and a field key without a separator).

This script re-extracts `try_lower_sort` from the SOURCE and checks that
the shapes and order the proof relies on are still present:

  * the literal extraction (`IrExpr::Str(s, _)`; any other expression
    refuses),
  * the four exact short flags (`-n`, `-r`, `-u`, `-f`),
  * the `-t` branch (`i + 1 < strs.len()`, `chars().count() != 1`,
    `sep = Some(...)`, `i += 1`),
  * the `-k` branch (`starts_with("-k") && len() > 2`, the non-digit
    refusal, the `parse::<u32>().ok()` with its overflow refusal, the
    zero refusal, and the field store),
  * the combined-flag branch (`starts_with('-') && len() > 1`, each of
    `n r u f`, anything else refuses),
  * the file-operand refusal, and
  * the final `(field, sep)` match: `(None, _)` whole line, `(Some(n),
    Some(sep))` keyed, `(Some(_), None)` refused.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_sort_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_sort_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("literal string push", "IrExpr::Str(s, _) => strs.push(s.clone()),"),
    ("non-literal refusal", "_ => return None,"),
    ("scan loop", "while i < strs.len() {"),
    ("flag -n", '"-n" => numeric = true,'),
    ("flag -r", '"-r" => reverse = true,'),
    ("flag -u", '"-u" => unique = true,'),
    ("flag -f", '"-f" => ignore_case = true,'),
    ("-t branch", '"-t" if i + 1 < strs.len() => {'),
    ("-t one-char guard", "if sepstr.chars().count() != 1 {"),
    ("-t store", "sep = Some(sepstr.clone());"),
    ("-t operand advance", "i += 1;"),
    ("-k branch", '_ if s.starts_with("-k") && s.len() > 2 => {'),
    ("-k non-digit refusal", "if s[2..].contains(|c: char| !c.is_ascii_digit()) {"),
    ("-k u32 parse and overflow refusal", "let Some(n) = s[2..].parse::<u32>().ok() else { return None };"),
    ("-k zero refusal", "if n == 0 {"),
    ("-k field store", "field = Some(n);"),
    ("combined flag branch", "_ if s.starts_with('-') && s.len() > 1 => {"),
    ("combined flag n", "'n' => numeric = true,"),
    ("combined flag r", "'r' => reverse = true,"),
    ("combined flag u", "'u' => unique = true,"),
    ("combined flag f", "'f' => ignore_case = true,"),
    ("combined flag refusal", "_ => return None,"),
    ("file operand refusal", "_ => return None, // a file operand: not a pure text transform"),
    ("key match", "let key = match (field, sep) {"),
    ("key whole line", "(None, _) => String::new(), // whole line"),
    ("key sep field", '(Some(n), Some(sep)) => format!("{sep}{n}"),'),
    ("key missing sep refusal", "(Some(_), None) => return None,"),
    ("sort node", "Some(IrExpr::Ext(Box::new(SortLines {"),
]

# The anchors that must appear in this order in the live body. Ambiguous
# needles (`_ => return None,`) are ordered by their first/last occurrence
# through the distinct labels above.
ORDER = [
    "literal string push",
    "non-literal refusal",
    "scan loop",
    "flag -n",
    "flag -r",
    "flag -u",
    "flag -f",
    "-t branch",
    "-t one-char guard",
    "-t store",
    "-t operand advance",
    "-k branch",
    "-k non-digit refusal",
    "-k u32 parse and overflow refusal",
    "-k zero refusal",
    "-k field store",
    "combined flag branch",
    "combined flag n",
    "combined flag r",
    "combined flag u",
    "combined flag f",
    "combined flag refusal",
    "file operand refusal",
    "key match",
    "key whole line",
    "key sep field",
    "key missing sep refusal",
    "sort node",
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
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub open spec fn parse_u32_from(s: Seq<char>, i: int, acc: nat) -> Option<nat>",
        "pub open spec fn parse_u32(s: Seq<char>) -> Option<nat>",
        "pub open spec fn all_digits_from(s: Seq<char>, i: int) -> bool",
        "pub open spec fn all_digits(s: Seq<char>) -> bool",
        "pub open spec fn apply_short_flags(",
        "pub open spec fn apply_short_flags(",
        "pub open spec fn sort_scan(",
        "pub open spec fn args_are_literal(",
        "pub open spec fn literal_prefix(",
        "pub open spec fn try_lower_sort_spec(",
        "pub proof fn scan_laws(",
        "pub proof fn accepted_args_are_literal(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_sort")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_sort_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_sort_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_sort.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_sort_spec.rs matches the real"
          " text_ops.rs::try_lower_sort")
    return 0


if __name__ == "__main__":
    sys.exit(main())
