//! Executed witnesses for the Verus models in `proofs/verus/` that described
//! C-backend decisions but had no source test: c_eqne_emit, c_eval_inline,
//! c_expand_order, c_int_helpers, c_join_ifs, c_op_promote.
//!
//! Each test calls the real renderer (or the real helper it models) and
//! asserts the concrete emitted text/value, so a change in the source breaks
//! the test.

use super::*;
use crate::ir::{ArithAst, AssignTarget, BinOpKind, IrProgram, IrStmt, IrExpr, StrStyle};

fn w(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

fn assign(var: &str, expr: IrExpr) -> IrStmt {
    IrStmt::Assign {
        targets: vec![AssignTarget {
            var: var.to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr,
        asm: None,
    }
}

fn prog(stmts: Vec<IrStmt>) -> IrProgram {
    IrProgram {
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

fn eval_builtin(text: IrExpr) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "builtin".to_string(),
        args: vec![w("eval"), IrExpr::Array(vec![text])],
    })
}

// ── c_eqne_emit ────────────────────────────────────────────────────────

/// `pin pin_text_homed_pair_sound`: a comparison with a literal text
/// operand takes the strcmp arm, and both sides pass through `_sh_sc`.
#[test]
fn text_pair_equal_uses_strcmp() {
    let eq = IrExpr::BinOp {
        lhs: Box::new(IrExpr::Var("x".to_string(), None)),
        op: BinOpKind::Eq,
        rhs: Box::new(w("2")),
    };
    let out = shir_to_c(&prog(vec![assign("z", eq)]));
    assert!(out.contains("strcmp("), "the string arm was not taken:\n{out}");
    assert!(out.contains("_sh_sc("), "no NULL-safe read:\n{out}");
}

/// `pin pin_null_sc_restores`: an UNSET variable compared with the empty
/// literal still reads through `_sh_sc`, which maps NULL to "".
#[test]
fn unset_compared_to_empty_uses_sh_sc() {
    let eq = IrExpr::BinOp {
        lhs: Box::new(IrExpr::Var("never_set".to_string(), None)),
        op: BinOpKind::Eq,
        rhs: Box::new(w("")),
    };
    let out = shir_to_c(&prog(vec![assign("z", eq)]));
    assert!(out.contains("strcmp("), "the string arm was not taken:\n{out}");
    assert!(
        out.contains("_sh_sc(never_set)"),
        "the unset read is not NULL-safe:\n{out}"
    );
}

/// `pin pin_numeric_pair_raw_sound`: two int-homed operands compare with the
/// raw C operator, never strcmp.
#[test]
fn two_int_operands_compare_raw() {
    let mut p = prog(vec![assign(
        "z",
        IrExpr::BinOp {
            lhs: Box::new(IrExpr::Var("i".to_string(), None)),
            op: BinOpKind::Eq,
            rhs: Box::new(IrExpr::Var("j".to_string(), None)),
        },
    )]);
    p.var_types = vec![
        ("i".to_string(), crate::ir::IrType::Int),
        ("j".to_string(), crate::ir::IrType::Int),
    ];
    let out = shir_to_c(&p);
    assert!(!out.contains("strcmp("), "a numeric pair took strcmp:\n{out}");
    assert!(out.contains(" == "), "no raw comparison:\n{out}");
}

// ── c_eval_inline ─────────────────────────────────────────────────────

/// `pin stores_top_zero`: a literal `eval '<text>'` is lowered to the
/// statements of the text BEFORE the census, so the store is top level and
/// the name gets a declaration (the measured 063_12 fix).
#[test]
fn literal_eval_is_spliced_before_the_census() {
    let spliced = static_eval_stmts(&eval_builtin(w("result=7")))
        .expect("a literal eval must lower to its statements");
    assert_eq!(spliced.len(), 1);
    assert!(
        matches!(&spliced[0], IrStmt::Assign { targets, .. }
            if targets.len() == 1 && targets[0].var == "result"),
        "the spliced statement is not the store: {:?}",
        spliced[0]
    );
    let mut p = prog(vec![
        eval_builtin(w("result=7")),
        assign(
            "seen",
            IrExpr::Call {
                func: "getVar".to_string(),
                args: vec![w("result")],
            },
        ),
    ]);
    p.var_types = vec![("seen".to_string(), crate::ir::IrType::Str)];
    let out = shir_to_c(&p);
    assert!(
        !out.contains("_sh_env(\"result\")"),
        "the spliced store was invisible to the census:\n{out}"
    );
}

/// The other half of `pin stores_top_zero`: an OPAQUE text (`eval "$x"`)
/// is not expanded, so its store stays outside the census. This is the
/// documented gap, asserted so it cannot silently change.
#[test]
fn dynamic_eval_stays_opaque() {
    assert!(
        static_eval_stmts(&eval_builtin(IrExpr::Var("x".to_string(), None))).is_none(),
        "a dynamic eval must not be spliced"
    );
}

// ── c_expand_order ────────────────────────────────────────────────────

/// `pin read_before_colon_store` / `pin colon_store_before_read`: the
/// statement scan that turns on positional snapshots fires on an element
/// store (`${a[0]:=z}`) and on `${a[0]=z}`, but not on a scalar store.
#[test]
fn element_store_scan_sees_a_colon_assign() {
    let elem = |op: &str, name: &str| {
        IrStmt::Expr(IrExpr::Call {
            func: "param".to_string(),
            args: vec![w(op), w(name), w("z")],
        })
    };
    assert!(
        Render::stmt_has_elem_assign(&elem(":=", "a[0]")),
        "an element `:=` store must arm the per-position snapshot"
    );
    assert!(
        Render::stmt_has_elem_assign(&elem("=", "a[0]")),
        "an element `=` store must arm the per-position snapshot"
    );
    assert!(
        !Render::stmt_has_elem_assign(&elem(":=", "x")),
        "a scalar `:=` is not an ELEMENT store"
    );
    assert!(
        !Render::stmt_has_elem_assign(&elem("#", "a[0]")),
        "a plain element read is not a store"
    );
}

// ── c_int_helpers ─────────────────────────────────────────────────────

/// `pin pin_isqrt_node_shape`: `int(n**0.5)` renders the exact Newton
/// helper `_sh_isqrt`, never the generic stub.
#[test]
fn isqrt_renders_the_newton_helper() {
    let mut p = prog(vec![assign(
        "r",
        IrExpr::Call {
            func: "isqrt".to_string(),
            args: vec![IrExpr::Arith(
                Box::new(ArithAst::Cast {
                    ty: crate::ir::IrType::Int64,
                    arg: Box::new(ArithAst::Num(16)),
                }),
                None,
            )],
        },
    )]);
    p.var_types = vec![("r".to_string(), crate::ir::IrType::Int)];
    let out = shir_to_c(&p);
    assert!(out.contains("_sh_isqrt("), "isqrt not native:\n{out}");
    assert!(!out.contains("sh2_isqrt"), "isqrt fell into a stub:\n{out}");
    // Shape was all this pin used to check. The helper's VALUE is the Newton
    // step, so pin the seed and the iteration exactly: a change to the
    // arithmetic (not just the name) must fail this test.
    assert!(
        out.contains("unsigned long long x = ux, y = (x + 1) / 2;"),
        "the Newton seed is not the model's:\n{out}"
    );
    assert!(
        out.contains("while (y < x) { x = y; y = (x + ux / x) / 2; }"),
        "the Newton step is not the model's:\n{out}"
    );
}

/// `pin pin_i128_decl_shape`: a native integer sum declares the exact
/// `__int128`-to-decimal helper instead of the GMP chain.
#[test]
fn native_int_sum_declares_the_i128_helper() {
    let setarray = IrStmt::Assign {
        targets: vec![AssignTarget {
            var: "xs".to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: IrExpr::Call {
            func: "setArray".to_string(),
            args: vec![
                w("xs"),
                IrExpr::Array(vec![IrExpr::Int(10), IrExpr::Int(20)]),
                IrExpr::Bool(false),
            ],
        },
        asm: None,
    };
    let sum = IrExpr::Call {
        func: "sum".to_string(),
        args: vec![w("xs")],
    };
    let out = shir_to_c(&prog(vec![setarray, assign("s", sum)]));
    assert!(
        out.contains("static inline void _sh_i128_str("),
        "the i128 helper is not declared:\n{out}"
    );
}

// ── c_join_ifs ────────────────────────────────────────────────────────

fn array_prog(face: &IrExpr) -> IrProgram {
    let setarray = IrStmt::Assign {
        targets: vec![AssignTarget {
            var: "a".to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: IrExpr::Call {
            func: "setArray".to_string(),
            args: vec![
                w("a"),
                IrExpr::Array(vec![w("x"), w("y"), w("z")]),
                IrExpr::Bool(false),
            ],
        },
        asm: None,
    };
    prog(vec![setarray, assign("r", face.clone())])
}

/// `pin rng_bounds_matches_source`: a sliced `${a[*]:off:len}` renders the
/// range join the model describes, not the whole-array join.
#[test]
fn star_slice_renders_the_range_join() {
    let face = IrExpr::Call {
        func: "param".to_string(),
        args: vec![w("slice"), w("a[*]"), w("1"), w("2")],
    };
    let out = shir_to_c(&array_prog(&face));
    assert!(
        out.contains("_sh_join_arr_rng("),
        "the sliced star face did not use the range join:\n{out}"
    );
}

/// `pin rng_whole_is_all`: with no slice bounds the whole array is joined
/// directly — the short-circuit that `rng_whole_is_all` states.
#[test]
fn whole_star_renders_the_direct_join() {
    let face = IrExpr::Call {
        func: "param".to_string(),
        args: vec![w("slice"), w("a[*]"), w(""), w("")],
    };
    let out = shir_to_c(&array_prog(&face));
    assert!(
        out.contains("_sh_join_arr_sep(&"),
        "the unsliced star face did not use the direct join:\n{out}"
    );
    assert!(
        !out.contains("_sh_join_arr_rng(&"),
        "the unsliced star face took the range join:\n{out}"
    );
}

// ── c_op_promote ──────────────────────────────────────────────────────

/// `pin pin_fold_shapes`: the constant folder computes the classic tree,
/// folds double negation, and refuses to wrap a negated MIN.
#[test]
fn const_arith_folds_the_classic_tree() {
    let num = |n: i64| ArithAst::Num(n);
    let bin = |op: &str, l: ArithAst, r: ArithAst| ArithAst::Bin {
        op: op.to_string(),
        lhs: Box::new(l),
        rhs: Box::new(r),
    };
    let un = |op: &str, a: ArithAst| ArithAst::Un {
        op: op.to_string(),
        arg: Box::new(a),
    };
    assert_eq!(
        Render::const_arith_value(&bin("+", num(2), bin("*", num(3), num(4)))),
        Some(14)
    );
    assert_eq!(
        Render::const_arith_value(&un("-", un("-", num(5)))),
        Some(5)
    );
    assert_eq!(
        Render::const_arith_value(&un("-", num(i64::MIN))),
        None,
        "negating MIN must bail, never wrap"
    );
    assert_eq!(Render::const_arith_value(&num(5)), Some(5));
}

