#!/usr/bin/env python3
"""Regeneration guard for lower_text_cmd_spec.rs.

The proof `lower_text_cmd_spec.rs` specifies the guard/dispatch matrix of the
REAL `sh2perl/src/transforms/text_ops.rs::lower_text_cmd`:

  * cut and sed require `single_line_literal`;
  * tr, head, tail require `trailing_newline`;
  * grep requires `!stmt_level`;
  * wc, xargs, sort, uniq have no guard (xargs receives `is_literal`);
  * unknown commands return None.

This script re-extracts `lower_text_cmd` from the source and checks the
anchors in their exact dispatch order, then checks the required spec
fragments in the proof.

Usage: python3 gen_lower_text_cmd_spec.py   (exit 0 = in sync, 1 = drifted)
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent  # sh2perl/
SRC = ROOT / "src/transforms/text_ops.rs"
PROOF = pathlib.Path(__file__).resolve().parent / "lower_text_cmd_spec.rs"

ANCHORS = [
    ("single_line_literal",
     "let single_line_literal = is_literal && matches!(&text, IrExpr::Str(t, _) if !t.contains('\\n'));"),
    ("cut arm", '"cut" if single_line_literal => try_lower_cut(text, cmd_args),'),
    ("tr arm", '"tr" if trailing_newline => try_lower_tr(text, cmd_args),'),
    ("head arm", '"head" if trailing_newline => try_lower_head_tail(text, trailing_newline, cmd_args, false),'),
    ("tail arm", '"tail" if trailing_newline => try_lower_head_tail(text, trailing_newline, cmd_args, true),'),
    ("wc arm", '"wc" => try_lower_wc(text, trailing_newline, cmd_args),'),
    ("sed arm", '"sed" if single_line_literal => try_lower_sed(text, cmd_args),'),
    ("grep arm", '"grep" if !stmt_level => try_lower_grep(text, cmd_args),'),
    ("xargs arm", '"xargs" => try_lower_xargs(text, cmd_args, is_literal),'),
    ("sort arm", '"sort" => try_lower_sort(text, cmd_args),'),
    ("uniq arm", '"uniq" => try_lower_uniq(text, cmd_args),'),
    ("default arm", "_ => None,"),
]

ORDER = [label for label, _ in ANCHORS]

STRUCT_ANCHORS = [
    ("struct TextSource", "struct TextSource {"),
    ("text field", "text: IrExpr,"),
    ("trailing_newline field", "trailing_newline: bool,"),
    ("is_literal field", "is_literal: bool,"),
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


def extract_struct(src: str, name: str) -> str:
    i = src.index(f"struct {name} {{")
    depth = 0
    for j in range(src.index("{", i), len(src)):
        if src[j] == "{":
            depth += 1
        elif src[j] == "}":
            depth -= 1
            if depth == 0:
                return src[i:j + 1]
    raise SystemExit(f"could not brace-match struct {name}")


def check_anchors(flat: str, anchors: list) -> list:
    problems = []
    for label, needle in anchors:
        if re.sub(r"\s+", " ", needle) not in flat:
            problems.append(f"{label}: source no longer has `{needle}`")
    if problems:
        return problems
    by_label = {label: re.sub(r"\s+", " ", needle) for label, needle in anchors}
    last = -1
    for label in [label for label, _ in anchors]:
        pos = flat.find(by_label[label], last + 1)
        if pos < 0:
            problems.append(f"order: `{label}` is missing or moved before an earlier arm")
            break
        last = pos
    return problems


def spec_fragments() -> list:
    return [
        "pub open spec fn single_line_literal(",
        "pub open spec fn known_cmd(",
        "pub open spec fn lower_text_cmd_spec(",
        "pub proof fn accepted_cut_implies_single_line(",
        "pub proof fn accepted_sed_implies_single_line(",
        "pub proof fn accepted_newline_cmds_imply_newline(",
        "pub proof fn accepted_grep_implies_not_stmt_level(",
        "pub proof fn accepted_unguarded_cmds(",
        "pub proof fn unknown_never_accepted(",
        "pub proof fn failed_guard_refuses(",
        "pub proof fn accepted_pins(",
        "pub proof fn refusal_pins(",
    ]


def main() -> int:
    src = SRC.read_text()
    body = extract_fn(src, "lower_text_cmd")
    struct_body = extract_struct(src, "TextSource")
    problems = check_anchors(re.sub(r"\s+", " ", body), ANCHORS)
    problems += check_anchors(re.sub(r"\s+", " ", struct_body), STRUCT_ANCHORS)
    if problems:
        print("FAIL: lower_text_cmd_spec.rs guard: source drifted:")
        for p in problems:
            print(" ", p)
        return 1

    proof = PROOF.read_text()
    missing = [frag for frag in spec_fragments() if frag not in proof]
    if missing:
        print("FAIL: lower_text_cmd_spec.rs is out of sync with the real"
              " src/transforms/text_ops.rs::lower_text_cmd.")
        print("--- missing spec fragments ---")
        for m in missing:
            print(" ", m)
        return 1

    print("OK: lower_text_cmd_spec.rs matches the real"
          " text_ops.rs::lower_text_cmd")
    return 0


if __name__ == "__main__":
    sys.exit(main())
