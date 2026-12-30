#!/usr/bin/env python3
"""Regeneration guard for offered_transform_spec.rs.

The proof `offered_transform_spec.rs` specifies the REAL
`sh2perl/src/transforms/text_ops.rs::offered`, `first_unoffered`, and the
gate/restore logic of `transform`.

This script re-extracts the three functions from the SOURCE and checks that
the shapes, guards and order the proof relies on are still present:

  * `offered`:
      - reads SH2_TRANSFORMS (default empty),
      - accepts when `enabled.split(',').any(|s| s.trim() == "text-ops")`,
      - otherwise `target()` None accepts and Some(t) checks
        `node_manifest(&t).contains(&tag)`.
  * `first_unoffered`:
      - scans the Debug string with `match_indices("Ext(")`,
      - trims leading whitespace after `Ext(`,
      - reads alphanumeric/underscore chars with `take_while`,
      - skips empty names (`continue`),
      - returns the first name where `!offered(&name)`,
      - final fallback `None`.
  * `transform`:
      - reads SH2_TRANSFORMS and computes `opted_in` with the same
        comma/trim test,
      - computes `manifest_offer` from target rs/rust,
      - returns false when neither holds,
      - keeps `before`, clones each statement (`keep`), lowers it,
        restores `*stmt = keep` when `first_unoffered(stmt)` is Some,
      - reads `after` and returns `after > before`.

If any of those moves or changes order, the proof and the source have
drifted and this fails until the proof is regenerated.

Usage: python3 gen_offered_transform_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "offered_transform_spec.rs"

OFFERED_ANCHORS = [
    ("fn signature", "fn offered(tag: &str) -> bool {"),
    ("env read",
     'let enabled = std::env::var("SH2_TRANSFORMS").unwrap_or_default();'),
    ("split trim opt-in",
     "if enabled.split(',').any(|s| s.trim() == \"text-ops\") {"),
    ("opt-in true", "return true;"),
    ("unset target", "None => true,"),
    ("manifest contains",
     "Some(t) => crate::transforms::planner::node_manifest(&t).contains(&tag),"),
]

FIRST_UNOFFERED_ANCHORS = [
    ("fn signature",
     "fn first_unoffered(stmt: &IrStmt) -> Option<String> {"),
    ("debug format", 'let dbg = format!("{:?}", stmt);'),
    ("ext scan", 'for (i, _) in dbg.match_indices("Ext(") {'),
    ("rest trim", 'let rest = dbg[i + "Ext(".len()..].trim_start();'),
    ("name chars",
     ".take_while(|c| c.is_alphanumeric() || *c == '_')"),
    ("empty skip", "if name.is_empty() {"),
    ("continue skip", "continue;"),
    ("offered check", "if !offered(&name) {"),
    ("return name", "return Some(name);"),
    ("fallback none", "None }"),
]

TRANSFORM_ANCHORS = [
    ("fn signature",
     "fn transform(stmts: &mut Vec<IrStmt>) -> bool {"),
    ("env read",
     'let enabled = std::env::var("SH2_TRANSFORMS").unwrap_or_default();'),
    ("opted_in",
     "let opted_in = enabled.split(',').any(|s| s.trim() == \"text-ops\");"),
    ("manifest_offer", "let manifest_offer = matches!("),
    ("rust targets", 'Some("rs") | Some("rust")'),
    ("early gate", "if !opted_in && !manifest_offer {"),
    ("return false", "return false;"),
    ("before counter", "let before = LIFT_COUNT.with(|c| c.get());"),
    ("keep clone", "let keep = stmt.clone();"),
    ("lower call", "lower_stmt(stmt, true, &arrays);"),
    ("first unoffered", "if let Some(tag) = first_unoffered(stmt) {"),
    ("restore", "*stmt = keep;"),
    ("after counter", "let after = LIFT_COUNT.with(|c| c.get());"),
    ("return comparison", "after > before"),
]

SPEC_FRAGMENTS = [
    "pub open spec fn text_ops_lit(",
    "pub open spec fn trimmed_is_text_ops(",
    "pub open spec fn any_part(",
    "pub open spec fn opt_in(",
    "pub open spec fn manifest_contains(",
    "pub enum Target {",
    "pub open spec fn offered_spec(",
    "pub proof fn offered_iff(",
    "pub struct ScannedTag {",
    "pub open spec fn scan_first(",
    "pub open spec fn first_unoffered_scan(",
    "pub open spec fn all_offered_range(",
    "pub proof fn scan_finds_first_unoffered(",
    "pub proof fn scan_none_iff_all_offered(",
    "pub proof fn scan_some_is_unoffered(",
    "pub open spec fn target_is_rust(",
    "pub open spec fn transform_gate(",
    "pub struct StmtModel {",
    "pub open spec fn out_of(",
    "pub open spec fn out_i(",
    "pub open spec fn total_ticks(",
    "pub open spec fn transform_ret(",
    "pub proof fn closed_gate_returns_false(",
    "pub proof fn closed_gate_keeps_original(",
    "pub proof fn unoffered_rewrite_restores(",
    "pub proof fn offered_rewrite_is_kept(",
    "pub proof fn no_ticks_returns_false(",
    "pub proof fn any_tick_returns_true(",
    "pub proof fn opt_in_accepted_pins(",
    "pub proof fn opt_in_refused_pins(",
    "pub proof fn offered_pins(",
    "pub proof fn first_unoffered_pins(",
    "pub proof fn transform_gate_pins(",
    "pub proof fn transform_restore_pins(",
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


def check_source(body: str, anchors: list, fname: str) -> list:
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
                f"{fname}/order: `{label}` is missing or moved"
            )
            break
        last = pos
    return problems


def main() -> int:
    src = SRC.read_text()
    offered = extract_fn(src, "offered")
    first = extract_fn(src, "first_unoffered")
    transform = extract_fn(src, "transform")
    problems = check_source(offered, OFFERED_ANCHORS, "offered")
    problems += check_source(first, FIRST_UNOFFERED_ANCHORS, "first_unoffered")
    problems += check_source(transform, TRANSFORM_ANCHORS, "transform")

    proof = PROOF.read_text()
    missing = [frag for frag in SPEC_FRAGMENTS if frag not in proof]
    if missing:
        problems.append("proof is missing spec fragments: " + ", ".join(missing))

    if problems:
        print("FAIL: offered_transform_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::offered / first_unoffered /"
              " transform:")
        for p in problems:
            print(" ", p)
        return 1

    print("OK: offered_transform_spec.rs matches the real text_ops.rs::offered /"
          " first_unoffered / transform")
    return 0


if __name__ == "__main__":
    sys.exit(main())
