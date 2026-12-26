#!/usr/bin/env python3
"""Regeneration guard for try_lower_chain_spec.rs.

The proof `try_lower_chain_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_chain` plus its helpers
`stage_cmd`, `stage_keeps_text`, and `sed_is_line_structured`:

  * fewer than 2 stages refuses;
  * exactly 2 stages delegates to `try_lower_pipeline_bodies`;
  * for 3+ stages: stage 1 must produce text, every stage must parse as a
    single `exec`/`builtin` `[Str(name), Array(args)]` call, intermediates
    must be in the `stage_keeps_text` allowlist, every helper must succeed,
    only the last stage gets `stmt_level`, and the literal flag is
    `line_structured || previous` with intermediates resetting it to false.

This script re-extracts those functions from the SOURCE and checks the
shapes/order the proof relies on, then checks the required spec fragments.

Usage: python3 gen_try_lower_chain_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_chain_spec.rs"

# (function, [(label, whitespace-ignored source text), ...]) in source order.
GROUPS = [
    ("try_lower_chain", [
        ("length guard", "if bodies.len() < 2 {"),
        ("short refusal", "return None;"),
        ("two-stage delegation", "if bodies.len() == 2 { return try_lower_pipeline_bodies(&bodies[0], &bodies[1], stmt_level); }"),
        ("stage count", "let n = bodies.len();"),
        ("stage 1 text", "let mut src = extract_text_from_stage(&bodies[0])?;"),
        ("stage loop", "for (i, body) in bodies.iter().enumerate().skip(1) {"),
        ("last flag", "let last = i + 1 == n;"),
        ("stage command", "let (cmd_name, cmd_args) = stage_cmd(body)?;"),
        ("intermediate allowlist", "if !last && !stage_keeps_text(&cmd_name) { return None; }"),
        ("line structured", 'let line_structured = matches!(cmd_name.as_str(), "sort" | "uniq") || (cmd_name == "sed" && sed_is_line_structured(&cmd_args));'),
        ("literal propagation", "is_literal: line_structured || src.is_literal,"),
        ("helper call", "let value = lower_text_cmd(source, &cmd_name, &cmd_args, last && stmt_level)?;"),
        ("last return", "if last { return Some((value, false)); }"),
        ("intermediate literal reset", "is_literal: false,"),
        ("fallthrough none", "None"),
    ]),
    ("stage_cmd", [
        ("single call shape", '[IrStmt::Expr(IrExpr::Call { func, args })] if func == "exec" || func == "builtin" => {'),
        ("name array args", "if let [IrExpr::Str(name, _), IrExpr::Array(a)] = args.as_slice() {"),
        ("stage result", "Some((name.clone(), a.clone()))"),
        ("none fallback", "None"),
    ]),
    ("stage_keeps_text", [
        ("allowlist", 'matches!(cmd, "tr" | "sed" | "sort" | "uniq" | "head" | "tail" | "cut" | "xargs")'),
    ]),
    ("sed_is_line_structured", [
        ("literal arg", "if let IrExpr::Str(s, _) = a {"),
        ("quiet forms", 'if s == "-n" || s == "--quiet" || s == "--silent" {'),
        ("quiet refusal", "return false;"),
        ("substitution form", 'if s.starts_with("s/") {'),
        ("flags tail", "let flags = s.rsplit('/').next().unwrap_or(\"\");"),
        ("p flag test", "if flags.chars().any(|c| c == 'p') {"),
        ("p refusal", "return false;"),
        ("default true", "true"),
    ]),
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # Find the opening brace after the parameter list / return type, but
    # stop before a `{` that belongs to a called closure? Signatures here
    # have no braces before the body, so the first `{` after `)` is right.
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
    return re.sub(r"\s+", " ", s).strip()


def check_group(body: str, anchors: list) -> list:
    flat = norm(body)
    problems = []
    for label, needle in anchors:
        if norm(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    last = -1
    for label, needle in anchors:
        pos = flat.find(norm(needle), last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier rule")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    return [
        "pub open spec fn stage_keeps_text_cmd(",
        "pub open spec fn starts_s_slash(",
        "pub open spec fn last_slash_scan(",
        "pub open spec fn has_p_from(",
        "pub open spec fn sed_flags_have_p(",
        "pub open spec fn sed_is_line_structured_args(",
        "pub open spec fn stage_line_structured(",
        "pub open spec fn all_stages_parsed(",
        "pub open spec fn intermediates_keep_text(",
        "pub open spec fn helper_accepts_stage(",
        "pub open spec fn all_helpers_ok(",
        "pub open spec fn chain_literal(",
        "pub open spec fn try_lower_chain_spec(",
        "pub proof fn short_chain_refuses(",
        "pub proof fn two_stage_delegates(",
        "pub proof fn accepted_implies_stage1_ok(",
        "pub proof fn accepted_implies_parsed(",
        "pub proof fn accepted_implies_intermediates_keep_text(",
        "pub proof fn accepted_implies_helpers_ok(",
        "pub proof fn stage1_refuses(",
        "pub proof fn parse_refuses(",
        "pub proof fn non_text_intermediate_refuses(",
        "pub proof fn helper_refuses(",
        "pub proof fn chain_literal_false_from_any(",
        "pub proof fn final_source_literal_law(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
        "pub proof fn structured_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    problems = []
    for fn_name, anchors in GROUPS:
        try:
            body = extract_fn(src, fn_name)
        except ValueError:
            problems.append(f"missing function `{fn_name}`")
            continue
        for p in check_group(body, anchors):
            problems.append(f"{fn_name}: {p}")
    if problems:
        print("FAIL: try_lower_chain_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: try_lower_chain_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_chain.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: try_lower_chain_spec.rs matches the real"
          " text_ops.rs::try_lower_chain")
    return 0


if __name__ == "__main__":
    sys.exit(main())
