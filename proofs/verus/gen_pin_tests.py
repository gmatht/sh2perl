#!/usr/bin/env python3
"""Generate `cargo test --lib` tests from a Verus manifest's `[pins]` rows.

Why this exists: a manifest row `pin P -> UNMIRRORED (no test)` records a
concrete witness that nothing executes. Such rows rot silently — the proof
can drift, the fold can regress, and the table still reads the same. This
script closes that loop for a pin family declared in a JSON spec:

    python3 proofs/verus/gen_pin_tests.py --emit   # write the Rust test module
    python3 proofs/verus/gen_pin_tests.py --run    # emit, run, and flip rows
    python3 proofs/verus/gen_pin_tests.py --check  # run only; never write

A pin is flipped to `MAPPED` (and its `exec` row to `: PASS`) ONLY when the
generated test actually passed under `cargo test --lib`; a MAPPED row whose
test is red is demoted back to UNMIRRORED. Nothing here guesses: if the spec
names a pin the manifest does not list, or the manifest lists a spec pin
twice, it fails instead of writing.

The generated tests call the REAL functions the proofs model, through a child
module of their own file, so a test cannot pass against a re-implementation.
Each spec entry also carries bash's answer for the same witness (`bash`); where
it differs from `expect`, the pin records a DIVERGENCE, exactly as the
line-mode pins do.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))

RUST_HELPERS = '''use super::*;

fn stage_of(cmd: &str, words: &[&str]) -> IrExpr {
    IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![st(cmd), IrExpr::Array(words.iter().map(|w| st(w)).collect())],
    })])
}

fn pipeline(producer: &str, pwords: &[&str], consumer: &str, cwords: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "pipeline".to_string(),
        args: vec![IrExpr::Array(vec![
            stage_of(producer, pwords),
            stage_of(consumer, cwords),
        ])],
    })
}

/// The printed text of a folded statement (`Output` blocks only).
fn printed(st: &IrStmt) -> Option<String> {
    let IrStmt::Block(items) = st else { return None };
    match items.first() {
        Some(IrStmt::Output { value: IrExpr::Str(s, _), .. }) => Some(s.clone()),
        _ => None,
    }
}

/// Whether a folded `Output` appends its own newline.
fn printed_newline(st: &IrStmt) -> Option<bool> {
    let IrStmt::Block(items) = st else { return None };
    match items.first() {
        Some(IrStmt::Output { newline, .. }) => Some(*newline),
        _ => None,
    }
}

/// The Perl snippet a `RawText` fold emits (the tr/sort/head cluster).
fn raw_text(st: &IrStmt) -> Option<String> {
    match st {
        IrStmt::RawText(s) => Some(s.clone()),
        _ => None,
    }
}
'''

STATUS_HELPERS = '''use super::*;
use crate::ir::{AsmSpec, AssignTarget, IrCaseClause, IrProgram, IrStmt, StrStyle};

fn st(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

fn program(stmts: Vec<IrStmt>) -> IrProgram {
    IrProgram {
        stmts,
        subs: vec![],
        imports: vec![],
        requires: vec![],
        var_types: vec![],
        var_const: vec![],
        var_lifetimes: vec![],
        var_nospace: vec![],
        stmt_lines: vec![],
        var_bash_env: vec![],
        var_lengths: vec![],
        var_storage: vec![],
    }
}

fn target(name: &str) -> AssignTarget {
    AssignTarget {
        var: name.to_string(),
        sigil: None,
        indices: vec![],
    }
}

// -- witness statements -------------------------------------------------

fn test_operand() -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "test".to_string(),
        args: vec![st("-z \\"$?\\"")],
    })
}

fn getvar_q() -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "getVar".to_string(),
        args: vec![st("?")],
    })
}

fn echo_hi() -> IrStmt {
    IrStmt::Output {
        value: st("hi"),
        newline: true,
        target: None,
    }
}

fn exit_bare() -> IrStmt {
    IrStmt::Exit(None)
}

fn exit_zero() -> IrStmt {
    IrStmt::Exit(Some(IrExpr::Int(0)))
}

fn assign_one() -> IrStmt {
    IrStmt::Assign {
        targets: vec![target("x")],
        expr: IrExpr::Int(1),
        asm: None,
    }
}

fn asm_assign() -> IrStmt {
    IrStmt::Assign {
        targets: vec![target("x")],
        expr: IrExpr::Int(1),
        asm: Some(AsmSpec {
            template: "myx".to_string(),
            volatile: false,
            outputs: vec![],
            inputs: vec![],
            clobbers: vec![],
        }),
    }
}

fn two_targets() -> IrStmt {
    IrStmt::Assign {
        targets: vec![target("x"), target("y")],
        expr: IrExpr::Int(1),
        asm: None,
    }
}

fn capture_assign() -> IrStmt {
    IrStmt::Assign {
        targets: vec![target("x")],
        expr: IrExpr::Call {
            func: "capture".to_string(),
            args: vec![],
        },
        asm: None,
    }
}

fn capture_body_read() -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "capture".to_string(),
        args: vec![IrExpr::Arrow(vec![test_operand()])],
    })
}

fn grep_matches() -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "grepMatches".to_string(),
        args: vec![st("x")],
    })
}

fn plain_call() -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![st("x")],
    })
}

fn if_store() -> IrStmt {
    IrStmt::If {
        cond: IrExpr::Int(1),
        then: vec![],
        elsifs: vec![],
        else_: vec![],
    }
}

fn while_store() -> IrStmt {
    IrStmt::While {
        cond: IrExpr::Int(1),
        body: vec![],
    }
}

fn for_store() -> IrStmt {
    IrStmt::For {
        var: "i".to_string(),
        iter: IrExpr::Array(vec![]),
        body: vec![],
    }
}

fn case_store() -> IrStmt {
    IrStmt::Case {
        discriminant: IrExpr::Int(1),
        clauses: vec![],
    }
}

fn redirect_read() -> IrStmt {
    IrStmt::Redirect {
        inner: vec![test_operand()],
        redirects: vec![],
    }
}

fn redirect_after_store() -> IrStmt {
    IrStmt::Redirect {
        inner: vec![assign_one(), test_operand()],
        redirects: vec![],
    }
}

fn case_clause_read() -> IrStmt {
    IrStmt::Case {
        discriminant: IrExpr::Int(1),
        clauses: vec![IrCaseClause {
            patterns: vec![],
            body: vec![test_operand()],
        }],
    }
}

fn fn_body_read() -> IrStmt {
    IrStmt::Function {
        name: "f".to_string(),
        params: vec![],
        body: vec![test_operand()],
        named_blocks: vec![],
    }
}

/// The `local ec=$?` shape: two stores then a read, so the body localises
/// its own read and does NOT arm the enclosing list.
fn fn_localising_body() -> IrStmt {
    IrStmt::Function {
        name: "f".to_string(),
        params: vec![],
        body: vec![assign_one(), assign_one(), test_operand()],
        named_blocks: vec![],
    }
}
'''

UAE_HELPERS = '''use super::*;
use crate::ir::{BinOpKind, IrCaseClause, IrExpr, IrStmt, StrStyle};

fn str_(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

fn echo(s: &str) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "builtin".to_string(),
        args: vec![str_("echo"), IrExpr::Array(vec![str_(s)])],
    })
}

fn while_true(body: Vec<IrStmt>) -> IrStmt {
    IrStmt::While {
        cond: IrExpr::Bool(true),
        body,
    }
}

/// `for ((;;))`: the C-style loop with a constant-true condition — the
/// source's SECOND loop arm (`IrStmt::ForInit`, `stmt_terminates`).
fn forinit_true(body: Vec<IrStmt>) -> IrStmt {
    IrStmt::ForInit {
        init: vec![],
        cond: IrExpr::Bool(true),
        step: vec![],
        body,
    }
}

fn case_break() -> IrStmt {
    IrStmt::Case {
        discriminant: str_("x"),
        clauses: vec![IrCaseClause {
            patterns: vec!["a".to_string()],
            body: vec![IrStmt::Break],
        }],
    }
}

/// `break || exit 1`: break as a CONTROL CALL, not `IrStmt::Break`.
fn break_or() -> IrStmt {
    IrStmt::Expr(IrExpr::BinOp {
        lhs: Box::new(IrExpr::Call {
            func: "break".to_string(),
            args: vec![],
        }),
        op: BinOpKind::Or,
        rhs: Box::new(str_("x")),
    })
}

fn if_false_exit() -> IrStmt {
    IrStmt::If {
        cond: IrExpr::Bool(false),
        then: vec![IrStmt::Exit(None)],
        elsifs: vec![],
        else_: vec![],
    }
}

fn case_exit() -> IrStmt {
    IrStmt::Case {
        discriminant: str_("x"),
        clauses: vec![IrCaseClause {
            patterns: vec!["a".to_string()],
            body: vec![IrStmt::Exit(None)],
        }],
    }
}

fn fn_with(body: Vec<IrStmt>) -> IrStmt {
    IrStmt::Function {
        name: "f".to_string(),
        params: vec![],
        body,
        named_blocks: vec![],
    }
}
'''

BUILDERS_STORE = {
    "s_s_r": "vec![assign_one(), assign_one(), test_operand()]",
    "r_s_s": "vec![test_operand(), assign_one(), assign_one()]",
    "r_s_r": "vec![test_operand(), assign_one(), test_operand()]",
    "s_s": "vec![assign_one(), assign_one()]",
    "s_exit": "vec![assign_one(), exit_bare()]",
    "s_nested_s": "vec![assign_one(), redirect_read(), assign_one()]",
    "r_s": "vec![test_operand(), assign_one()]",
    "empty": "vec![]",
    "r": "vec![test_operand()]",
}

BUILDERS = {
    "loop_tail": 'vec![while_true(vec![echo("tick")]), echo("dead")]',
    "loop_with_break": 'vec![while_true(vec![echo("tick"), IrStmt::Break]), echo("live")]',
    "loop_with_case_break": 'vec![while_true(vec![case_break()]), echo("live")]',
    "loop_with_nested_loop": 'vec![while_true(vec![while_true(vec![IrStmt::Break])]), echo("dead")]',
    "loop_with_break_call": 'vec![while_true(vec![break_or()]), echo("live")]',
    "loop_body_break": 'vec![while_true(vec![IrStmt::Break, echo("dead")])]',
    "loop_forinit_tail": 'vec![forinit_true(vec![echo("tick")]), echo("dead")]',
    "loop_forinit_break": 'vec![forinit_true(vec![echo("tick"), IrStmt::Break]), echo("live")]',
    "block_continue": 'vec![IrStmt::Block(vec![echo("a"), IrStmt::Continue, echo("dead")])]',
    "if_exit_then_tail": 'vec![if_false_exit(), echo("live")]',
    "case_exit_then_tail": 'vec![case_exit(), echo("live")]',
    "return_then_echo": 'vec![IrStmt::Return(None), echo("live")]',
    "fn_return_then_echo": 'vec![fn_with(vec![IrStmt::Return(None), echo("dead")])]',
    "process_in_simple": 'vec![ps_redir_proc(vec![ps_exec_call("grep", &["-f"])], "process-in", "echo hi")]',
    "process_out_simple": 'vec![ps_redir_proc(vec![ps_exec_call("cat", &[])], "process-out", "cat")]',
    "process_in_consumer": 'vec![ps_redir_proc(vec![ps_loop()], "process-in", "echo hi")]',
    "process_out_consumer": 'vec![ps_redir_proc(vec![ps_loop()], "process-out", "cat")]',
    "process_in_status": 'vec![ps_call_redirect("process-in", "echo hi", "grep", &["-f"])]',
    "process_in_cleanup": 'vec![ps_redir_proc(vec![ps_exec_call("grep", &["-f"])], "process-in", "echo hi")]',
    "process_invalid_mode": 'vec![ps_redir_proc(vec![ps_exec_call("grep", &["-f"])], "unsupported", "echo hi")]',
}

WRAP = {
    "program_reads": "program_reads_status(&program(vec![{w}()]))",
    "stmt_reads": "stmt_reads_status(&{w}())",
    "stmt_stores": "stmt_definitely_stores_status(&{w}())",
    "expr_stores": "expr_definitely_stores_status(&{w}())",
    "nested": "stmt_nested_reads_before_store(&{w}())",
}

CALLS = {
    "width": "native_head_tail_stmt",
    "wc_l": "native_wc_l_pipeline",
    "sort": "native_sort_stmt",
    "sort_refuse": "native_sort_stmt",
    "tr": "native_echo_tr_sort_stmt",
}


def lit(s: str) -> str:
    """A Rust string literal; JSON escaping is a subset of Rust's for ASCII."""
    return json.dumps(s)


def producer_args(node: list[str]) -> tuple[str, list[str]]:
    assert len(node) >= 1, node
    return node[0], node[1:]


def emit_pin(pin: dict) -> list[str]:
    kind = pin["kind"]
    assert kind in CALLS, f"unknown kind {kind}"
    pcmd, pwords = producer_args(pin["producer"])
    ccmd, cwords = producer_args(pin["consumer"])
    call = CALLS[kind]
    pw = "&[" + ", ".join(lit(w) for w in pwords) + "]"
    cw = "&[" + ", ".join(lit(w) for w in cwords) + "]"

    out = [
        "",
        f"/// Manifest row: `pin {pin['pin']}` in shir_native_f1_sync.txt.",
        f"/// bash prints {lit(pin['bash'])}; the fold prints "
        + (lit(pin["expect"]) if "expect" in pin else "(see the assertions below)") + ".",
        f"/// {pin['note']}",
        "#[test]",
        f"fn {pin['pin']}() {{",
        f"    let mut st = pipeline({lit(pcmd)}, {pw}, {lit(ccmd)}, {cw});",
    ]
    if kind == "sort_refuse":
        out += [
            f"    assert!(!{call}(&mut st),",
            '        "an unknown sort flag must keep the shell-out");',
            '    assert!(printed(&st).is_none(), "a refused shape is left untouched");',
        ]
    else:
        out += [
            f"    assert!({call}(&mut st),",
            '        "the fold declined the literal pipeline shape");',
        ]
        if kind == "tr":
            out += [
                '    let code = raw_text(&st).expect("the tr fold emits RawText");',
            ]
            for frag in pin.get("expect_contains", []):
                out.append(
                    f"    assert!(code.contains({lit(frag)}), "
                    '"the snippet must contain that fragment: {code}");'
                )
            for frag in pin.get("expect_absent", []):
                out.append(
                    f"    assert!(!code.contains({lit(frag)}), "
                    '"the snippet must not contain that fragment: {code}");'
                )
        else:
            out.append(
                f"    assert_eq!(printed(&st).as_deref(), Some({lit(pin['expect'])}));"
            )
            if "expect_newline" in pin:
                out.append(
                    f"    assert_eq!(printed_newline(&st), Some({str(pin['expect_newline']).lower()}));"
                )
    if "contrast" in pin:
        con = pin["contrast"]
        ccmd2, cwords2 = producer_args(con["consumer"])
        cw2 = "&[" + ", ".join(lit(w) for w in cwords2) + "]"
        out += [
            "    // the same input under the contrasting flag: this is the",
            "    // difference the pin names, measured on the same witness.",
            f"    let mut other = pipeline({lit(pcmd)}, {pw}, {lit(ccmd2)}, {cw2});",
            f"    assert!({call}(&mut other),",
            '        "the contrast shape is also a literal pipeline");',
            f"    assert_eq!(printed(&other).as_deref(), Some({lit(con['expect'])}));",
        ]
    out.append("}")
    return out


def emit_status_pin(pin: dict) -> list[str]:
    """One test for a `status_reads` pin: wrap a witness in the real predicate."""
    out = [
        "",
        "/// Manifest row: `pin %s` in status_reads_traversal_sync.txt." % pin["pin"],
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % pin["pin"],
    ]
    kind = pin["kind"]
    if kind == "facts_capture":
        out += [
            "    let st = capture_assign();",
            '    assert!(!stmt_reads_status(&st), "a capture assignment reads no status");',
            '    assert!(!stmt_definitely_stores_status(&st), "and stores none");',
            '    assert!(!stmt_nested_reads_before_store(&st), "nor nests one");',
        ]
    elif kind == "liveness":
        for case in pin["cases"]:
            b = case["build"]
            assert b in BUILDERS_STORE, "unknown witness %s" % b
            out.append(
                "    let lv = status_store_liveness(&program(%s));" % BUILDERS_STORE[b]
            )
            if case.get("expect") is None:
                out.append(
                    '    assert!(lv.is_none(), "expected no localisation on %s");' % b
                )
            else:
                got = ", ".join("true" if x else "false" for x in case["expect"])
                out.append(
                    '    assert_eq!(lv, Some(vec![%s]), "liveness on %s");' % (got, b)
                )
    elif kind == "liveness_bodies":
        out += [
            "    let lv = status_liveness(&program(vec![fn_localising_body(), echo_hi(), echo_hi()]));",
            "    assert_eq!(lv.bodies.len(), 1);",
            "    assert_eq!(lv.bodies[0].1, Some(vec![false, true, true]),",
            '        "the body keeps only the store its own read observes");',
            "    assert_eq!(lv.main, Some(vec![false, false, true]),",
            '        "the enclosing list is not armed by the body read: only the exit store survives");',
        ]
    else:
        assert kind in WRAP, "unknown kind %s" % kind
        for case in pin["cases"]:
            expr = WRAP[kind].format(w=case["witness"])
            out.append(
                '    assert_eq!(%s, %s, "witness %s");'
                % (expr, "true" if case["expect"] else "false", case["witness"])
            )
    out.append("}")
    return out


def emit_uae_pin(pin: dict) -> list[str]:
    """One test for a `uae` pin: run the REAL transform on a built witness."""
    out = [
        "",
        "/// Manifest row: `pin %s` in uae_terminators_sync.txt." % pin["pin"],
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % pin["pin"],
    ]
    for case in pin["cases"]:
        b = case["build"]
        assert b in BUILDERS, "unknown witness %s" % b
        out.append("    let mut stmts = %s;" % BUILDERS[b])
        out.append(
            '    assert_eq!(transform(&mut stmts), %s, "changed on %s");'
            % ("true" if case["changed"] else "false", b)
        )
        out.append(
            '    assert_eq!(stmts.len(), %d, "list length on %s");' % (case["len"], b)
        )
        if "body_len" in case:
            out += [
                "    match &stmts[0] {",
                '        IrStmt::While { body, .. } => assert_eq!(body.len(), %d, "loop body on %s"),'
                % (case["body_len"], b),
                '        other => panic!("expected the loop, got {other:?}"),',
                "    }",
            ]
        if "forinit_body_len" in case:
            out += [
                "    match &stmts[0] {",
                '        IrStmt::ForInit { body, .. } => assert_eq!(body.len(), %d, "for-init body on %s"),'
                % (case["forinit_body_len"], b),
                '        other => panic!("expected the for-init loop, got {other:?}"),',
                "    }",
            ]
        if "block_len" in case:
            out += [
                "    match &stmts[0] {",
                '        IrStmt::Block(b) => assert_eq!(b.len(), %d, "block list on %s"),'
                % (case["block_len"], b),
                '        other => panic!("expected the block, got {other:?}"),',
                "    }",
            ]
        if "fn_body_len" in case:
            out += [
                "    match &stmts[0] {",
                '        IrStmt::Function { body, .. } => assert_eq!(body.len(), %d, "function body on %s"),'
                % (case["fn_body_len"], b),
                '        other => panic!("expected the function, got {other:?}"),',
                "    }",
            ]
    out.append("}")
    return out


def emit_process_subst_pin(pin: dict) -> list[str]:
    """One test for a `process_subst` pin: run the REAL transform on a
    built witness. The witness is a redirect (or call-form redirect) whose
    spec carries a process substitution; the assertions read the returned
    `changed` flag and the surviving list length."""
    out = [
        "",
        "/// Manifest row: `pin %s` in process_subst_sync.txt." % pin["pin"],
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % pin["pin"],
    ]
    for case in pin["cases"]:
        b = case["build"]
        assert b in BUILDERS, "unknown witness %s" % b
        out.append("    let mut stmts = %s;" % BUILDERS[b])
        out.append(
            '    assert_eq!(transform(&mut stmts), %s, "changed on %s");'
            % ("true" if case["changed"] else "false", b)
        )
        out.append(
            '    assert_eq!(stmts.len(), %d, "list length on %s");' % (case["len"], b)
        )
    out.append("}")
    return out


GREP_HELPERS = '''use super::*;

fn gw(words: &[&str]) -> Vec<IrExpr> {
    words.iter().map(|w| IrExpr::Str(w.to_string(), StrStyle::Raw)).collect()
}
'''


def emit_grep_pin(pin: dict) -> list[str]:
    kind = pin["kind"]
    out = [
        "",
        f"/// Manifest row: `pin {pin['pin']}` in grep_literal_fold_sync.txt.",
        f"/// {pin['note']}",
        "#[test]",
        f"fn {pin['pin']}() {{",
    ]
    if kind == "word":
        out += [
            f"    assert_eq!(word_boundary_hit({lit(pin['line'])}, {lit(pin['pat'])}), "
            + ("true" if pin["expect"] else "false") + ");",
        ]
    elif kind in ("grep", "grep_none"):
        words = "&[" + ", ".join(lit(w) for w in pin["words"]) + "]"
        got = f"grep_output(&gw({words}), {lit(pin['input'])})"
        if kind == "grep_none":
            out += [
                f"    assert!({got}.is_none(),",
                '        "the fold must refuse this shape and keep the shell-out");',
            ]
        else:
            out += [
                f"    assert_eq!({got}.as_deref(), Some({lit(pin['expect'])}));",
            ]
    else:
        raise SystemExit(f"unknown grep kind {kind}")
    out.append("}")
    return out



PIPELINE_HELPERS = '''use super::*;

/// One pipeline stage as the IR the fold sees: an Arrow body holding a single
/// exec Call whose words are `words`.
fn cp_stage(cmd: &str, words: &[&str]) -> IrExpr {
    IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![st(cmd), IrExpr::Array(words.iter().map(|w| st(w)).collect())],
    })])
}

/// `pipeline [stage ...]` as a statement.
fn cp_pipeline(stages: Vec<IrExpr>) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "pipeline".to_string(),
        args: vec![IrExpr::Array(stages)],
    })
}

fn cp_stages(spec: &[(&str, &[&str])]) -> Vec<IrExpr> {
    spec.iter().map(|(c, w)| cp_stage(c, w)).collect()
}

/// The status the folded statement writes, when the fold fired.
fn cp_status(st: &IrStmt) -> Option<bool> {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return None };
    if func != "exec" { return None }
    let [IrExpr::Str(c, _), IrExpr::Array(w)] = args.as_slice() else { return None };
    if !w.is_empty() { return None }
    match c.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}
'''


def emit_pipeline_pin(pin: dict) -> list[str]:
    kind = pin["kind"]
    out = [
        "",
        f"/// Manifest row: `pin {pin['pin']}` in shir_native_constant_pipeline_sync.txt.",
        f"/// {pin['note']}",
        "#[test]",
        f"fn {pin['pin']}() {{",
    ]
    spec = ", ".join(
        f"({lit(c)}, &[{', '.join(lit(w) for w in ws)}])" for c, ws in pin.get("stages", [])
    )
    if kind == "pipeline":
        out += [
            f"    let mut st = cp_pipeline(cp_stages(&[{spec}]));",
            "    assert!(native_constant_pipeline(&mut st),",
            '        "the fold must fire on a constant pipeline");',
            "    assert_eq!(cp_status(&st), Some(%s));" % ("true" if pin["expect"] else "false"),
        ]
    elif kind == "pipeline_refused":
        out += [
            f"    let mut st = cp_pipeline(cp_stages(&[{spec}]));",
            "    assert!(!native_constant_pipeline(&mut st),",
            '        "the fold must refuse this pipeline and keep the shell-out");',
            "    assert!(cp_status(&st).is_none());",
        ]
    elif kind == "pipeline_refused_multi":
        out += [
            "    let two_statements = IrExpr::Arrow(vec![",
            '        IrStmt::Expr(IrExpr::Call { func: "exec".to_string(),',
            '            args: vec![st("true"), IrExpr::Array(vec![])] }),',
            '        IrStmt::Expr(IrExpr::Call { func: "exec".to_string(),',
            '            args: vec![st("true"), IrExpr::Array(vec![])] }),',
            "    ]);",
            "    let mut st = cp_pipeline(vec![two_statements]);",
            "    assert!(!native_constant_pipeline(&mut st));",
        ]
    elif kind == "pipeline_refused_call":
        out += [
            "    let redirected = IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {",
            '        func: "redirect".to_string(),',
            '        args: vec![cp_stage("true", &[]), IrExpr::Array(vec![])],',
            "    })]);",
            "    let mut st = cp_pipeline(vec![redirected]);",
            "    assert!(!native_constant_pipeline(&mut st));",
        ]
    elif kind == "pipeline_refused_shape":
        out += [
            "    // not a pipeline at all",
            '    let mut bare = IrStmt::Expr(IrExpr::Call { func: "exec".to_string(),',
            '        args: vec![st("true"), IrExpr::Array(vec![])] });',
            "    assert!(!native_constant_pipeline(&mut bare));",
            "    // a `pipeline` whose argument is not the stage array",
            '    let mut odd = IrStmt::Expr(IrExpr::Call { func: "pipeline".to_string(),',
            '        args: vec![st("true")] });',
            "    assert!(!native_constant_pipeline(&mut odd));",
        ]
    elif kind == "pipefail":
        out += [
            "    // bash's answer without pipefail, and with it",
            '    let plain = std::process::Command::new("bash")',
            '        .arg("-c").arg("false | true").status().expect("bash");',
            '    assert!(plain.success(), "bash without pipefail exits 0 for `false | true`");',
            '    let strict = std::process::Command::new("bash")',
            '        .arg("-c").arg("set -o pipefail; false | true").status().expect("bash");',
            "    assert!(!strict.success(),",
            '        "under pipefail the failing stage decides: `false | true` exits 1");',
            "    // the fold, which has no pipefail gate, writes the plain answer",
            '    let mut st = cp_pipeline(cp_stages(&[("false", &[]), ("true", &[])]));',
            "    assert!(native_constant_pipeline(&mut st));",
            "    assert_eq!(cp_status(&st), Some(true),",
            '        "d1: the fold keeps the no-pipefail answer and cannot see pipefail");',
        ]
    else:
        raise SystemExit(f"unknown pipeline kind {kind}")
    out.append("}")
    return out


COMMAND_V_HELPERS = '''use super::*;

/// One redirect-spec object: the single fd-1 spec both callers insist on.
fn cv_spec(fd: i64, mode: &str, target: &str) -> IrExpr {
    IrExpr::Object(vec![
        ("fd".to_string(), IrExpr::Int(fd)),
        ("mode".to_string(), IrExpr::Str(mode.to_string(), StrStyle::Raw)),
        ("target".to_string(), IrExpr::Str(target.to_string(), StrStyle::Raw)),
    ])
}

/// `exec command FLAG NAME` as the inner statement.
fn cv_call(flag: &str, name: &str) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            st("command"),
            IrExpr::Array(vec![st(flag), st(name)]),
        ],
    })
}

/// `redirect(command FLAG NAME, [spec])` — the shape both callers unwrap.
fn cv_redirected(spec: IrExpr) -> Vec<IrExpr> {
    vec![
        IrExpr::Arrow(vec![cv_call("-v", "ls")]),
        IrExpr::Array(vec![spec]),
    ]
}

/// The statement the fold writes, or None if it did not fire.
fn cv_status(st: &IrStmt) -> Option<bool> {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return None };
    if func != "exec" { return None }
    let [IrExpr::Str(c, _), IrExpr::Array(w)] = args.as_slice() else { return None };
    if !w.is_empty() { return None }
    match c.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// `bash -c "command -v NAME"` succeeded?
fn cv_bash_resolves(name: &str) -> bool {
    std::process::Command::new("bash")
        .arg("-c")
        .arg(format!("command -v {}", name))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("bash")
        .success()
}
'''


def emit_command_v_pin(pin: dict) -> list[str]:
    kind = pin["kind"]
    out = [
        "",
        f"/// Manifest row: `pin {pin['pin']}` in shir_native_command_v_sync.txt.",
        f"/// {pin['note']}",
        "#[test]",
        f"fn {pin['pin']}() {{",
    ]
    if kind == "cv_stmt":
        sink = pin["sink"]
        out.append(f'    let mut stmt = {pin["stmt_expr"]};')
        if pin["expect"] is None:
            out += ["    assert!(!native_command_v(&mut stmt),",
                    '        "the fold must refuse this shape and keep the shell-out");',
                    "    assert!(cv_status(&stmt).is_none());"]
        else:
            out += ["    assert!(native_command_v(&mut stmt),",
                    '        "the fold must fire on a /dev/null-redirected command -v");',
                    f"    assert_eq!(cv_status(&stmt), Some({'true' if pin['expect'] else 'false'}));"]
    elif kind == "cv_cond":
        out.append(f'    let args = {pin["cond_expr"]};')
        if pin["expect"] is None:
            out += ["    assert_eq!(command_v_redirect_truth(&args), None,",
                    '        "a condition must only be decided behind > /dev/null");']
        else:
            out += [f"    assert_eq!(command_v_redirect_truth(&args), Some({'true' if pin['expect'] else 'false'}));"]
    elif kind == "cv_bare_lossy":
        out += [
            '    let mut bare = IrStmt::Expr(IrExpr::Call { func: "exec".to_string(),',
            '        args: vec![st("command"), IrExpr::Array(vec![st("-v"), st("ls")])] });',
            "    // the fold fires on the bare form too ...",
            "    assert!(native_command_v(&mut bare));",
            "    assert_eq!(cv_status(&bare), Some(true));",
            "    // ... and bash prints the resolved path there, which the fold drops",
            '    assert!(cv_bash_resolves("ls"), "bash resolves ls");',
            '    let out = std::process::Command::new("bash")',
            '        .arg("-c").arg("command -v ls").output().expect("bash");',
            "    assert!(!out.stdout.is_empty(),",
            '        "bash prints the path, so the bare rewrite loses observable output (d1)");',
        ]
    elif kind == "cv_path":
        names = ", ".join(lit(n) for n in pin["names"])
        out += [
            f"    let names = [{names}];",
            "    for n in names {",
            '        assert!(cv_bash_resolves(n), "a name the fold list names is not on PATH");',
            "    }",
        ]
    elif kind == "cv_absent":
        out += [
            '    assert!(!cv_bash_resolves("nonexistent"),',
            '        "the fold treats `nonexistent` as absent, so bash must too");',
        ]
    elif kind == "cv_claims":
        names = ", ".join(lit(n) for n in pin["names"])
        out += [
            f"    let names = [{names}];",
            "    for n in names {",
            "        let mut stmt = IrStmt::Expr(IrExpr::Call { func: \"exec\".to_string(),",
            "            args: vec![st(\"command\"), IrExpr::Array(vec![st(\"-v\"), st(n)])] });",
            "        assert!(native_command_v(&mut stmt),",
            '            "the fold claims every name in its own list: {}", n);',
            "        assert_eq!(cv_status(&stmt), Some(true),",
            '            "a listed name always folds to status 0: {}", n);',
            "    }",
        ]
    elif kind == "cv_divergence":
        names = ", ".join(lit(n) for n in pin["names"])
        out += [
            f"    let names = [{names}];",
            "    let mut divergent = 0;",
            "    for n in names {",
            "        let mut stmt = IrStmt::Expr(IrExpr::Call { func: \"exec\".to_string(),",
            "            args: vec![st(\"command\"), IrExpr::Array(vec![st(\"-v\"), st(n)])] });",
            "        assert!(native_command_v(&mut stmt));",
            "        assert_eq!(cv_status(&stmt), Some(true));",
            "        if !cv_bash_resolves(n) {",
            "            // d2: the fold reports 0 where bash exits 1, because the list",
            "            // asserts a program this machine does not have",
            "            divergent += 1;",
            '            eprintln!("d2 divergence: command -v {} exits 1, the fold says 0", n);',
            "        }",
            "    }",
            '    eprintln!("d2: {} of {} listed names are absent here", divergent, names.len());',
        ]
    elif kind == "cv_copies":
        names = ", ".join(lit(n) for n in pin["names"])
        out += [
            f"    let names = [{names}];",
            "    let mut checked = 0;",
            "    for n in names {",
            "        // the statement fold, on a fresh statement",
            "        let mut stmt = IrStmt::Expr(IrExpr::Call { func: \"exec\".to_string(),",
            "            args: vec![st(\"command\"), IrExpr::Array(vec![st(\"-v\"), st(n)])] });",
            "        let fired = native_command_v(&mut stmt);",
            "        let stmt_status = cv_status(&stmt);",
            "        // the same question in condition position, behind the same sink,",
            "        // on a freshly built statement (the fold mutates its argument)",
            "        let cond = command_v_redirect_truth(&[",
            "            IrExpr::Arrow(vec![cv_call(\"-v\", n)]),",
            "            IrExpr::Array(vec![cv_spec(1, \"w\", \"/dev/null\")]),",
            "        ]);",
            "        // the two copies of the name list must agree, name by name",
            "        assert_eq!(fired, cond.is_some(),",
            '            "the two folds disagree about whether `{}` is known", n);',
            "        if fired {",
            "            assert_eq!(stmt_status, cond);",
            "            checked += 1;",
            "            if checked >= 6 { break; }",
            "        }",
            "    }",
            '    assert!(checked > 0, "at least one listed name must be known in both folds");',
        ]
    else:
        raise SystemExit(f"unknown command_v kind {kind}")
    out.append("}")
    return out


COMMAND_NOOP_COND_HELPERS = '''use super::*;

/// One redirect spec: fd, mode "w", target string.
fn cnn_spec(fd: i64, target: &str) -> IrExpr {
    IrExpr::Object(vec![
        ("fd".to_string(), IrExpr::Int(fd)),
        ("mode".to_string(), IrExpr::Str("w".to_string(), StrStyle::Raw)),
        ("target".to_string(), IrExpr::Str(target.to_string(), StrStyle::Raw)),
    ])
}

/// `redirect(Arrow([inner]), specs)`, optionally wrapped in `!`.
fn cnn_cond(not_wrapped: bool, inner: IrStmt, specs: Vec<IrExpr>) -> IrExpr {
    let redirect = IrExpr::Call {
        func: "redirect".to_string(),
        args: vec![IrExpr::Arrow(vec![inner]), IrExpr::Array(specs)],
    };
    if not_wrapped {
        IrExpr::BinOp {
            op: BinOpKind::Not,
            lhs: Box::new(redirect),
            rhs: Box::new(IrExpr::Bool(false)),
        }
    } else {
        redirect
    }
}

/// The redirect body: `words[0] words[1..]` as a single builtin call.
fn cnn_inner(words: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "builtin".to_string(),
        args: vec![
            st(words[0]),
            IrExpr::Array(words[1..].iter().map(|w| st(w)).collect()),
        ],
    })
}

/// An `If` with an empty body — all the fold looks at.
fn cnn_stmt(cond: IrExpr) -> IrStmt {
    IrStmt::If { cond, then: vec![], elsifs: vec![], else_: vec![] }
}

/// The Bool the fold wrote into the condition, or None if it did not fire.
fn cnn_written(st: &IrStmt) -> Option<bool> {
    let IrStmt::If { cond, .. } = st else { return None };
    match cond {
        IrExpr::Bool(b) => Some(*b),
        _ => None,
    }
}

/// The shell's own exit status for `script`.
fn cnn_bash(script: &str) -> i32 {
    std::process::Command::new("bash")
        .arg("-c")
        .arg(script)
        // the child's output must not interleave with the harness' verdict line
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("bash")
        .code()
        .unwrap_or(-1)
}

'''

def emit_command_noop_cond_pin(pin: dict) -> list[str]:
    kind = pin["kind"]
    out = [
        "",
        f"/// Manifest row: `pin {pin['pin']}` in shir_native_command_noop_cond_sync.txt.",
        f"/// {pin['note']}",
        "#[test]",
        f"fn {pin['pin']}() {{",
    ]
    words = pin.get("words") or []
    argv = ", ".join(lit(w) for w in words)
    rest = ", ".join("st(%s)" % lit(w) for w in words[1:])
    parts = ", ".join(
        "cnn_spec(%d, %s)" % (s[0], lit(s[1])) for s in pin.get("specs") or []
    )
    specs = f"vec![{parts}]"
    nw = "true" if pin.get("not_wrapped") else "false"
    if kind == "cnn_fold":
        out += [
            f"    let mut stmt = cnn_stmt(cnn_cond({nw}, cnn_inner(&[{argv}]), {specs}));",
            '    assert!(native_command_noop_cond(&mut stmt),',
            '        "the fold must fire on a no-argument `command` behind a redirect");',
            f"    assert_eq!(cnn_written(&stmt), Some({'true' if pin['expect'] else 'false'}));",
        ]
    elif kind == "cnn_refuse":
        out += [
            f"    let mut stmt = cnn_stmt(cnn_cond({nw}, cnn_inner(&[{argv}]), {specs}));",
            "    assert!(!native_command_noop_cond(&mut stmt),",
            '        "this shape must keep the shell-out");',
            "    assert!(cnn_written(&stmt).is_none(),",
            '        "a refused fold must leave the condition alone");',
        ]
    elif kind == "cnn_refuse_worded":
        out += [
            f"    let mut stmt = cnn_stmt(cnn_cond({nw}, cnn_inner(&[{argv}]), {specs}));",
            "    assert!(!native_command_noop_cond(&mut stmt),",
            '        "a worded `command` must keep the shell-out");',
            "    assert!(cnn_written(&stmt).is_none());",
            "    // the refusal is right: the answer depends on the WORD",
            "    assert_eq!(cnn_bash(\"! command -v ls\"), 1, \"ls resolves\");",
            '    assert_eq!(cnn_bash("! command -v no-such-cmd-sh2perl"), 0,',
            '        "an unknown name flips the condition, so no constant is decided");',
        ]
    elif kind == "cnn_refuse_noredirect":
        out += [
            "    let call = IrExpr::Call { func: \"builtin\".to_string(),",
            f"        args: vec![st({lit(words[0])}), IrExpr::Array(vec![{rest}])] }};",
            "    let cond = if " + nw + " {",
            "        IrExpr::BinOp { op: BinOpKind::Not, lhs: Box::new(call.clone()),",
            "            rhs: Box::new(IrExpr::Bool(false)) }",
            "    } else { call };",
            "    let mut stmt = cnn_stmt(cond);",
            "    assert!(!native_command_noop_cond(&mut stmt),",
            '        "without a `redirect` Call there is no sink and no decision");',
            "    assert!(cnn_written(&stmt).is_none());",
        ]
    elif kind == "cnn_block_refuse":
        out += [
            "    let inner = IrStmt::Block(vec![cnn_inner(&[\"command\"]), cnn_inner(&[\"command\"])]);",
            f"    let mut stmt = cnn_stmt(cnn_cond({nw}, inner, {specs}));",
            "    assert!(!native_command_noop_cond(&mut stmt),",
            '        "a redirect body of two statements is not one status");',
            "    assert!(cnn_written(&stmt).is_none());",
        ]
    elif kind == "cnn_d3_devnull":
        out += [
            f"    let mut stmt = cnn_stmt(cnn_cond({nw}, cnn_inner(&[{argv}]), {specs}));",
            "    assert!(native_command_noop_cond(&mut stmt));",
            f"    assert_eq!(cnn_written(&stmt), Some({'true' if pin['expect'] else 'false'}));",
            "    // d3a measured: the redirect succeeds and `command` exits 0,",
            "    // so bash's plain condition is TRUE where the fold wrote false",
            "    assert_eq!(cnn_bash(\"command > /dev/null\"), 0);",
        ]
    elif kind == "cnn_d3_dynamic":
        out += [
            "    let dir = std::env::temp_dir();",
            "    let inp = dir.join(format!(\"cnn_in_{}.txt\", std::process::id()));",
            "    let outp = dir.join(format!(\"cnn_out_{}.txt\", std::process::id()));",
            "    std::fs::write(&inp, \"x\").unwrap();",
            "    std::fs::write(&outp, \"\").unwrap();",
            "    let (i, o) = (inp.to_str().unwrap(), outp.to_str().unwrap());",
            f"    let mut stmt = cnn_stmt(cnn_cond({nw}, cnn_inner(&[{argv}]),",
            "        vec![cnn_spec(0, i), cnn_spec(1, o)]));",
            "    assert!(native_command_noop_cond(&mut stmt));",
            f"    assert_eq!(cnn_written(&stmt), Some({'true' if pin['expect'] else 'false'}));",
            "    // d3b measured: with openable files `! command <in >out` is FALSE,",
            "    // the opposite of the constant the fold wrote",
            "    assert_eq!(cnn_bash(&format!(\"! command <'{}' >'{}'\", i, o)), 1);",
            "    std::fs::remove_file(&inp).ok();",
            "    std::fs::remove_file(&outp).ok();",
        ]
    elif kind == "cnn_bash_empty":
        out += [
            "    // the law's premise: an empty redirect target can never be opened",
            "    assert_eq!(cnn_bash(\"command <'' >''\"), 1);",
            "    assert_eq!(cnn_bash(\"! command <'' >''\"), 0);",
            "    // and `command` itself succeeds when the redirect does not fail",
            "    assert_eq!(cnn_bash(\"command\"), 0);",
        ]
    else:
        raise SystemExit(f"unknown command_noop_cond kind {kind}")
    out.append("}")
    return out


AFFIX_HELPERS = '''use super::*;

fn afx_s(v: &str) -> IrExpr {
    IrExpr::Str(v.to_string(), StrStyle::DoubleQuoted)
}

/// `param(word, word, …)` — the parser's spelling of every affix site.
fn afx_call(words: &[&str]) -> IrExpr {
    IrExpr::Call {
        func: "param".to_string(),
        args: words.iter().map(|w| afx_s(w)).collect(),
    }
}

/// Run `f` with the fold's target set, the way the pass is driven.
fn afx_target<T>(t: &str, f: impl FnOnce() -> T) -> T {
    crate::transforms::set_target(Some(t));
    let r = f();
    crate::transforms::set_target(None);
    r
}

/// A canonical spelling of what the pass produced, so the manifest's expected
/// node can be written out in full.
fn afx_shape(e: &IrExpr) -> String {
    match e {
        IrExpr::Ext(n) => {
            let j = n.to_json();
            match n.tag() {
                "AffixStrip" => format!(
                    "affix(prefix={}, pattern={})",
                    j["prefix"].as_bool().unwrap_or(false),
                    j["pattern"]["value"].as_str().unwrap_or("<nonliteral>")
                ),
                "CutAt" => format!(
                    "cut(head={}, first={}, delim={})",
                    j["head"].as_bool().unwrap_or(false),
                    j["first"].as_bool().unwrap_or(false),
                    j["delim"].as_str().unwrap_or("<nonliteral>")
                ),
                other => format!("node({other})"),
            }
        }
        IrExpr::Str(s, _) => format!("str({s})"),
        IrExpr::Call { func, args } if func == "param" && args.len() == 2 => match (&args[0], &args[1])
        {
            (IrExpr::Str(op, _), IrExpr::Str(name, _)) if op.is_empty() => format!("plain({name})"),
            _ => "param2(?)".to_string(),
        },
        IrExpr::Call { func, .. } => format!("call({func})"),
        _ => "other".to_string(),
    }
}

/// The folded node's value on `value`, using Rust's own strip — the node's
/// contract, not the transform's code path.
fn afx_value_of(e: &IrExpr, value: &str) -> Option<String> {
    let IrExpr::Ext(n) = e else { return None };
    if n.tag() != "AffixStrip" {
        return None;
    }
    let j = n.to_json();
    let pat = j["pattern"]["value"].as_str()?;
    let prefix = j["prefix"].as_bool()?;
    Some(if prefix {
        value.strip_prefix(pat).unwrap_or(value).to_string()
    } else {
        value.strip_suffix(pat).unwrap_or(value).to_string()
    })
}

/// What BASH prints for `${v<op><lit>}` on `value` — the independent side.
fn afx_bash(value: &str, op: &str, lit: &str) -> String {
    let script = format!("v=\\"{value}\\"; printf %s \\"${{v{op}{lit}}}\\"");
    let out = std::process::Command::new("bash")
        .arg("-c")
        .arg(&script)
        .stderr(std::process::Stdio::null())
        .output()
        .expect("bash");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// `echo ARG` where ARG is the affix site — the nesting the visit must reach.
fn afx_nested() -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "builtin".to_string(),
        args: vec![afx_s("echo"), IrExpr::Array(vec![afx_call(&["#", "v", "lit"])])],
    })
}
'''


def emit_affix_pin(pin: dict) -> list[str]:
    kind = pin["kind"]
    target = pin.get("target", "rs")
    out = [
        "",
        f"/// Manifest row: `pin {pin['pin']}` in affix_strip_fold_sync.txt.",
        f"/// {pin['note']}",
        "#[test]",
        f"fn {pin['pin']}() {{",
        f'    afx_target({lit(target)}, || {{',
    ]
    if kind == "affix_node":
        for case in pin["cases"]:
            words = case.get("argv") or [case["op"], case["name"], case["pat"]]
            argv = ", ".join(lit(w) for w in words)
            exp = case["expect"]
            out += [f"        let mut e = afx_call(&[{argv}]);", "        let fired = expr(&mut e);"]
            if exp is None:
                out += [
                    "        assert!(!fired,",
                    f'            "must keep {words} untouched");',
                    '        assert_eq!(afx_shape(&e), "call(param)");',
                ]
            else:
                out += [
                    "        assert!(fired,",
                    f'            "must fold {words}");',
                    f"        assert_eq!(afx_shape(&e), {lit(exp)});",
                ]
    elif kind == "affix_value":
        for case in pin["cases"]:
            argv = ", ".join(lit(w) for w in (case["op"], "v", case["lit"]))
            out += [
                f"        let mut e = afx_call(&[{argv}]);",
                f'        assert!(expr(&mut e), "must fold {case["op"]}{case["lit"]!r}");',
                f'        let got = afx_value_of(&e, {lit(case["value"])}).expect("AffixStrip");',
                f"        assert_eq!(got, {lit(case['expect'])});",
                f"        assert_eq!(afx_bash({lit(case['value'])}, {lit(case['op'])}, {lit(case['lit'])}), got,",
                '            "bash must print what the node evaluates to");',
            ]
    elif kind == "affix_pair":
        for case in pin["cases"]:
            ops = case["ops"]
            a, b = ops[0], ops[1]
            out += [
                f'        let mut short = afx_call(&[{lit(a)}, "v", {lit(case["lit"])}]);',
                f'        let mut long = afx_call(&[{lit(b)}, "v", {lit(case["lit"])}]);',
                "        assert!(expr(&mut short) && expr(&mut long));",
                "        assert_eq!(afx_shape(&short), afx_shape(&long),",
                f'            "{a} and {b} must be one strip for a literal");',
                f'        let sv = afx_value_of(&short, {lit(case["value"])}).expect("AffixStrip");',
                "        assert_eq!(sv, afx_value_of(&long, {0}).unwrap());".format(lit(case["value"])),
                f"        assert_eq!(sv, {lit(case['expect'])});",
                f"        assert_eq!(afx_bash({lit(case['value'])}, {lit(a)}, {lit(case['lit'])}), sv);",
                f"        assert_eq!(afx_bash({lit(case['value'])}, {lit(b)}, {lit(case['lit'])}), sv,",
                '            "the longest form must print the same as the shortest");',
            ]
    elif kind == "affix_star":
        for case in pin["cases"]:
            prefix = "true" if case["op"] == "#" else "false"
            out += [
                f'        let mut e = afx_call(&[{lit(case["op"])}, "v", {lit(case["pat"])}]);',
                f'        assert!(expr(&mut e), "the star shape must fold");',
                f'        assert_eq!(afx_shape(&e), "affix(prefix={prefix}, pattern={case["body"]})");',
                f'        let got = afx_value_of(&e, {lit(case["value"])}).expect("AffixStrip");',
                f"        assert_eq!(afx_bash({lit(case['value'])}, {lit(case['op'])}, {lit(case['pat'])}), got,",
                '            "the star form prints what the node prints");',
                f"        assert_eq!(afx_bash({lit(case['value'])}, {lit(case['literal_op'])}, {lit(case['body'])}), got,",
                '            "and that is the literal form the star collapses to");',
            ]
    elif kind == "affix_double_star":
        d = pin["delim"]
        v = pin["value"]
        out += [
            f'        let mut first = afx_call(&["#", "v", {lit("*" + d)}]);',
            f'        let mut last = afx_call(&["##", "v", {lit("*" + d)}]);',
            "        assert!(expr(&mut first) && expr(&mut last));",
            f'        assert_eq!(afx_shape(&first), "cut(head=false, first=true, delim={d})");',
            f'        assert_eq!(afx_shape(&last), "cut(head=false, first=false, delim={d})");',
            "        assert_ne!(afx_shape(&first), afx_shape(&last),",
            '            "#*X and ##*X are different nodes");',
            f"        assert_eq!(afx_bash({lit(v)}, \"#\", {lit('*' + d)}), \"bX\",",
            '            "bash keeps the tail after the FIRST match");',
            f"        assert_eq!(afx_bash({lit(v)}, \"##\", {lit('*' + d)}), \"\",",
            '            "and drops everything through the LAST match");',
        ]
    elif kind == "affix_nested":
        out += [
            "        let mut st = afx_nested();",
            "        assert!(stmt(&mut st), \"the visit must descend into echo args\");",
            "        let IrStmt::Expr(IrExpr::Call { args, .. }) = &st else { panic!(\"shape\") };",
            "        let IrExpr::Array(items) = &args[1] else { panic!(\"array\") };",
            '        assert_eq!(afx_shape(&items[0]), "affix(prefix=true, pattern=lit)");',
        ]
    else:
        raise SystemExit(f"unknown affix kind {kind}")
    out += ["    });", "}"]
    return out


TCF_HELPERS = r'''use super::*;
use crate::ir::{IrExpr, IrStmt, StrStyle};

fn tcf_s(x: &str) -> IrExpr {
    IrExpr::Str(x.to_string(), StrStyle::DoubleQuoted)
}

/// The argument at `index` of a one-statement call, after the transform.
fn tcf_arg_of(st: &[IrStmt], index: usize) -> Option<String> {
    let IrStmt::Expr(IrExpr::Call { args, .. }) = &st[0] else {
        return None;
    };
    match args.get(index) {
        Some(IrExpr::Str(v, _)) => Some(v.clone()),
        _ => None,
    }
}

/// Run the REAL transform on a `func(...)` call carrying `arg` at `index`.
/// `param` puts it in the third position (its default operand); everything
/// else in the first.
fn tcf_run(func: &str, arg: &str, index: usize) -> (bool, Option<String>) {
    let args = if index == 2 {
        vec![tcf_s(":-"), tcf_s("v"), tcf_s(arg)]
    } else {
        vec![tcf_s(arg)]
    };
    let mut st = vec![IrStmt::Expr(IrExpr::Call {
        func: func.to_string(),
        args,
    })];
    let changed = transform(&mut st);
    (changed, tcf_arg_of(&st, index))
}

/// What `bash -c cmd` prints, trailing newline included.
fn tcf_bash_out(cmd: &str) -> String {
    let out = std::process::Command::new("bash")
        .arg("-c")
        .arg(cmd)
        .output()
        .expect("bash");
    assert!(out.status.success(), "bash failed for {}", cmd);
    String::from_utf8(out.stdout).expect("utf8")
}

/// bash's exit status for a test script.
fn tcf_bash_status(script: &str) -> i32 {
    std::process::Command::new("bash")
        .arg("-c")
        .arg(script)
        .status()
        .expect("bash")
        .code()
        .expect("status")
}

/// `template` with `{}` replaced by `txt`, double-quoted when asked.
fn tcf_splice(template: &str, txt: &str, quoted: bool) -> String {
    template.replace(
        "{}",
        &if quoted {
            format!("\"{}\"", txt)
        } else {
            txt.to_string()
        },
    )
}

/// The original substitution's script.
fn tcf_orig(template: &str, cmd: &str, quoted: bool) -> String {
    tcf_splice(template, &format!("$({})", cmd), quoted)
}
'''


def emit_tcf_pin(pin: dict) -> list[str]:
    out = [
        "",
        "/// Manifest row: `pin %s` in text_capture_fold_sync.txt." % pin["pin"],
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % pin["pin"],
    ]
    kind = pin["kind"]
    if kind == "tcf_fold":
        for c in pin["cases"]:
            idx = c.get("index", 0)
            out.append('    let (changed, got) = tcf_run(%s, %s, %d);' % (lit(c["func"]), lit(c["arg"]), idx))
            if c["expect"] is None:
                out.append('    assert!(!changed, "the fold must refuse this operand");')
                out.append('    assert_eq!(got.as_deref(), Some(%s), "the operand is left untouched");' % lit(c["arg"]))
            else:
                out.append('    assert!(changed, "the fold must fire");')
                out.append('    assert_eq!(got.as_deref(), Some(%s), "the folded text");' % lit(c["expect"]))
    elif kind == "tcf_constant":
        for c in pin["cases"]:
            if c["expect"] is None:
                out.append('    assert_eq!(constant_output(%s), None);' % lit(c["cmd"]))
            else:
                out.append('    assert_eq!(constant_output(%s).as_deref(), Some(%s));' % (lit(c["cmd"]), lit(c["expect"])))
    elif kind == "tcf_safe":
        for c in pin["cases"]:
            out.append(
                '    assert_eq!(safe_repl(%s, %s), %s);'
                % (lit(c["repl"]), "true" if c["quoted"] else "false", "true" if c["expect"] else "false")
            )
    elif kind == "tcf_bash_const":
        for c in pin["cases"]:
            out.append('    let b = tcf_bash_out(%s);' % lit(c["cmd"]))
            out.append("    let b = b.strip_suffix('\\n').unwrap_or(&b);")
            out.append('    assert_eq!(b, %s, "bash prints it");' % lit(c["expect"]))
            out.append(
                '    assert_eq!(constant_output(%s).as_deref(), Some(%s), "the analysis agrees with bash");'
                % (lit(c["cmd"]), lit(c["expect"]))
            )
    elif kind == "tcf_bash_gate":
        for c in pin["cases"]:
            q = "true" if c["quoted"] else "false"
            out.append(
                '    let r = constant_output(%s).expect("the analysis must accept this one");'
                % lit(c["cmd"])
            )
            out.append('    assert!(safe_repl(&r, %s), "the gate must accept it");' % q)
            out.append('    let orig = tcf_orig(%s, %s, %s);' % (lit(c["template"]), lit(c["cmd"]), q))
            out.append('    let fold = tcf_splice(%s, &r, %s);' % (lit(c["template"]), q))
            out.append(
                '    assert_eq!(tcf_bash_status(&orig), tcf_bash_status(&fold),'
                ' "the folded operand behaves exactly like the substitution");'
            )
    else:
        raise SystemExit("unknown text_capture kind %s" % kind)
    out.append("}")
    return out


BCF_HELPERS = r'''use super::*;
use crate::ir::{InterpPart, IrExpr, IrStmt, StrStyle};

fn bcf_s(x: &str) -> IrExpr {
    IrExpr::Str(x.to_string(), StrStyle::DoubleQuoted)
}

/// The `echo ARG | bc` pipeline the pass cleans, wrapped in the
/// `capture(...)` call `transform_expr` keys on.
fn bcf_pipeline(arg: IrExpr) -> IrExpr {
    let echo = IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![bcf_s("echo"), IrExpr::Array(vec![arg])],
    })]);
    // the bc stage carries exactly one argument, like the source's shape check
    let bc = IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![bcf_s("bc")],
    })]);
    let pipe = IrExpr::Call {
        func: "pipeline".to_string(),
        args: vec![IrExpr::Array(vec![echo, bc])],
    };
    IrExpr::Call {
        func: "capture".to_string(),
        args: vec![IrExpr::Arrow(vec![IrStmt::Expr(pipe)])],
    }
}

/// Read echo's argument back out of the (possibly rewritten) pipeline.
fn bcf_echo_arg(st: &[IrStmt]) -> Option<String> {
    let IrStmt::Expr(IrExpr::Call { args, .. }) = &st[0] else {
        return None;
    };
    // capture(<Arrow([Expr(pipeline(<Array([echo stage, bc stage])>))])>)
    let Some(IrExpr::Arrow(outer)) = args.first() else {
        return None;
    };
    let IrStmt::Expr(IrExpr::Call { args: pa, .. }) = &outer[0] else {
        return None;
    };
    let Some(IrExpr::Array(stages)) = pa.first() else {
        return None;
    };
    let IrExpr::Arrow(body) = &stages[0] else {
        return None;
    };
    let IrStmt::Expr(IrExpr::Call { args: ea, .. }) = &body[0] else {
        return None;
    };
    let Some(IrExpr::Array(items)) = ea.get(1) else {
        return None;
    };
    match items.first() {
        Some(IrExpr::Str(v, _)) => Some(v.clone()),
        Some(IrExpr::Interpolate(parts)) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    InterpPart::Lit(t) => out.push_str(t),
                    InterpPart::Expr(_) => out.push_str("${x}"),
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// The `Interpolate` argument shape: `prefix ${mid} tail`.
fn bcf_interp(prefix: &str, mid: &str, tail: &str) -> IrExpr {
    IrExpr::Interpolate(vec![
        InterpPart::Lit(prefix.to_string()),
        InterpPart::Expr(Box::new(bcf_s(mid))),
        InterpPart::Lit(tail.to_string()),
    ])
}

fn bcf_run(arg: IrExpr) -> (bool, Option<String>) {
    let mut st = vec![IrStmt::Expr(bcf_pipeline(arg))];
    let changed = transform(&mut st);
    (changed, bcf_echo_arg(&st))
}

/// What the REAL `bc` prints for `text` on its stdin.
fn bcf_bc(text: &str) -> String {
    use std::io::Write;
    let mut c = std::process::Command::new("bc")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("bc");
    c.stdin
        .as_mut()
        .expect("stdin")
        .write_all(text.as_bytes())
        .expect("write");
    c.stdin
        .as_mut()
        .expect("stdin")
        .write_all(b"\n")
        .expect("newline");
    let out = c.wait_with_output().expect("bc");
    String::from_utf8(out.stdout).expect("utf8")
}
'''



def emit_bcf_pin(pin: dict) -> list[str]:
    out = [
        "",
        "/// Manifest row: `pin %s` in bc_float_clean_sync.txt." % pin["pin"],
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % pin["pin"],
    ]
    kind = pin["kind"]
    if kind == "bcf_fold":
        for c in pin["cases"]:
            if "arg" in c:
                out.append('    let (changed, got) = bcf_run(bcf_s(%s));' % lit(c["arg"]))
                if c["expect"] is None:
                    out.append('    assert!(!changed, "the strip must refuse this shape");')
                    out.append('    assert_eq!(got.as_deref(), Some(%s), "argument untouched");' % lit(c["arg"]))
                else:
                    out.append('    assert!(changed, "the strip must fire");')
                    out.append('    assert_eq!(got.as_deref(), Some(%s), "stripped text");' % lit(c["expect"]))
            else:
                out.append(
                    '    let (changed, got) = bcf_run(bcf_interp(%s, %s, %s));'
                    % (lit(c["prefix"]), lit(c["mid"]), lit(c["tail"]))
                )
                if c["expect"] is None:
                    out.append('    assert!(!changed, "the Interpolate last part must be refused");')
                else:
                    out.append('    assert!(changed, "the Interpolate last part must be stripped");')
                    out.append('    assert_eq!(got.as_deref(), Some(%s), "stripped interpolate");' % lit(c["expect"]))
    elif kind == "bcf_value":
        for c in pin["cases"]:
            out.append('    let (changed, got) = bcf_run(bcf_s(%s));' % lit(c["arg"]))
            out.append('    assert!(changed, "a value case must fold");')
            out.append('    let folded = got.expect("stripped argument");')
            out.append('    let before = bcf_bc(%s);' % lit(c["arg"]))
            out.append('    let after = bcf_bc(&folded);')
            out.append('    assert!(!before.trim().is_empty(), "bc must produce a value");')
            out.append(
                '    assert_eq!(before, after,'
                ' "bc prints the same value before and after the strip");'
            )
    else:
        raise SystemExit("unknown bc_float kind %s" % kind)
    out.append("}")
    return out



PIPELINES_HELPERS = r'''use super::*;

fn pg_s(x: &str) -> IrExpr {
    IrExpr::Str(x.to_string(), StrStyle::DoubleQuoted)
}

/// One pipeline stage: `cmd words...` inside the Arrow body the folds expect.
fn pg_stage(cmd: &str, words: &[&str]) -> IrExpr {
    IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            pg_s(cmd),
            IrExpr::Array(words.iter().map(|w| pg_s(w)).collect()),
        ],
    })])
}

/// `pipeline [stage ...]`.
fn pg_pipeline(stages: &[(&str, &[&str])]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "pipeline".to_string(),
        args: vec![IrExpr::Array(
            stages.iter().map(|(c, w)| pg_stage(c, w)).collect(),
        )],
    })
}

/// A bare `cmd words...` exec statement (comm, diff, sort FILE).
fn pg_call(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            pg_s(cmd),
            IrExpr::Array(words.iter().map(|w| pg_s(w)).collect()),
        ],
    })
}

/// The folded statement\'s printed text, when the fold emits an `Output`.
fn pg_out(st: &IrStmt) -> Option<String> {
    let IrStmt::Block(items) = st else { return None };
    match items.first() {
        Some(IrStmt::Output { value: IrExpr::Str(s, _), .. }) => Some(s.clone()),
        _ => None,
    }
}

/// The Perl the file folds emit for the runtime to execute.
fn pg_text(st: &IrStmt) -> Option<String> {
    match st {
        IrStmt::RawText(s) => Some(s.clone()),
        _ => None,
    }
}

/// `stmt > path` for the file folds.
fn pg_redirect(inner: IrStmt, path: &str) -> IrStmt {
    IrStmt::Redirect {
        inner: vec![inner],
        redirects: vec![crate::ir::IrRedirect {
            fd: Some(1),
            mode: "w".to_string(),
            target: pg_s(path),
            interpolate: false,
        }],
    }
}

/// A unique witness path; two tests never share one.
fn pg_tmp(tag: &str) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("sh2pin_{}_{}_{}", tag, std::process::id(), n))
        .to_string_lossy()
        .to_string()
}

fn pg_write(path: &str, body: &str) {
    std::fs::write(path, body).expect("write the witness");
}

/// stdout (lossy) and exit status of a child process.
fn pg_run(cmd: &str, args: &[&str]) -> (String, i32) {
    let out = std::process::Command::new(cmd)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {cmd}: {e}"));
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        out.status.code().unwrap_or(-1),
    )
}

/// The emitted Perl on its own, against the real files on disk.
fn pg_perl(code: &str) -> (String, i32) {
    // The rendered program ends with an END block that exits with
    // `$main_exit_code`; the fold's snippet only SETS it, so the wrapper is
    // what the runtime would do, not a change to the code under test.
    // The folds emit snippets written for the renderer's preamble: the
    // `use English` line (so `$INPUT_RECORD_SEPARATOR` IS `$/`) and the END
    // block that exits with `$main_exit_code`. Both are the RUNTIME the code
    // is emitted into, not a change to the code under test.
    let wrapped = format!(
        "use English qw(-no_match_vars $ERRNO $EVAL_ERROR \
         $INPUT_RECORD_SEPARATOR $OS_ERROR $PROGRAM_NAME);\n\
         sub __sh_num {{ my $__v = shift(); return 0 if !defined($__v) || $__v eq q{{}}; \
         no warnings qw(numeric); return 0 + $__v; }}\n{code}\n\
         exit(defined($main_exit_code) ? $main_exit_code : 0);"
    );
    let out = std::process::Command::new("perl")
        .args(["-e", &wrapped])
        .output()
        .expect("perl");
    if !out.status.success() || std::env::var("PIN_DEBUG").is_ok() {
        eprintln!(
            "perl: status={:?} stdout={:?} stderr={:?}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        eprintln!("code: {code}");
        eprintln!("wrapped: {wrapped}");
    }
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        out.status.code().unwrap_or(-1),
    )
}

fn pg_bash(script: &str) -> (String, i32) {
    pg_run("bash", &["-c", script])
}

/// `bash argv...` — no quoting layer, so a witness path needs no escaping.
fn pg_bash_argv(argv: &[&str]) -> (String, i32) {
    pg_run(argv[0], &argv[1..])
}

/// What the folded statement PRINTS: `Output` text directly, or the emitted
/// Perl run for real (the comm/diff/xargs/sort-file folds emit code).
fn pg_produced(st: &IrStmt) -> (String, i32) {
    if let Some(s) = pg_out(st) {
        return (s, 0);
    }
    let code = pg_text(st).expect("the fold must emit Output or RawText");
    pg_perl(&code)
}

/// `ls words... || echo arg` — the `|| echo` guard the ls fold rewrites.
fn pg_ls_or(words: &[&str], echo_arg: &str) -> IrStmt {
    IrStmt::Expr(IrExpr::BinOp {
        lhs: Box::new(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                pg_s("ls"),
                IrExpr::Array(words.iter().map(|w| pg_s(w)).collect()),
            ],
        }),
        op: BinOpKind::Or,
        rhs: Box::new(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                pg_s("echo"),
                IrExpr::Array(vec![pg_s(echo_arg)]),
            ],
        }),
    })
}

fn pg_clean(paths: &[String]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}
'''


def pg_words(words: list[str]) -> str:
    """A Rust expression list for words: `@name` is a witness-path variable."""
    out = []
    for w in words:
        out.append("&" + w[1:] if w.startswith("@") else lit(w))
    return ", ".join(out)


def pg_allocs(pin: dict, out: list[str]) -> list[str]:
    """Allocate the witness paths a pin needs; returns the tags in order."""
    tags = list(pin.get("tmp", []))
    for tag in pin.get("files", {}):
        if tag not in tags:
            tags.append(tag)
    if pin.get("redirect") and pin["redirect"] not in tags:
        tags.append(pin["redirect"])
    for tag in tags:
        out.append("    let %s = pg_tmp(%s);" % (tag, lit(tag)))
    for tag in tags:
        if tag in pin.get("files", {}):
            out.append("    pg_write(&%s, %s);" % (tag, lit(pin["files"][tag])))
    return tags


def pg_cmp_bash(pin: dict, out: list[str], primary: str) -> None:
    """Compare the shell's answer on the same witness, when the spec asks."""
    if "bash_argv" in pin:
        argv = pin["bash_argv"]
        out.append(
            "    let (bsh, bst) = pg_bash_argv(&[%s]);" % pg_words(argv)
        )
    elif "bash" in pin:
        out.append("    let (bsh, bst) = pg_bash(%s);" % lit(pin["bash"]))
    else:
        return
    if pin.get("bash_differs"):
        out.append(
            '    assert_ne!(bsh, %s, "DIVERGENCE: the fold and the shell differ here");'
            % primary
        )
    else:
        out.append('    assert_eq!(bsh, %s, "the shell agrees with the fold");' % primary)
        if pin.get("bash_status", True):
            out.append("    assert_eq!(bst, status);")


def emit_pipelines_pin(pin: dict) -> list[str]:
    """One test for a `shir_native_pipelines` pin: drive the REAL fold."""
    kind = pin["kind"]
    fold = pin["fold"]
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_pipelines_sync.txt." % pin["pin"],
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % pin["pin"],
    ]
    tags = pg_allocs(pin, out)
    if kind == "pipe":
        stages = ", ".join(
            "(%s, &[%s])" % (lit(c), pg_words(ws)) for c, ws in pin["stages"]
        )
        out.append("    let mut st = pg_pipeline(&[%s]);" % stages)
        if pin.get("fire", True):
            out += ["    assert!(%s(&mut st), \"the fold declined the witness\");" % fold]
            if pin.get("produced"):
                out.append("    let (got, status) = pg_produced(&st);")
            else:
                out.append("    let got = pg_out(&st).expect(\"the fold emits Output\");")
                out.append("    let status = 0;")
            out.append("    assert_eq!(got, %s);" % lit(pin["expect"]))
        else:
            out += [
                "    assert!(!%s(&mut st), \"the gate must refuse this witness\");" % fold,
                '    assert!(pg_out(&st).is_none(), "a refused shape is left untouched");',
            ]
        if pin.get("fire", True):
            pg_cmp_bash(pin, out, "got")
        if "contrast" in pin:
            con = pin["contrast"]
            cstages = ", ".join(
                "(%s, &[%s])" % (lit(c), pg_words(ws)) for c, ws in con["stages"]
            )
            out += [
                "    // the same witness under the contrasting flags: the",
                "    // difference the pin names, on identical input.",
                "    let mut other = pg_pipeline(&[%s]);" % cstages,
                '    assert!(%s(&mut other), "the contrast shape is also in the gate");' % fold,
                '    let other_out = pg_out(&other).expect("the contrast fold emits Output");',
            ]
            if "expect" in con:
                out.append("    assert_eq!(other_out, %s);" % lit(con["expect"]))
            else:
                out.append('    assert_eq!(other_out, got, "the two spellings agree");')
    elif kind == "cases":
        for case in pin["cases"]:
            if pin.get("call_form"):
                cmd, ws = case["stages"][0]
                out.append(
                    "    let mut st = pg_call(%s, &[%s]);" % (lit(cmd), pg_words(ws))
                )
            else:
                stages = ", ".join(
                    "(%s, &[%s])" % (lit(c), pg_words(ws)) for c, ws in case["stages"]
                )
                out.append("    let mut st = pg_pipeline(&[%s]);" % stages)
            if case.get("fire", True):
                out.append('    assert!(%s(&mut st), "the gate must accept this one");' % fold)
                if "expect" in case:
                    out.append(
                        "    assert_eq!(pg_out(&st).as_deref(), Some(%s));" % lit(case["expect"])
                    )
            else:
                out += [
                    '    assert!(!%s(&mut st), "the gate must refuse this one");' % fold,
                    '    assert!(pg_out(&st).is_none(), "a refused shape is left untouched");',
                ]
    elif kind == "fire_only":
        out.append(
            "    let mut st = pg_call(%s, &[%s]);" % (lit(pin["call"][0]), pg_words(pin["call"][1:]))
        )
        out.append('    assert!(%s(&mut st), "the fold must fire");' % fold)
        if "contains" in pin:
            out.append('    let code = pg_text(&st).expect("the fold emits Perl");')
            for frag in pin["contains"]:
                out.append(
                    '    assert!(code.contains(%s), "the emitted Perl must name it: {code}");'
                    % lit(frag)
                )
    elif kind == "ls_or":
        out.append(
            "    let mut st = pg_ls_or(&[%s], %s);"
            % (pg_words(pin["ls_words"]), lit(pin["echo_arg"]))
        )
        out += [
            '    assert!(%s(&mut st), "the fold must fire on the guard");' % fold,
            '    let code = pg_text(&st).expect("the fold emits Perl");',
            "    let (got, status) = pg_perl(&code);",
        ]
        if "expect_path" in pin:
            out.append(
                '    assert_eq!(got, format!("{}\\n", %s));' % pin["expect_path"]
            )
        else:
            out.append("    assert_eq!(got, %s);" % lit(pin["expect"]))
        if "expect_status" in pin:
            out.append("    assert_eq!(status, %d);" % pin["expect_status"])
        pg_cmp_bash(pin, out, "got")
    elif kind == "run":
        if pin.get("redirect"):
            out.append(
                "    let mut st = pg_redirect(pg_call(%s, &[%s]), &%s);"
                % (lit(pin["call"][0]), pg_words(pin["call"][1:]), pin["redirect"])
            )
        else:
            out.append(
                "    let mut st = pg_call(%s, &[%s]);"
                % (lit(pin["call"][0]), pg_words(pin["call"][1:]))
            )
        if not pin.get("fire", True):
            out += [
                '    assert!(!%s(&mut st), "the gate must refuse this shape");' % fold,
                '    assert!(pg_text(&st).is_none(), "a refused shape is left untouched");',
            ]
        else:
            out += [
                "    assert!(%s(&mut st), \"the fold declined the witness\");" % fold,
                '    let code = pg_text(&st).expect("the fold emits Perl");',
                '    if std::env::var("PIN_DEBUG").is_ok() { eprintln!("{code}"); }',
                '    if std::env::var("PIN_DEBUG").is_ok() { for p in [%s].iter() { eprintln!("{p}: {:?}", std::fs::read_to_string(p)); } }'
                % ", ".join("%s.as_str()" % t for t in tags),
                "    let (stdout, status) = pg_perl(&code);",
            ]
            if pin.get("redirect"):
                out += [
                    '    assert_eq!(stdout, "", "the redirect form writes the file");',
                    '    let got = std::fs::read_to_string(&%s).expect("the emitted Perl wrote it");'
                    % pin["redirect"],
                ]
            else:
                out.append("    let got = stdout;")
            out.append("    assert_eq!(got, %s);" % lit(pin["expect"]))
            if "expect_status" in pin:
                out.append("    assert_eq!(status, %d);" % pin["expect_status"])
            pg_cmp_bash(pin, out, "got")
    else:
        raise SystemExit("unknown pipelines kind %s" % kind)
    if tags and pin.get("cleanup", True):
        out.append(
            "    pg_clean(&[%s]);" % ", ".join("%s.clone()" % t for t in tags)
        )
    out.append("}")
    return out

STATUS_FOLDS_HELPERS = r'''use super::*;

fn sf_s(x: &str) -> IrExpr {
    IrExpr::Str(x.to_string(), StrStyle::DoubleQuoted)
}

/// `cmd words...` as an exec call expression.
fn sf_call(cmd: &str, words: &[&str]) -> IrExpr {
    IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            sf_s(cmd),
            IrExpr::Array(words.iter().map(|w| sf_s(w)).collect()),
        ],
    }
}

/// `cmd words...` as a statement.
fn sf_exec(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(sf_call(cmd, words))
}

/// `cmd words... 2>/dev/null` — the shape `native_rm_rf_stmt` accepts.
fn sf_stderr_null(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Redirect {
        inner: vec![sf_exec(cmd, words)],
        redirects: vec![crate::ir::IrRedirect {
            fd: Some(2),
            mode: "w".to_string(),
            target: sf_s("/dev/null"),
            interpolate: false,
        }],
    }
}

/// `cmd words... || true` — the other shape `native_rm_rf_stmt` accepts.
fn sf_or_true(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::BinOp {
        lhs: Box::new(sf_call(cmd, words)),
        op: BinOpKind::Or,
        rhs: Box::new(sf_call("true", &[])),
    })
}

/// `printf TEXT | cmd words...` — TEXT carries the two-character `\\n` the
/// printf builtin expands.
fn sf_pipe(text: &str, cmd: &str, words: &[&str]) -> IrStmt {
    let stage = |c: &str, ws: &[&str]| {
        IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                sf_s(c),
                IrExpr::Array(ws.iter().map(|w| sf_s(w)).collect()),
            ],
        })])
    };
    IrStmt::Expr(IrExpr::Call {
        func: "pipeline".to_string(),
        args: vec![IrExpr::Array(vec![stage("printf", &[text]), stage(cmd, words)])],
    })
}

fn sf_assign(name: &str, expr: IrExpr) -> IrStmt {
    IrStmt::Assign {
        targets: vec![AssignTarget { var: name.to_string(), sigil: None, indices: vec![] }],
        expr,
        asm: None,
    }
}

/// Append `print $NAME, "\\n"` INSIDE the fold's own Block when it has one, so
/// the witness reads the value the fold wrote (the block's `my` scope).
fn sf_observe(st: &mut IrStmt, name: &str) {
    let out = IrStmt::Output {
        value: IrExpr::Var(name.to_string(), None),
        newline: true,
        target: None,
    };
    match st {
        IrStmt::Block(items) => items.push(out),
        other => {
            let first = std::mem::replace(other, IrStmt::Block(vec![]));
            *other = IrStmt::Block(vec![first, out]);
        }
    }
}

/// The program the REAL Perl renderer writes: the folds emit statements, not
/// test-only text, so the renderer (not this test) supplies the runtime.
fn sf_prog(stmts: Vec<IrStmt>) -> crate::ir::IrProgram {
    crate::ir::IrProgram {
        imports: vec![],
        requires: vec![],
        stmts,
        subs: vec![],
        var_types: vec![],
        stmt_lines: vec![],
        var_lengths: vec![],
        var_const: vec![],
        var_lifetimes: vec![],
        var_nospace: vec![],
        var_storage: vec![],
        var_bash_env: vec![],
        var_int_widths: vec![],
    }
}

fn sf_run(stmts: Vec<IrStmt>) -> (String, i32) {
    let text = crate::ir::shir_to_perl(&sf_prog(stmts));
    if std::env::var("PIN_DEBUG").is_ok() {
        eprintln!("{text}");
    }
    sf_run_cmd("perl", &["-e", &text])
}

fn sf_run_cmd(cmd: &str, args: &[&str]) -> (String, i32) {
    let out = std::process::Command::new(cmd)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {cmd}: {e}"));
    if std::env::var("PIN_DEBUG").is_ok() {
        eprintln!(
            "{cmd}: status={:?} stdout={:?} stderr={:?}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        out.status.code().unwrap_or(-1),
    )
}

fn sf_sh(script: &str) -> (String, i32) {
    sf_run_cmd("bash", &["-c", script])
}

/// A unique witness path; two tests never share one.
fn sf_tmp(tag: &str) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("sh2sf_{}_{}_{}", tag, std::process::id(), n))
        .to_string_lossy()
        .to_string()
}

/// The text an `Output` fold wrote. The fold marks the value
/// `StrStyle::Raw` (the legacy generator supplies the quoting); the IR
/// renderer's Output arm quotes a `DoubleQuoted` Str, so this pin runs the
/// SAME BYTES through that arm — the fold's VALUE is what is under test.
fn sf_text(st: &IrStmt) -> String {
    match st {
        IrStmt::Block(items) => match items.first() {
            Some(IrStmt::Output { value: IrExpr::Str(s, _), .. }) => s.clone(),
            _ => panic!("the fold must emit an Output"),
        },
        _ => panic!("the fold must emit a Block"),
    }
}

fn sf_print(text: &str) -> (String, i32) {
    sf_run(vec![IrStmt::Output {
        value: IrExpr::Str(text.to_string(), StrStyle::DoubleQuoted),
        newline: false,
        target: None,
    }])
}

fn sf_mkdir(path: &str) {
    std::fs::create_dir_all(path).expect("create the witness dir");
}

fn sf_clean(path: &str) {
    let _ = std::fs::remove_dir_all(path);
    let _ = std::fs::remove_file(path);
}

'''

def emit_sf_pin(pin: dict) -> list[str]:
    """One cluster-G pin as a test that drives the real fold(s) and RUNS them.

    The fold writes IR statements, so the witness is the Perl the renderer
    emits for them (`shir_to_perl`) run by `perl`, with bash as the
    independent side wherever the law states agreement.
    """
    name = pin["pin"]
    k = pin["kind"]
    out = ["#[test]", "fn %s() {" % name]
    clean: list[str] = []

    def expect_block(indent: str, run: str):
        """stdout/status assertions for the `run` binding pair."""
        if pin.get("expect") is not None:
            out.append("%sassert_eq!(%s, %s);" % (indent, run, lit(pin["expect"])))
        if "expect_status" in pin:
            out.append(
                "%sassert_eq!(status, %d);" % (indent, pin["expect_status"])
            )

    if k in ("let", "declare"):
        out.append("    let mut pre: Vec<IrStmt> = Vec::new();")
        for var, val in pin.get("setup", []):
            out.append(
                "    pre.push(sf_assign(%s, IrExpr::Int(%d)));" % (lit(var), int(val))
            )
        fold = "native_literal_let_stmt" if k == "let" else "native_declare_typeset_stmt"
        words = [pin["word"]] if k == "let" else [pin.get("flag", ""), pin["word"]]
        words = [w for w in words if w]
        out.append(
            "    let mut st = sf_exec(%s, &[%s]);"
            % (lit("let" if k == "let" else "declare"), ", ".join(lit(w) for w in words))
        )
        out.append('    assert!(%s(&mut st), "the fold must fire");' % fold)
        out.append("    sf_observe(&mut st, %s);" % lit(pin["observe"]))
        out.append("    pre.push(st);")
        out.append("    let (got, status) = sf_run(pre);")
    elif k == "typeset_join":
        out.append(
            "    let mut st = sf_exec(\"typeset\", &[%s]);"
            % ", ".join(lit(w) for w in pin["words"])
        )
        out.append(
            '    assert!(normalize_literal_exec_words(&mut st), "the split assignment words join");'
        )
        out.append(
            '    assert!(native_declare_typeset_stmt(&mut st), "the typeset fold fires");'
        )
        out.append("    sf_observe(&mut st, %s);" % lit(pin["observe"]))
        out.append("    let (got, status) = sf_run(vec![st]);")
    elif k == "normalize":
        out.append(
            "    let mut st = sf_exec(%s, &[%s]);"
            % (lit(pin["cmd"]), ", ".join(lit(w) for w in pin["words"]))
        )
        out.append(
            '    assert!(!normalize_literal_exec_words(&mut st), '
            '"a non-assignment builtin keeps its words");'
        )
        out.append("    let (got, status) = sf_run(vec![st]);")
    elif k in ("trap", "trap_refuse"):
        out.append(
            "    let mut st = sf_exec(\"trap\", &[%s, %s]);"
            % (lit(pin["handler"]), lit(pin["signal"]))
        )
        if k == "trap_refuse":
            out.append(
                '    assert!(!native_trap_stmt(&mut st), '
                '"an unmodelled handler part refuses the fold");'
            )
            out.append('    assert!(matches!(st, IrStmt::Expr(_)), "the shell keeps the command");')
            out.append("}")
            return out
        out.append('    assert!(native_trap_stmt(&mut st), "the fold must fire");')
        out.append("    assert!(matches!(st, IrStmt::RawText(_)));")
        if "expect_text" in pin:
            out.append("    match &st {")
            out.append(
                '        IrStmt::RawText(t) => assert_eq!(t.as_str(), %s),' % lit(pin["expect_text"])
            )
            out.append('        _ => panic!("the trap fold emits raw Perl"),')
            out.append("    }")
        out.append("    let (got, status) = sf_run(vec![st]);")
    elif k in ("rm", "rm_refuse"):
        out.append("    let dir = sf_tmp(%s);" % lit(pin.get("tag", "rm")))
        if not pin.get("missing"):
            out.append("    sf_mkdir(&dir);")
        clean.append("dir.clone()")
        words = [w for w in pin["words"]]
        args = ", ".join(
            ("dir.as_str()" if w == "@DIR" else lit(w)) for w in words
        )
        shape = pin.get("shape", "or_true")
        out.append(
            '    let mut st = sf_%s("rm", &[%s]);'
            % ("stderr_null" if shape == "redirect2" else "or_true", args)
        )
        if k == "rm":
            out.append('    assert!(native_rm_rf_stmt(&mut st), "the fold must fire");')
            out.append("    assert!(matches!(st, IrStmt::RawText(_)));")
        else:
            out.append(
                '    assert!(!native_rm_rf_stmt(&mut st), "no -r, no fold (the shell keeps it)");'
            )
            out.append("    assert!(matches!(st, IrStmt::Expr(_)));")
        out.append("    let (got, status) = sf_run(vec![st]);")
        if pin.get("missing"):
            out.append(
                '    assert!(!std::path::Path::new(&dir).exists(), "the operand really is missing");'
            )
        else:
            out.append(
                '    assert!(std::path::Path::new(&dir).is_dir() == %s, "the directory witness");'
                % ("false" if pin.get("gone") else "true")
            )
        if pin.get("bash_dir"):
            out.append("    let d2 = sf_tmp(\"rmbash\");")
            out.append("    sf_mkdir(&d2);")
            clean.append("d2.clone()")
            out.append(
                '    let (bsh, bst) = sf_run_cmd("bash", &["-c", &format!("rm -rf {}", d2)]);'
            )
            out.append('    assert_eq!(bsh, got, "bash agrees with the fold");')
            out.append("    assert_eq!(bst, status);")
            out.append('    assert!(!std::path::Path::new(&d2).is_dir(), "bash removed its witness");')
    elif k == "subshell":
        out.append("    let mut st = IrStmt::Redirect {")
        out.append("        inner: vec![IrStmt::Subshell(vec![IrStmt::Expr(IrExpr::Call {")
        out.append('            func: "exec".to_string(),')
        out.append('            args: vec![')
        out.append('                sf_s("eval"),')
        out.append('                IrExpr::Array(vec![IrExpr::Call {')
        out.append('                    func: "getVar".to_string(),')
        out.append("                    args: vec![sf_s(%s)]," % lit(pin["var"]))
        out.append("                }]),")
        out.append("            ],")
        out.append("        })])],")
        out.append("        redirects: vec![crate::ir::IrRedirect {")
        out.append("            fd: Some(1),")
        out.append('            mode: "w".to_string(),')
        out.append('            target: sf_s("/dev/null"),')
        out.append("            interpolate: false,")
        out.append("        }],")
        out.append("    };")
        out.append(
            '    assert!(native_subshell_eval_noop_stmt(&mut st), "the fold must fire");'
        )
        out.append("    assert!(matches!(st, IrStmt::RawText(_)));")
        out.append("    let (got, status) = sf_run(vec![st]);")
    elif k == "perl_e":
        out.append(
            "    let mut st = sf_exec(\"perl\", &[%s]);"
            % ", ".join(lit(w) for w in ["-e"] + [pin["code"]] + pin.get("args", []))
        )
        out.append('    assert!(native_perl_e_stmt(&mut st), "the fold must fire");')
        out.append("    let (got, status) = sf_run(vec![st]);")
    elif k == "bash_script":
        out.append("    let script = sf_tmp(%s);" % lit(pin.get("tag", "script")))
        clean.append("script.clone()")
        out.append("    std::fs::write(&script, %s).expect(\"write the script\");" % lit(pin["script"]))
        args = ", ".join(
            ("script.as_str()" if w == "@SCRIPT" else lit(w)) for w in pin["argv"]
        )
        out.append('    let mut st = sf_exec("bash", &[%s]);' % args)
        out.append('    assert!(native_bash_script(&mut st), "the fold must fire");')
        out.append("    let (got, status) = sf_run(vec![st]);")
    elif k in ("sort", "perl_ne"):
        fold = "native_sort_stmt" if k == "sort" else "native_perl_ne_stmt"
        out.append(
            "    let mut st = sf_pipe(%s, %s, &[%s]);"
            % (
                lit(pin["input"]),
                lit("sort" if k == "sort" else "perl"),
                ", ".join(lit(w) for w in pin["words"]),
            )
        )
        out.append('    assert!(%s(&mut st), "the fold must fire");' % fold)
        out.append("    let text = sf_text(&st);")
        out.append("    let (got, status) = sf_print(&text);")
        out.append("    assert_eq!(text, %s);" % lit(pin["expect"]))
    else:
        raise SystemExit("unknown status_folds kind %s" % k)

    expect_block("    ", "got")
    if "bash_argv" in pin:
        av = pin["bash_argv"]
        out.append(
            "    let (bsh, bst) = sf_run_cmd(%s, &[%s]);"
            % (
                lit(av[0]),
                ", ".join(
                    (
                        "script.as_str()"
                        if a == "@SCRIPT"
                        else ("dir.as_str()" if a == "@DIR" else lit(a))
                    )
                    for a in av[1:]
                ),
            )
        )
        if pin.get("bash_differs"):
            out.append(
                '    assert_eq!(bsh, %s, "the shell diverges (pinned as a finding)");'
                % lit(pin.get("bash_expect", ""))
            )
            if "bash_status" in pin:
                out.append("    assert_eq!(bst, %d);" % pin["bash_status"])
        else:
            out.append('    assert_eq!(bsh, got, "bash agrees with the fold");')
            if pin.get("bash_status", True):
                out.append("    assert_eq!(bst, status);")
    if "bash" in pin:
        out.append("    let (bsh, bst) = sf_sh(%s);" % lit(pin["bash"]))
        if pin.get("bash_differs"):
            out.append(
                '    assert_eq!(bsh, %s, "the shell diverges (pinned as a finding)");'
                % lit(pin.get("bash_expect", ""))
            )
            if "bash_status" in pin:
                out.append("    assert_eq!(bst, %d);" % pin["bash_status"])
        else:
            out.append('    assert_eq!(bsh, got, "bash agrees with the fold");')
            if pin.get("bash_status", True):
                out.append("    assert_eq!(bst, status);")
    if clean:
        for c in clean:
            out.append("    sf_clean(&%s);" % c)
    out.append("}")
    return out



EMIT_HELPERS = r'''use super::*;

// Helpers for the hand-written-cluster specs (echo / perl_emit / files_invariant).

/// One `echo`/`printf` exec call as a statement.
fn re_exec(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            IrExpr::Str(cmd.to_string(), StrStyle::DoubleQuoted),
            IrExpr::Array(
                words.iter().map(|w| IrExpr::Str(w.to_string(), StrStyle::DoubleQuoted)).collect(),
            ),
        ],
    })
}

/// One redirect spec around `inner`.
fn re_redirect(inner: IrStmt, path: &str, mode: &str, fd: Option<i32>) -> IrStmt {
    IrStmt::Redirect {
        // record_file_write reads the inner as a Block wrapping the exec,
        // so the witness wraps it the way the source's own tests do.
        inner: vec![IrStmt::Block(vec![inner])],
        redirects: vec![crate::ir::IrRedirect {
            fd,
            mode: mode.to_string(),
            target: IrExpr::Str(path.to_string(), StrStyle::DoubleQuoted),
            interpolate: false,
        }],
    }
}

/// The real fold under test: the file-record half.
fn re_record(st: &mut IrStmt, files: &mut std::collections::HashMap<String, String>) -> bool {
    record_file_write(st, files)
}

/// A unique witness path.
fn re_tmp(tag: &str) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("sh2re_{}_{}_{}", tag, std::process::id(), n))
        .to_string_lossy()
        .to_string()
}

/// What bash writes to `path` for `cmd words` under `>`, as the oracle.
/// Every word is double-quoted so an embedded space or newline survives.
fn re_bash_file(cmd: &str, words: &[&str], path: &str, mode: &str) -> String {
    let _ = mode;
    let quoted: Vec<String> = words.iter().map(|w| format!("\"{}\"", w.replace('\\', "\\\\"))).collect();
    let script = format!("{} {} > {}", cmd, quoted.join(" "), path);
    let _ = std::fs::remove_file(path);
    let _ = std::process::Command::new("bash")
        .arg("-c")
        .arg(&script)
        .status()
        .expect("bash");
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The map entry the fold leaves for a path, as a string.
fn re_map_get<'a>(files: &'a std::collections::HashMap<String, String>, path: &str) -> Option<&'a str> {
    files.get(path).map(String::as_str)
}

/// Build `echo/printf words > path` (one fd-1 w spec) as a Redirect, the
/// shape the write fold reads.
fn rw_write(cmd: &str, words: &[&str], path: &str, mode: &str, fd: Option<i32>) -> IrStmt {
    let inner = IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            IrExpr::Str(cmd.to_string(), StrStyle::DoubleQuoted),
            IrExpr::Array(
                words.iter().map(|w| IrExpr::Str(w.to_string(), StrStyle::DoubleQuoted)).collect(),
            ),
        ],
    });
    IrStmt::Redirect {
        inner: vec![inner],
        redirects: vec![crate::ir::IrRedirect {
            fd,
            mode: mode.to_string(),
            target: IrExpr::Str(path.to_string(), StrStyle::DoubleQuoted),
            interpolate: false,
        }],
    }
}

/// Run the real write fold and return the Perl it emitted (or None if it
/// refused). The fold replaces the statement with a RawText snippet.
fn rw_fold(st: &mut IrStmt) -> Option<String> {
    let fired = native_echo_write_file_stmt(st);
    if !fired {
        return None;
    }
    match st {
        IrStmt::RawText(code) => Some(code.clone()),
        _ => None,
    }
}
'''

def emit_echo_pin(pin: dict) -> list[str]:
    """One echo/printf pin: run the REAL fold on a literal witness and
    check what it emits (fires / refuses, and the bytes when it fires)."""
    name = pin["pin"]
    # flat words: [cmd, arg1, arg2, ...]
    words = pin.get("words") or ["echo", "x"]
    cmd = words[0]
    args = words[1:]
    arg_rs = ", ".join(lit(a) for a in args)
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_echo_sync.txt." % name,
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % name,
        '    let mut stmt = re_exec("%s", &[%s]);' % (cmd, arg_rs),
        "    let fired = native_echo_stmt(&mut stmt) || native_printf_stmt(&mut stmt);",
    ]
    if pin.get("expect") is None:
        out += [
            '    assert!(!fired, "this shape must keep the shell-out");',
        ]
    else:
        out += [
            '    assert!(fired, "the fold must fire");',
            "    let text = match &stmt {",
            "        IrStmt::Block(items) => match items.first() {",
            "            Some(IrStmt::Output { value: IrExpr::Str(s, _), newline, .. }) => Some((s.clone(), *newline)),",
            "            _ => None,",
            "        },",
            "        _ => None,",
            "    };",
            '    let (text, newline) = text.expect("the fold must emit an Output");',
            '    let text = if newline { format!("{}\n", text) } else { text };',
            '    assert_eq!(text, %s, "the emitted bytes");' % lit(pin["expect"]),
        ]
    out.append("}")
    return out


def emit_record_pin(pin: dict) -> list[str]:
    """One files_invariant pin: the real record_file_write on a real witness,
    then bash's own bytes for the same write as the oracle."""
    name = pin["pin"]
    # flat words: [cmd, arg1, arg2, ...]
    words = pin.get("words") or ["echo"]
    cmd = words[0]
    args = words[1:]
    mode = pin.get("mode", "w")
    fd = pin.get("fd")
    arg_rs = ", ".join(lit(a) for a in args)
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_files_invariant_sync.txt." % name,
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % name,
        "    let mut files: std::collections::HashMap<String, String> = std::collections::HashMap::new();",
        '    let dir = re_tmp("dir");',
        '    std::fs::create_dir_all(&dir).expect("witness dir");',
        '    let path = format!("{}/f", dir);',
        '    let inner = re_exec("%s", &[%s]);' % (cmd, arg_rs),
        '    let mut stmt = re_redirect(inner, &path, "%s", %s);'
        % (mode, ("Some(%d)" % fd) if fd is not None else "None"),
        "    let fired = re_record(&mut stmt, &mut files);",
    ]
    if pin.get("expect") is None:
        out += [
            '    assert!(!fired, "the fold must refuse this shape");',
            '    assert!(!files.contains_key(&path), "a refused write records nothing");',
        ]
    else:
        out += [
            '    assert!(fired, "the fold must fire");',
            '    let want = re_bash_file("%s", &[%s], &path, "%s");' % (cmd, arg_rs, mode),
            '    let got = re_map_get(&files, &path).expect("the map holds the write");',
            '    assert_eq!(got, want.as_str(), "the map holds bash\'s bytes");',
        ]
    out.append("    let _ = &stmt;")
    out.append("    let _ = &dir;")
    out.append("}")
    return out


def emit_perl_emit_pin(pin: dict) -> list[str]:
    """Dispatch a perl_emit pin to the emitter its kind names: `perl_e` for
    the native_perl_e_stmt fold, `perl_prefix` for perl_print_prefix, `perl_ne`
    for the native_perl_ne_stmt line fold."""
    kind = pin.get("kind")
    if kind == "perl_prefix":
        return emit_perl_prefix_pin(pin)
    if kind == "perl_ne":
        return emit_perl_ne_pin(pin)
    return emit_perl_e_pin(pin)


def emit_perl_ne_pin(pin: dict) -> list[str]:
    """One perl_emit `-ne` pin: run the REAL native_perl_ne_stmt fold on a
    literal `printf` producer and check the emitted Output text (or refusal),
    with bash as the independent side when the pin names a shell command."""
    name = pin["pin"]
    words = pin["words"]
    arg_rs = ", ".join(lit(w) for w in words)
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_perl_emit_sync.txt." % name,
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % name,
        '    let mut st = sf_pipe(%s, "perl", &[%s]);' % (lit(pin["input"]), arg_rs),
    ]
    if pin.get("expect") is not None:
        out += [
            '    assert!(native_perl_ne_stmt(&mut st), "the perl -ne fold must fire");',
            "    let text = sf_text(&st);",
            "    let (got, status) = sf_print(&text);",
            "    assert_eq!(text, %s);" % lit(pin["expect"]),
        ]
        if "bash" in pin:
            out += [
                "    let (bsh, bst) = sf_sh(%s);" % lit(pin["bash"]),
                '    assert_eq!(bsh, got, "bash agrees with the fold");',
                "    assert_eq!(bst, status);",
            ]
    else:
        out += [
            '    assert!(!native_perl_ne_stmt(&mut st), "this handler must keep the shell-out");',
        ]
    out.append("}")
    return out


def emit_perl_e_pin(pin: dict) -> list[str]:
    """One perl_emit pin: run the REAL native_perl_e_stmt fold and read the
    emitted @ARGV prelude out of the emitted source, so the test checks the
    fold's actual output text, not just that it fires."""
    name = pin["pin"]
    words = pin.get("words") or ["-e", "print scalar(@ARGV)", "a$b", "c"]
    arg_rs = ", ".join(lit(w) for w in words)
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_perl_emit_sync.txt." % name,
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % name,
        '    let mut stmt = re_exec("perl", &[%s]);' % arg_rs,
    ]
    if pin.get("expect") is not None:
        out += [
            '    assert!(native_perl_e_stmt(&mut stmt), "the perl -e fold must fire");',
            "    let src = match &stmt {",
            "        IrStmt::Block(items) => {",
            "            let mut out = String::new();",
            "            for s in items {",
            '                if let IrStmt::Expr(IrExpr::RawExpr(code)) = s { out.push_str(code); }',
            "            }",
            "            out",
            "        }",
            "        _ => String::new(),",
            "    };",
            '    assert!(src.contains(%s), "the @ARGV prelude must carry the words in order: {src}");'
            % lit(pin["expect"]),
        ]
    else:
        out += [
            '    assert!(!native_perl_e_stmt(&mut st), "this shape must keep the shell-out");',
        ]
    out.append("    let _ = &stmt;")
    out.append("}")
    return out


def emit_redirect_write_pin(pin: dict) -> list[str]:
    """One redirect pin: run the REAL native_echo_write_file_stmt fold on a
    real witness and assert on the Perl it emitted (or its refusal)."""
    name = pin["pin"]
    # The generated fn name: the pin's own, unless the manifest names a
    # different test (a pin name shared with another spec in the same module).
    test = pin.get("test", name)
    words = pin.get("words") or ["echo"]
    cmd = words[0]
    args = words[1:]
    arg_rs = ", ".join(lit(a) for a in args)
    mode = pin.get("mode", "w")
    fd = pin.get("fd")
    path = pin.get("path", "f")
    computed = pin.get("computed_target", False)
    two_specs = pin.get("two_specs", False)
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_redirect_sync.txt." % name,
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % test,
    ]
    if computed:
        out += [
            "    let inner = IrStmt::Expr(IrExpr::Call {",
            '        func: "exec".to_string(),',
            "        args: vec![",
            '            IrExpr::Str(%s.to_string(), StrStyle::DoubleQuoted),' % lit(cmd),
            "            IrExpr::Array(vec![" + ", ".join("IrExpr::Str(%s.to_string(), StrStyle::DoubleQuoted)" % lit(a) for a in args) + "]),",
            "        ],",
            "    });",
            "    let mut stmt = IrStmt::Redirect {",
            "        inner: vec![inner],",
            "        redirects: vec![crate::ir::IrRedirect {",
            "            fd: %s," % ("Some(%d)" % fd if fd is not None else "None"),
            '            mode: %s.to_string(),' % lit(mode),
            "            target: IrExpr::Call { func: \"getVar\".to_string(), args: vec![IrExpr::Str(%s.to_string(), StrStyle::DoubleQuoted)] }," % lit(path),
            "            interpolate: false,",
            "        }],",
            "    };",
        ]
    elif two_specs:
        # Two redirect specs: the fold must refuse (it knows one output).
        out += [
            "    let mut stmt = rw_write(%s, &[%s], %s, %s, %s);"
            % (lit(cmd), arg_rs, lit(path), lit(mode), ("Some(%d)" % fd) if fd is not None else "None"),
            "    if let IrStmt::Redirect { redirects, .. } = &mut stmt {",
            "        redirects.push(crate::ir::IrRedirect {",
            "            fd: None,",
            '            mode: "w".to_string(),',
            "            target: IrExpr::Str(%s.to_string(), StrStyle::DoubleQuoted)," % lit("g"),
            "            interpolate: false,",
            "        });",
            "    }",
        ]
    else:
        out += [
            "    let mut stmt = rw_write(%s, &[%s], %s, %s, %s);"
            % (lit(cmd), arg_rs, lit(path), lit(mode), ("Some(%d)" % fd) if fd is not None else "None"),
        ]
    has_content = bool(pin.get("expect_contains") or pin.get("expect_absent"))
    if pin.get("expect") is None and not has_content:
        out += [
            '    assert!(rw_fold(&mut stmt).is_none(), "this shape must keep the shell-out");',
        ]
    else:
        out += [
            '    let code = rw_fold(&mut stmt).expect("the fold must fire");',
        ]
        for frag in pin.get("expect_contains", []):
            out.append('    assert!(code.contains(%s), "the emitted Perl must contain it: {code}");' % lit(frag))
        for frag in pin.get("expect_absent", []):
            out.append('    assert!(!code.contains(%s), "the emitted Perl must not contain it: {code}");' % lit(frag))
    out.append("}")
    return out


def emit_perl_prefix_pin(pin: dict) -> list[str]:
    """One perl_emit pin for perl_print_prefix: the fold decodes the known
    escapes and refuses the undefined one, keeping the shell-out."""
    name = pin["pin"]
    out = [
        "",
        "/// Manifest row: `pin %s` in shir_native_perl_emit_sync.txt." % name,
        "/// " + pin["note"],
        "#[test]",
        "fn %s() {" % name,
        '    assert_eq!(perl_print_prefix(%s), Some(%s.to_string()), "the fold decodes the known escapes");'
        % (lit(pin["input"]), lit(pin["expect"])),
        '    assert_eq!(perl_print_prefix(%s), None, "an undefined escape must refuse");'
        % lit(pin["refuse_input"]),
        "}",
    ]
    return out


PROC_HELPERS = '''use super::*;
use crate::ir::{IrExpr, IrRedirect, IrStmt, StrStyle};

fn ps_str(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

fn ps_words(words: &[&str]) -> Vec<IrExpr> {
    words.iter().map(|w| ps_str(w)).collect()
}

fn ps_exec_call(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![ps_str(cmd), IrExpr::Array(ps_words(words))],
    })
}

fn ps_loop() -> IrStmt {
    IrStmt::While {
        cond: IrExpr::Bool(true),
        body: vec![],
    }
}

/// A redirect whose spec is a process substitution: mode "process-in" or
/// "process-out", target the producer's shell text.
fn ps_redir_proc(inner: Vec<IrStmt>, mode: &str, target: &str) -> IrStmt {
    IrStmt::Redirect {
        inner,
        redirects: vec![IrRedirect {
            fd: None,
            mode: mode.to_string(),
            target: ps_str(target),
            interpolate: false,
        }],
    }
}

/// The call-form redirect: `redirect(Arrow([exec …]), [spec …])`.
fn ps_call_redirect(mode: &str, target: &str, cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "redirect".to_string(),
        args: vec![
            IrExpr::Arrow(vec![ps_exec_call(cmd, words)]),
            IrExpr::Array(vec![IrExpr::Object(vec![
                ("mode".to_string(), ps_str(mode)),
                ("target".to_string(), ps_str(target)),
            ])]),
        ],
    })
}
'''

FAMILIES = {
    "f1": (RUST_HELPERS, emit_pin),
    "status_reads": (STATUS_HELPERS, emit_status_pin),
    "uae": (UAE_HELPERS, emit_uae_pin),
    "process_subst": (PROC_HELPERS, emit_process_subst_pin),
    "affix": (AFFIX_HELPERS, emit_affix_pin),
    "grep": (GREP_HELPERS, emit_grep_pin),
    "pipeline": (PIPELINE_HELPERS, emit_pipeline_pin),
    "command_v": (COMMAND_V_HELPERS, emit_command_v_pin),
    "command_noop_cond": (COMMAND_NOOP_COND_HELPERS, emit_command_noop_cond_pin),
    "text_capture": (TCF_HELPERS, emit_tcf_pin),
    "bc_float": (BCF_HELPERS, emit_bcf_pin),
    "pipelines": (PIPELINES_HELPERS, emit_pipelines_pin),
    "status_folds": (STATUS_FOLDS_HELPERS, emit_sf_pin),
    "shir_native_echo": (EMIT_HELPERS, emit_echo_pin),
    "shir_native_perl_emit": (EMIT_HELPERS, emit_perl_emit_pin),
    "shir_native_files_invariant": (EMIT_HELPERS, emit_record_pin),
    "perl_prefix": (EMIT_HELPERS, emit_perl_prefix_pin),
    "shir_native_redirect": (EMIT_HELPERS, emit_redirect_write_pin),
}


def sibling_specs(spec: dict) -> list[tuple[str, dict]]:
    """Every spec that writes the same generated module, sorted by file name.

    One module may host several specs: `src/transforms/native_pin_tests.rs`
    carries the F1 head/tail/sort pins AND the pipelines cluster, because both
    families drive folds that live in `shir_native_stmt.rs` and the test module
    must be a CHILD of that file to reach them. Regenerating from any sibling
    rewrites the module from all of them, so no spec can clobber another.
    """
    d = os.path.join(HERE, "pin_specs")
    out = []
    for f in sorted(os.listdir(d)):
        if not f.endswith(".json"):
            continue
        sp = json.load(open(os.path.join(d, f), encoding="utf-8"))
        if sp["rust_file"] == spec["rust_file"]:
            out.append((f, sp))
    return out


def render_group(items: list[tuple[str, dict]]) -> str:
    names = ", ".join(f for f, _ in items)
    out = [
        "// @generated by proofs/verus/gen_pin_tests.py from proofs/verus/pin_specs/"
        + (names if len(items) == 1 else "{" + names + "}"),
        "// DO NOT EDIT: regenerate with `python3 proofs/verus/gen_pin_tests.py "
        + (items[0][1] and "" or "")
        + "<one of the specs named here> --emit`.",
        "// Each test mirrors one [pins] row of the manifest its spec names and drives",
        "// the REAL function the proof models (never a copy of it).",
    ]
    for f, sp in items:
        out.append("//   %s -> %s_sync.txt" % (f, sp["manifest"]))
        for line in sp.get("header", []):
            out.append("//     " + line)
    out.append("")
    seen: list[str] = []
    for _, sp in items:
        helpers, _ = FAMILIES[sp.get("family", "f1")]
        if helpers not in seen:
            seen.append(helpers)
    for h in seen:
        out.extend(h.rstrip("\n").splitlines())
    for _, sp in items:
        _, emit = FAMILIES[sp.get("family", "f1")]
        for pin in sp["pins"]:
            out.extend(emit(pin))
    return "\n".join(out) + "\n"


def render(spec: dict) -> str:
    return render_group(sibling_specs(spec))


def ensure_registration(spec: dict) -> bool:
    path = os.path.join(REPO, spec["register_in"])
    text = open(path, encoding="utf-8").read()
    if 'path = "%s"' % os.path.basename(spec["rust_file"]) in text:
        return False
    with open(path, "a", encoding="utf-8") as fh:
        if not text.endswith("\n"):
            fh.write("\n")
        fh.write(spec["register_block"])
    return True


def manifest_path(spec: dict) -> str:
    return os.path.join(REPO, spec["manifest_dir"], spec["manifest"] + "_sync.txt")


def check_rows(spec: dict, text: str) -> list[str]:
    """Every spec pin must be a real manifest row; no duplicates either way."""
    listed = re.findall(r"^pin\s+(\w+)", text, re.M)
    problems = []
    for pin in spec["pins"]:
        if listed.count(pin["pin"]) != 1:
            problems.append(
                f"spec pin {pin['pin']} appears {listed.count(pin['pin'])} time(s) "
                f"in the manifest (want exactly 1)"
            )
    return problems


def run_tests(names: list[str]) -> dict[str, bool]:
    cmd = ["cargo", "test", "--lib", "pin_tests", "--", "--test-threads", "1"]
    print(f"$ {' '.join(cmd)}   (in {REPO})", flush=True)
    proc = subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, timeout=1800)
    out = proc.stdout + proc.stderr
    verdicts: dict[str, bool] = {}
    for full, verdict in re.findall(r"test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)", out):
        base = full.split("::")[-1]
        if base in names:
            verdicts[base] = verdicts.get(base, True) and verdict == "ok"
    if proc.returncode != 0 and not verdicts:
        print(out[-3000:], file=sys.stderr)
    return verdicts


def flip(spec: dict, text: str, passed: set[str]) -> tuple[str, list[str]]:
    """Flip pin rows to MAPPED and make sure every passed pin HAS a PASS row.

    A manifest may list only some pins in [exec] (shir_native_f1 lists four of
    eleven), so a flipped pin with no exec row would be `MAPPED but unrun` to
    check_sync — the exact contradiction this script exists to prevent. Missing
    PASS rows are therefore appended at the end of the [exec] section.

    A pin can share its NAME with another spec's pin (the redirect proof has a
    `pin_n_clears_the_newline` that is a different test from echo's), so the
    manifest must name the ACTUAL generated test, not always the pin name.
    `pin_to_test` carries each pin's emitted test name (the spec's `test`
    override when it has one).
    """
    pin_to_test = {p["pin"]: p.get("test", p["pin"]) for p in spec["pins"]}
    changed = []
    lines = text.splitlines()
    have_exec: set[str] = set()
    for i, line in enumerate(lines):
        # Two row spellings are in use: `pin X -> UNMIRRORED (...)` (F1) and
        # `pin X: UNMIRRORED (...)` (the status_reads manifests).
        m = re.match(r"^pin\s+(\w+)\s*:?\s*(?:->\s*)?UNMIRRORED", line)
        if m and m.group(1) in passed:
            t = pin_to_test.get(m.group(1), m.group(1))
            lines[i] = f"pin {m.group(1)} -> test {t}: MAPPED"
            changed.append(m.group(1))
            continue
        # The other direction: a MAPPED row whose test no longer passes must
        # NOT keep claiming execution. Demote it so the manifest cannot read as
        # evidence for a test that is red (or missing).
        m = re.match(r"^pin\s+(\w+)\s*(?:->\s*)?test\s+\w+\s*:\s*MAPPED", line)
        if m and m.group(1) not in passed:
            lines[i] = (
                f"pin {m.group(1)} -> UNMIRRORED (its generated test is red: "
                f"see proofs/verus/gen_pin_tests.py)"
            )
            changed.append(m.group(1))
            continue
        # A MAPPED row that names a hand-written test is re-pointed at the
        # generated one: the evidence must be the test this script ran.
        if m and m.group(1) in passed:
            t = pin_to_test.get(m.group(1), m.group(1))
            want = f"pin {m.group(1)} -> test {t}: MAPPED"
            if line != want:
                lines[i] = want
                changed.append(m.group(1))
            continue
        m = re.match(r"^exec\s+(\w+)", line)
        if not m:
            continue
        pin = m.group(1)
        have_exec.add(pin)
        if pin in passed:
            lines[i] = f"exec {pin} ({pin_to_test.get(pin, pin)}): PASS"
        elif "MAPPED" in line or "PASS" in line:
            lines[i] = f"exec {pin}: UNMIRRORED (its generated test is red)"
    missing = [p for p in passed if p not in have_exec]
    if missing:
        if "[exec]" not in lines:
            lines += ["", "[exec]"]
        # Append inside [exec]: after the last exec line, else after the header.
        last = max(
            (i for i, l in enumerate(lines) if l.startswith("exec ")),
            default=lines.index("[exec]"),
        )
        for off, pin in enumerate(sorted(missing), start=1):
            lines.insert(last + off, f"exec {pin} ({pin}): PASS")
            changed.append(pin)
    return "\n".join(lines) + "\n", changed


def main() -> int:
    spec_path = sys.argv[1] if len(sys.argv) > 1 and not sys.argv[1].startswith("--") else None
    flags = [a for a in sys.argv[1:] if a.startswith("--")]
    if not spec_path:
        spec_path = os.path.join(HERE, "pin_specs", "f1_head_tail.json")
    spec = json.load(open(spec_path, encoding="utf-8"))
    group = sibling_specs(spec)
    if not group:
        group = [(os.path.basename(spec_path), spec)]

    # Every spec's pins must be real rows of its own manifest.
    texts: dict[str, str] = {}
    problems: list[str] = []
    for f, sp in group:
        mp = manifest_path(sp)
        texts[mp] = open(mp, encoding="utf-8").read()
        problems += [f"{f}: {p}" for p in check_rows(sp, texts[mp])]
    if problems:
        for p in problems:
            print(f"FAIL {p}", file=sys.stderr)
        return 1

    if "--emit" in flags or "--run" in flags:
        rust = os.path.join(REPO, spec["rust_file"])
        open(rust, "w", encoding="utf-8").write(render_group(group))
        total = sum(len(sp["pins"]) for _, sp in group)
        print(
            f"wrote {os.path.relpath(rust, REPO)} ({total} tests from "
            f"{len(group)} spec(s))"
        )
        if ensure_registration(spec):
            print(f"registered the test module at the end of {spec['register_in']}")

    if not ("--run" in flags or "--check" in flags):
        return 0

    # A pin name may be listed by several sibling specs; its generated test
    # name is the spec's `test` override (default: the pin name). Check every
    # generated test, not just the pin names.
    tests_of = [(sp, p, p.get("test", p["pin"])) for _, sp in group for p in sp["pins"]]
    all_tests = [t for _, _, t in tests_of]
    verdicts = run_tests(all_tests)
    passed_tests = {n for n, ok in verdicts.items() if ok}
    passed = {p["pin"] for _, p, t in tests_of if t in passed_tests}
    for _, sp in group:
        for pin in sp["pins"]:
            state = "PASS" if pin["pin"] in passed else "FAIL/MISSING"
            print(f"  {pin['pin']}: {state}")

    if "--check" in flags:
        return 0 if len(passed_tests) == len(set(all_tests)) else 1

    red = 0
    for f, sp in group:
        mp = manifest_path(sp)
        # Only THIS spec's pins may touch its manifest: a sibling spec's
        # verdicts would add exec rows for pins the manifest never lists.
        own = {p["pin"] for p in sp["pins"] if p.get("test", p["pin"]) in passed_tests}
        new_text, changed = flip(sp, texts[mp], own)
        if changed:
            open(mp, "w", encoding="utf-8").write(new_text)
            print(f"updated {len(changed)} row(s) in {os.path.relpath(mp, REPO)}")
        red += sum(1 for p in sp["pins"] if p.get("test", p["pin"]) not in passed_tests)
    if red:
        print(f"{red} test(s) did not pass; those rows stay UNMIRRORED", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
