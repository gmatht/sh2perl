#!/usr/bin/env python3
"""Regeneration guard for try_reduce_capture_assign_spec.rs.

The proof `try_reduce_capture_assign_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_reduce_capture_assign`: its four
rewrite arms, their order, their helper guards, and the exact STATUS0
allowlist.

This script re-extracts the function from the SOURCE and checks that the
shapes, order, and guards the proof relies on are still present:

  * arm 1 bare find: `find` name check, `parse_find_args`, `WalkDir`,
    `NewlineStrip`;
  * arm 2 here-doc/here-string: `func != "pipeline"` early return, the
    fd0/mode/target scan, BOTH `herestring` and `heredoc` modes in the
    condition, the recorded-but-unchecked `here_is_herestring`, and the
    `try_lower_command` call plus status-0 block;
  * the generic pipeline peek (`Capture { native: false }`, single
    `pipeline` call, two-element `Array(st)`), and its position after arm 2;
  * arm 3 find|wc: `find_wc` predicate, the `wc -l` one-argument check,
    `parse_find_args`, `walk_dir_count`, and the trailing-`Output` swap;
  * arm 4 text pipeline: `extract_text_from_stage(stage_bodies[0])?`,
    the stage-1 exec/builtin `[Str(name), Array(args)]` shape, the exact
    `STATUS0` array of seven names, and `lower_text_cmd(..., true)?`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_reduce_capture_assign_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_reduce_capture_assign_spec.rs"

ANCHORS = [
    # arm 1: bare find
    ("bare find name", 'if n == "find" {'),
    ("bare find parse", "if let Some((path, tf, md, nf)) = parse_find_args(fa) {"),
    ("bare find walkdir", "IrStmt::Ext(Box::new(WalkDir {"),
    ("bare find newline strip", "expr: IrExpr::Ext(Box::new(NewlineStrip {"),
    # arm 2: here-doc / here-string
    ("heredoc pipeline guard", 'if func != "pipeline" {'),
    ("heredoc mode field", '"mode" => {'),
    ("heredoc both modes", 'if m == "herestring" || m == "heredoc" {'),
    ("heredoc herestring flag", 'here_is_herestring = m == "herestring";'),
    ("heredoc fd0 and mode", "if fd0 && is_herestring {"),
    ("heredoc command lower", "try_lower_command(text_ir.clone(), cmd_name, cmd_args)"),
    # generic peek
    ("generic assign peek", "let (targets, asm, stages) = match stmt {"),
    ("generic capture native", "IrExpr::Capture { expr: ci, native: false } => ci.as_ref(),"),
    ("generic pipeline call", 'IrExpr::Call { func, args } if func == "pipeline" => {'),
    ("generic two stages", "[IrExpr::Array(st)] if st.len() == 2 => st.as_slice(),"),
    # arm 3: find | wc -l
    ("find_wc predicate", "let find_wc = stage_bodies.len() == 2"),
    ("find_wc wc name", 'if n2 == "wc"'),
    ("find_wc -l", 'matches!(&wa[0], IrExpr::Str(f, _) if f.as_str() == "-l")'),
    ("find_wc parse", "if let Some((path, tf, md, nf)) = parse_find_args(fa) {"),
    ("find_wc walk count", "let mut block = walk_dir_count("),
    ("find_wc output swap", "if let Some(IrStmt::Output { value, .. }) = stmts.last_mut() {"),
    # arm 4: text pipeline
    ("text extract", "let text = extract_text_from_stage(stage_bodies[0])?;"),
    ("stage1 shell", 'if func == "exec" || func == "builtin" => {'),
    ("stage1 argv shape", "[IrExpr::Str(n, _), IrExpr::Array(a)] => (n.as_str(), a.as_slice()),"),
    ("status0 allowlist",
     'const STATUS0: [&str; 7] = ["cut", "tr", "head", "tail", "wc", "xargs", "sed"];'),
    ("status0 contains", "if !STATUS0.contains(&cmd_name) { return None; }"),
    ("text lower", "let value = lower_text_cmd(text, cmd_name, cmd_args, true)?;"),
]



def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
    # find the opening brace of the body after the parameter list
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


def flatten(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check_source(body: str) -> list:
    flat = flatten(body)
    problems = []
    for label, needle in ANCHORS:
        if flatten(needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: flatten(needle) for label, needle in ANCHORS}
    last = -1
    for label, _ in ANCHORS:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier branch")
            break
        last = pos
    # parse_find_args must be called twice: arm 1 and arm 3.
    if flat.count(by_label["bare find parse"]) < 2:
        problems.append("parse_find_args: expected calls in both bare-find and find|wc arms")
    return problems


def spec_fragments() -> list:
    return [
        "pub enum Shape {",
        "pub enum ReduceResult {",
        "pub struct Inputs {",
        "pub open spec fn status0_name(",
        "pub open spec fn try_reduce_capture_assign_spec(",
        "pub proof fn accepted_means_known_shape(",
        "pub proof fn accepted_bare_find_means(",
        "pub proof fn accepted_herestring_means(",
        "pub proof fn accepted_find_wc_means(",
        "pub proof fn accepted_text_pipeline_means(",
        "pub proof fn bare_find_guard_fail_refuses(",
        "pub proof fn herestring_guard_fail_refuses(",
        "pub proof fn find_wc_guard_fail_refuses(",
        "pub proof fn text_pipeline_guard_fail_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_reduce_capture_assign")
    problems = check_source(body)

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_reduce_capture_assign_spec.rs is out of sync with the"
              " real src/transforms/text_ops.rs::try_reduce_capture_assign:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_reduce_capture_assign_spec.rs matches the real"
          " text_ops.rs::try_reduce_capture_assign")
    return 0


if __name__ == "__main__":
    sys.exit(main())
