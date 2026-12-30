#!/usr/bin/env python3
"""Regeneration guard for try_lower_find_wc_spec.rs.

The proof `try_lower_find_wc_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::try_lower_find_wc` and its helper
`walk_dir_count`: which `find ARGS | wc -l` pipelines lower to a streaming
directory count and which keep the original command.

This script re-extracts the functions from the SOURCE and checks that the
shapes, guards and order the proof relies on are still present:

  * `walk_dir_count`: fresh sequence, `__lc{k}` counter and `__l{k}` walk
    variable, block order [Assign 0, Ext WalkDir, Output getVar newline],
    WalkDir fields (source, var, body, type_filter, name_filter, maxdepth),
  * `try_lower_find_wc`:
      - stage1 one `exec`/`builtin` call `find` with `[Str, Array]` shape,
      - stage2 exactly one `exec`/`builtin` call `wc -l` (one literal `-l`),
      - the `parse_find_args(a)?` call,
      - the `walk_dir_count(Str(path), tf, md.map(Int), nf)` result.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_try_lower_find_wc_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "try_lower_find_wc_spec.rs"

# ── try_lower_find_wc anchors ─────────────────────────────────────────
ANCHORS = [
    ("stage1 destructure",
     "let [IrStmt::Expr(IrExpr::Call { func, args })] = stage1 else { return None };"),
    ("stage1 shell call",
     'if !(func == "exec" || func == "builtin") { return None; }'),
    ("stage1 argv shape",
     "let [IrExpr::Str(n, _), IrExpr::Array(a)] = args.as_slice() else { return None };"),
    ("find name",
     'if n != "find" { return None; }'),
    ("wc stage2 call shape",
     "let wc_ok = matches!(stage2,\n"
     "        [IrStmt::Expr(IrExpr::Call { func, args })]\n"
     '            if (func == "exec" || func == "builtin")\n'
     "                && matches!(args.as_slice(),\n"
     '                    [IrExpr::Str(n, _), IrExpr::Array(wa)] if n == "wc" && wa.len() == 1\n'
     '                        && matches!(&wa[0], IrExpr::Str(f, _) if f.as_str() == "-l")));'),
    ("wc guard", "if !wc_ok { return None; }"),
    ("parse call", "let (path, tf, md, nf) = parse_find_args(a)?;"),
    ("walk call", "Some(walk_dir_count("),
    ("path construction", "IrExpr::Str(path, StrStyle::DoubleQuoted),"),
    ("type filter forwarded", "tf,"),
    ("maxdepth conversion", "md.map(IrExpr::Int),"),
    ("name filter forwarded", "nf,"),
]

# ── walk_dir_count anchors ────────────────────────────────────────────
WALK_ANCHORS = [
    ("fresh seq", "let k = next_seq();"),
    ("counter name", 'let cnt = format!("__lc{}", k);'),
    ("walk var name", 'let lv = format!("__l{}", k);'),
    ("increment expression", "IrStmt::Assign {"),
    ("increment target", "var: cnt.clone(), sigil: None, indices: vec![] }],"),
    ("increment add", "op: BinOpKind::Add,"),
    ("increment one", "rhs: Box::new(IrExpr::Int(1)),"),
    ("block start", "IrStmt::Block(vec!["),
    ("init zero target", "expr: IrExpr::Int(0),"),
    ("walkdir ext", "IrStmt::Ext(Box::new(WalkDir {"),
    ("walkdir source", "source,"),
    ("walkdir var", "var: lv,"),
    ("walkdir body", "body: vec![incr],"),
    ("walkdir type filter", "type_filter,"),
    ("walkdir name filter", "name_filter,"),
    ("walkdir maxdepth", "maxdepth: maxdepth.map(Box::new),"),
    ("output getVar", 'func: "getVar".to_string(),'),
    ("output counter", 'args: vec![IrExpr::Str(cnt, StrStyle::DoubleQuoted)],'),
    ("output newline", "newline: true,"),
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


def check(body: str, anchors: list, fname: str) -> list:
    flat = flatten(body)
    problems = []
    for label, needle in anchors:
        if flatten(needle) not in flat:
            problems.append(f"{fname}: {label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: flatten(needle) for label, needle in anchors}
    last = -1
    for label, _ in anchors:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(
                f"{fname}: order: `{label}` is missing or moved before an earlier branch"
            )
            break
        last = pos
    return problems


def spec_fragments() -> list:
    """Spec fragments the proof must contain, one per source rule."""
    return [
        "pub enum Arg {",
        "pub type Cmd =",
        "pub type FindParsed =",
        "pub enum WalkStep {",
        "pub type DirCount =",
        "pub open spec fn find_stage(",
        "pub open spec fn wc_l_stage(",
        "pub open spec fn accepted_scan(",
        "pub open spec fn walk_dir_count_spec(",
        "pub open spec fn try_lower_find_wc_spec(",
        "pub proof fn accepted_means_find_stage(",
        "pub proof fn accepted_means_wc_l(",
        "pub proof fn accepted_means_parse_ok(",
        "pub proof fn accepted_returns_walk(",
        "pub proof fn no_wc_l_refuses(",
        "pub proof fn no_find_stage_refuses(",
        "pub proof fn parse_refusal_refuses(",
        "pub proof fn accepted_iff(",
        "pub proof fn walk_emits_three_steps(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "try_lower_find_wc")
    walk = extract_fn(src, "walk_dir_count")
    problems = check(body, ANCHORS, "try_lower_find_wc")
    problems += check(walk, WALK_ANCHORS, "walk_dir_count")

    # The function must end with the walk_dir_count call and its closing.
    if not flatten(body).endswith(
        "Some(walk_dir_count( IrExpr::Str(path, StrStyle::DoubleQuoted), tf, "
        "md.map(IrExpr::Int), nf, )) }"
    ):
        problems.append(
            "final call: try_lower_find_wc no longer returns "
            "walk_dir_count(Str(path), tf, md.map(Int), nf)"
        )

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print(
            "FAIL: try_lower_find_wc_spec.rs is out of sync with the real"
            " src/transforms/text_ops.rs::try_lower_find_wc / walk_dir_count:"
        )
        for p in problems:
            print(" ", p)
        return 1

    print(
        "OK: try_lower_find_wc_spec.rs matches the real"
        " text_ops.rs::try_lower_find_wc and walk_dir_count"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
