#!/usr/bin/env python3
"""Regeneration guard for subshell_isolation_spec.rs.

The proof `subshell_isolation_spec.rs` specifies the REAL subshell scope
isolation block at the top of `sh2perl/src/transforms/text_ops.rs::lower_stmt`:
snapshot every scalar written inside `Subshell(body)` into fresh `__sv{k}_{i}`
temps, run the body, restore the saved values, and replace the statement with
the resulting `Block`.

This script re-extracts `lower_stmt` from the SOURCE and checks that the
guards, names, ordering and counter calls the proof relies on are still
present:

  * the `emit` guard and `Subshell(body)` match;
  * `collect_scalar_writes(body, &mut written)` and the `"__"` prefix refusal;
  * `written.sort()`, `written.dedup()`, then `let k = next_seq()`;
  * the save loop: `__sv{}_{}` temp name, `expr: IrExpr::Var(v.clone(), None)`;
  * `out_stmts.extend(body.iter().cloned())`;
  * the restore loop: target `v.clone()`, expr `format!("__sv{}_{}", k, i)`;
  * `*stmt = IrStmt::Block(out_stmts);`, the second `next_seq();`, `return;`.

It also checks required model fragments in the proof file.

Usage: python3 gen_subshell_isolation_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "subshell_isolation_spec.rs"

# Anchors in source order inside the isolation block of lower_stmt.
ANCHORS = [
    ("fn signature",
     "fn lower_stmt(stmt: &mut IrStmt, emit: bool, arrays: &std::collections::HashSet<String>) {"),
    ("emit guard", "if emit {"),
    ("subshell match", "if let IrStmt::Subshell(body) = stmt {"),
    ("written init", "let mut written: Vec<String> = Vec::new();"),
    ("collect call",
     "let supported = collect_scalar_writes(body, &mut written)"),
    ("reserved prefix guard",
     '&& !written.iter().any(|v| v.starts_with("__"));'),
    ("supported guard", "if supported {"),
    ("sort", "written.sort();"),
    ("dedup", "written.dedup();"),
    ("fresh counter", "let k = next_seq();"),
    ("out init", "let mut out_stmts: Vec<IrStmt> = Vec::new();"),
    ("save temp name", 'var: format!("__sv{}_{}", k, i),'),
    ("save value", "expr: IrExpr::Var(v.clone(), None),"),
    ("body append", "out_stmts.extend(body.iter().cloned());"),
    ("restore comment", "// restore"),
    ("restore target", "var: v.clone(), sigil: None, indices: vec![] }],"),
    ("restore value",
     'expr: IrExpr::Var(format!("__sv{}_{}", k, i), None),'),
    ("block replace", "*stmt = IrStmt::Block(out_stmts);"),
    ("second counter", "next_seq();"),
    ("early return", "return;"),
]

SPEC_TYPES = ["Shape", "Emitted", "Result"]
SPEC_FUNCS = [
    "starts_double_underscore", "any_reserved_from", "any_reserved",
    "digit", "decimal_rec", "temp_name", "supported", "is_subshell",
    "body_of", "next_seq_calls", "out_len", "emitted_at", "out_stmts",
    "isolation_result", "str_le", "all_in", "all_in_rev", "no_dups",
    "sorted_nondec", "norm_ok",
]
PROOF_FUNCS = [
    "supported_iff", "accepted_result_is_block", "unsupported_unchanged",
    "accepted_consumes_two_seq", "accepted_save_index", "accepted_body_index",
    "accepted_restore_index", "temp_name_reserved",
    "reserved_in_written_implies_any", "temps_never_collide_with_user_names",
    "pins_temp_name", "pin_norm_ab", "pin_norm_empty", "pin_norm_identity",
    "pin_accepted_shape", "pin_empty_written", "pin_empty_body",
    "pin_non_reserved_names", "pins_refused", "pins_accepted",
]


def extract_fn(src: str, name: str) -> str:
    """Return the text of `fn <name>(...) ... { ... }` (brace-matched)."""
    i = src.index(f"fn {name}(")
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


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "lower_stmt")
    flat = flatten(body)

    problems = []
    by_label = {}
    for label, needle in ANCHORS:
        fneedle = flatten(needle)
        by_label[label] = fneedle
        if fneedle not in flat:
            problems.append(f"lower_stmt/{label}: source no longer has `{needle}`")
    if not problems:
        last = -1
        for label, _ in ANCHORS:
            pos = flat.find(by_label[label], last + 1)
            if pos < 0:
                problems.append(
                    f"lower_stmt/order: `{label}` is missing or moved before an earlier arm"
                )
                break
            last = pos

    # The isolation block is the first thing in lower_stmt (before the
    # construct-normalisation section).
    if flat.find("// ── SUBSHELL SCOPE ISOLATION"):
        iso_pos = flat.find("// ── SUBSHELL SCOPE ISOLATION")
        norm_pos = flat.find("// ── construct normalisations")
        if norm_pos >= 0 and not (iso_pos < norm_pos):
            problems.append(
                "lower_stmt/position: the subshell isolation block moved after construct normalisations"
            )

    proof = PROOF.read_text()
    fragments = (
        [f"pub enum {name} {{" for name in SPEC_TYPES]
        + [f"pub open spec fn {name}(" for name in SPEC_FUNCS]
        + [f"pub proof fn {name}(" for name in PROOF_FUNCS]
    )
    missing = [frag for frag in fragments if frag not in proof]
    if missing:
        problems.append("proof is missing model fragments: " + ", ".join(missing))

    if problems:
        print(
            "FAIL: subshell_isolation_spec.rs is out of sync with the real"
            " src/transforms/text_ops.rs::lower_stmt (subshell isolation):"
        )
        for p in problems:
            print(" ", p)
        return 1

    print(
        "OK: subshell_isolation_spec.rs matches the real"
        " text_ops.rs::lower_stmt subshell isolation block"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
