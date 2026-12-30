#!/usr/bin/env python3
"""Regeneration guard for try_lower_pipeline_spec.rs.

The proof `try_lower_pipeline_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_pipeline`,
`stage_cmd`, and `stage_keeps_text`:

  * `try_lower_pipeline` extracts an Arrow body from EVERY stage and refuses
    on the first non-Arrow stage, then delegates to
    `try_lower_chain(&bodies, stmt_level)`.
  * `stage_cmd` accepts only a one-statement body that is an `exec`/`builtin`
    call with `[Str(name), Array(args)]`.
  * `stage_keeps_text` is the exact eight-name allowlist.

This script re-extracts the three functions from the SOURCE and checks that
the shapes, order, allowlist and delegation are still present:

  * the body vector, the Arrow arm, the refusal arm,
  * the final `try_lower_chain(&bodies, stmt_level)` call,
  * the single-statement `exec`/`builtin` pattern and the
    `[Str(name), Array(a)]` argument pattern,
  * the exact `matches!(cmd, ...)` allowlist.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_pipeline_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_pipeline_spec.rs"

# try_lower_pipeline anchors, in source order.
PIPELINE_ANCHORS = [
    ("body vector", "let mut bodies: Vec<Vec<IrStmt>> = Vec::with_capacity(stages.len());"),
    ("stage loop", "for s in stages {"),
    ("stage match", "match s {"),
    ("arrow arm", "IrExpr::Arrow(body) => bodies.push(body.clone()),"),
    ("refusal arm", "_ => return None,"),
    ("chain delegation", "try_lower_chain(&bodies, stmt_level)"),
]

# stage_cmd anchors, in source order.
STAGE_CMD_ANCHORS = [
    ("single exec call arm",
     '[IrStmt::Expr(IrExpr::Call { func, args })] if func == "exec" || func == "builtin" =>'),
    ("argv shape", "if let [IrExpr::Str(name, _), IrExpr::Array(a)] = args.as_slice() {"),
    ("accepted tuple", "Some((name.clone(), a.clone()))"),
    ("argv refusal", "} else {"),
    ("body refusal", "_ => None,"),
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


def flatten(s: str) -> str:
    return re.sub(r"\s+", " ", s)


def check_anchors(body: str, anchors: list, fname: str) -> list:
    """Return a list of problems; empty means all anchors are present in order."""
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
            problems.append(f"{fname}/order: `{label}` is moved before an earlier rule")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Arg {",
        "pub enum Stmt {",
        "pub enum Stage {",
        "pub open spec fn stage_cmd_spec(",
        "pub open spec fn stage_keeps_text_spec(",
        "pub open spec fn is_arrow(",
        "pub open spec fn all_arrows(",
        "pub open spec fn try_lower_pipeline_spec(",
        "pub proof fn accepted_means_all_arrows(",
        "pub proof fn all_arrows_returns_chain(",
        "pub proof fn not_all_arrows_refuses(",
        "pub proof fn a_non_arrow_stage_refuses(",
        "pub proof fn chain_refusal_stays_refusal(",
        "pub proof fn stage_cmd_accepted_is_shell_call(",
        "pub proof fn stage_cmd_non_single_refuses(",
        "pub proof fn stage_cmd_other_refuses(",
        "pub proof fn stage_keeps_text_nonempty(",
        "pub proof fn pipeline_accepted_pins(",
        "pub proof fn pipeline_refusal_pins(",
        "pub proof fn stage_cmd_accepted_pins(",
        "pub proof fn stage_cmd_refusal_pins(",
        "pub proof fn stage_keeps_text_accepted_pins(",
        "pub proof fn stage_keeps_text_refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    pipeline = extract_fn(src, "try_lower_pipeline")
    stage_cmd = extract_fn(src, "stage_cmd")
    keeps = extract_fn(src, "stage_keeps_text")

    problems = []
    problems += check_anchors(pipeline, PIPELINE_ANCHORS, "try_lower_pipeline")
    problems += check_anchors(stage_cmd, STAGE_CMD_ANCHORS, "stage_cmd")

    # try_lower_pipeline must end by delegating to try_lower_chain.
    if not flatten(pipeline.rstrip()).endswith("try_lower_chain(&bodies, stmt_level) }"):
        problems.append("try_lower_pipeline/final: no longer ends with try_lower_chain(&bodies, stmt_level)")

    # stage_cmd must have the `_ => None,` arm last.
    if not flatten(stage_cmd.rstrip()).endswith("_ => None, } }"):
        problems.append("stage_cmd/final: no longer ends with `_ => None,`")

    # stage_keeps_text must be exactly the matches! allowlist.
    if flatten(keeps).strip() != (
        'fn stage_keeps_text(cmd: &str) -> bool { '
        'matches!(cmd, "tr" | "sed" | "sort" | "uniq" | "head" | "tail" | "cut" | "xargs") }'
    ):
        problems.append("stage_keeps_text/body: no longer exactly the eight-name matches! allowlist")

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: try_lower_pipeline_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::try_lower_pipeline / stage_cmd /"
              " stage_keeps_text:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: try_lower_pipeline_spec.rs matches the real"
          " text_ops.rs::try_lower_pipeline, stage_cmd and stage_keeps_text")
    return 0


if __name__ == "__main__":
    sys.exit(main())
