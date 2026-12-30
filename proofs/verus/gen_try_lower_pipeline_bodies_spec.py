#!/usr/bin/env python3
"""Regeneration guard for try_lower_pipeline_bodies_spec.rs.

The proof `try_lower_pipeline_bodies_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_pipeline_bodies` together with
`sed_is_line_structured`: the stage-2 command shape, the `yes | head` repeat
branch tried before text extraction, the forced-literal rule for
line-structured commands (sort/uniq/sed), and the pass-through to
`lower_text_cmd`.

This script re-extracts both functions from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * stage 2 destructuring (`exec`/`builtin`, `[Str(name), Array(args)]`),
  * the `head` + `try_lower_yes_head` branch returning `(replacement, true)`
    BEFORE `extract_text_from_stage`,
  * `extract_text_from_stage(stage1_body)?`,
  * `line_structured` = sort | uniq | (sed && sed_is_line_structured),
  * the forced `TextSource { is_literal: true, ..source }` rewrite,
  * `lower_text_cmd(...).map(|e| (e, false))`,
  * `sed_is_line_structured`: the `-n`/`--quiet`/`--silent` refusal, the
    `s/` prefix check, the last-slash `rsplit('/')`, the `p` flag refusal and
    the final `true`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_pipeline_bodies_spec.py  (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_pipeline_bodies_spec.rs"

# try_lower_pipeline_bodies anchors, in source order.
ANCHORS = [
    ("stage2 destructure",
     'let (cmd_name, cmd_args) = match stage2_body {'),
    ("stage2 exec/builtin",
     '[IrStmt::Expr(IrExpr::Call { func, args })] if func == "exec" || func == "builtin" => {'),
    ("stage2 argv shape",
     "if let [IrExpr::Str(name, _), IrExpr::Array(a)] = args.as_slice() {"),
    ("stage2 refuse shape", "(name.as_str(), a.as_slice())"),
    ("stage2 refuse other", "return None;"),
    ("head branch start", 'if cmd_name == "head" {'),
    ("yes head call",
     "if let Some(replacement) = try_lower_yes_head(stage1_body, cmd_args) {"),
    ("yes head return", "return Some((replacement, true));"),
    ("extract text", "let source = extract_text_from_stage(stage1_body)?;"),
    ("line structured start",
     'let line_structured = matches!(cmd_name, "sort" | "uniq")'),
    ("sed line structured", '|| (cmd_name == "sed" && sed_is_line_structured(cmd_args));'),
    ("force literal", "TextSource { is_literal: true, ..source }"),
    ("lower call",
     "lower_text_cmd(source, cmd_name, cmd_args, stmt_level).map(|e| (e, false))"),
]

# sed_is_line_structured anchors, in source order.
SED_ANCHORS = [
    ("sed loop", "for a in args {"),
    ("sed string arm", "if let IrExpr::Str(s, _) = a {"),
    ("sed neg flags",
     'if s == "-n" || s == "--quiet" || s == "--silent" {'),
    ("sed neg return", "return false;"),
    ("sed subst prefix", 'if s.starts_with("s/") {'),
    ("sed last slash", "let flags = s.rsplit('/').next().unwrap_or(\"\");"),
    ("sed p flag", "if flags.chars().any(|c| c == 'p') {"),
    ("sed true", "true"),
]



def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # Find the opening brace of the body after the parameter list.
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


def flatten(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check(body: str, anchors: list, fname: str) -> list:
    flat = flatten(body)
    problems = []
    by_label = {}
    for label, needle in anchors:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"{fname}/{label}: source no longer has `{needle}`")
    if problems:
        return problems
    last = -1
    for label, _ in anchors:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(
                f"{fname}/{label}: moved before an earlier branch")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Arg {",
        "pub open spec fn starts_s_slash(",
        "pub open spec fn flags_have_p(",
        "pub open spec fn sed_arg_refuses(",
        "pub open spec fn sed_refuses_any(",
        "pub open spec fn sed_line_structured(",
        "pub open spec fn head_stage(",
        "pub open spec fn body_line_structured(",
        "pub open spec fn try_lower_pipeline_bodies_spec(",
        "pub proof fn repeat_means_head_and_yes(",
        "pub proof fn yes_head_succeeds_without_text_source(",
        "pub proof fn lower_means_stage2_text_and_lower(",
        "pub proof fn line_structured_forces_literal(",
        "pub proof fn other_command_passes_literal(",
        "pub proof fn refusal_keeps_command(",
        "pub proof fn sed_neg_flag_refuses(",
        "pub proof fn sed_p_flag_refuses(",
        "pub proof fn sed_non_strings_ignored(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_pipeline_bodies")
    sed = extract_fn(src, "sed_is_line_structured")
    problems = check(body, ANCHORS, "try_lower_pipeline_bodies")
    problems += check(sed, SED_ANCHORS, "sed_is_line_structured")

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_pipeline_bodies_spec.rs is out of sync with the"
              " real src/transforms/text_ops.rs::try_lower_pipeline_bodies /"
              " sed_is_line_structured:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_pipeline_bodies_spec.rs matches the real"
          " text_ops.rs::try_lower_pipeline_bodies and sed_is_line_structured")
    return 0


if __name__ == "__main__":
    sys.exit(main())
