#!/usr/bin/env python3
"""Regeneration guard for try_lower_sed_spec.rs.

The proof `try_lower_sed_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_sed`: which `sed` shapes it
accepts (the first qualifying `s/PAT/REP[/FLAGS]` word with flags made only
of `g` and `i`, including the empty flag tail) and which it refuses (no
qualifying `s/` word, fewer than two parts, or any other flag character
including digits, `p`, `w`, `N`).

This script re-extracts `try_lower_sed` from the SOURCE and checks that the
shapes and order the proof relies on are still present:

  * the literal extraction (`IrExpr::Str` and a single-literal
    `Interpolate`),
  * the scan loop and the `strip_prefix("s/")` guard,
  * the `split('/')` call and the `parts.len() >= 2` guard,
  * `pattern = parts[0]`, `replacement = parts[1]`, and
    `flags = parts.get(2).copied().unwrap_or("")`,
  * the `only g/i` refusal and the digit refusal, in that order,
  * the `Substitute` node with `global: flags.contains('g')` and
    `ignore_case: flags.contains('i')`,
  * the final `None`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_sed_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_sed_spec.rs"

# The refusal/acceptance anchors, as (label, whitespace-ignored source text).
ANCHORS = [
    ("literal extraction", "IrExpr::Str(s, _) => Some(s.as_str()),"),
    ("interpolate single", "IrExpr::Interpolate(parts) if parts.len() == 1 => {"),
    ("interpolate literal", "InterpPart::Lit(s) => Some(s.as_str()),"),
    ("collect", "}).collect();"),
    ("scan loop", "for arg in &args_str {"),
    ("s/ prefix", 'if let Some(rest) = arg.strip_prefix("s/") {'),
    ("split slash", "let parts: Vec<&str> = rest.split('/').collect();"),
    ("two parts guard", "if parts.len() >= 2 {"),
    ("pattern", "let pattern = parts[0].to_string();"),
    ("replacement", "let replacement = parts[1].to_string();"),
    ("flags tail", 'let flags = parts.get(2).copied().unwrap_or("");'),
    ("only g/i refusal", "if flags.chars().any(|c| !matches!(c, 'g' | 'i')) {"),
    ("digit refusal", "if flags.chars().any(|c| c.is_ascii_digit()) {"),
    ("substitute node", "return Some(IrExpr::Ext(Box::new(Substitute {"),
    ("global flag", "global: flags.contains('g'),"),
    ("ignore case flag", "ignore_case: flags.contains('i'),"),
]

ORDER = [
    "literal extraction",
    "interpolate single",
    "interpolate literal",
    "collect",
    "scan loop",
    "s/ prefix",
    "split slash",
    "two parts guard",
    "pattern",
    "replacement",
    "flags tail",
    "only g/i refusal",
    "digit refusal",
    "substitute node",
    "global flag",
    "ignore case flag",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    b = src.index(")", i)
    b = src.index("{", b)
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
    # The two flag refusals are `return None` checks before the node; the
    # source also ends with None after the loop. Check the final None is
    # after the Substitute node.
    node_pos = flat.find(by_label["substitute node"])
    tail = flat[node_pos:]
    if "None" not in tail:
        problems.append("final none: source no longer ends with None after the Substitute node")
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub open spec fn ok_flag(",
        "pub open spec fn flags_ok(",
        "pub open spec fn filtered(",
        "pub open spec fn first_char(",
        "pub open spec fn split_slash_from(",
        "pub open spec fn split_slash(",
        "pub open spec fn starts_with_s_slash(",
        "pub open spec fn rest_after_s_slash(",
        "pub open spec fn sed_arg_has_parts(",
        "pub open spec fn sed_arg_flags(",
        "pub open spec fn sed_arg_ok(",
        "pub open spec fn try_sed_in(",
        "pub open spec fn try_lower_sed_spec(",
        "pub proof fn accepted_shape(",
        "pub proof fn accepted_has_substitute_at(",
        "pub proof fn accepted_has_substitute(",
        "pub proof fn bad_flag_refuses(",
        "pub proof fn refused_by_one_char(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_sed")
    problems = check_source(body)
    if problems:
        print("FAIL: try_lower_sed_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_sed_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_sed.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_sed_spec.rs matches the real"
          " text_ops.rs::try_lower_sed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
