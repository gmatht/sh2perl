//! Executed witnesses for seven `c_*` Verus models: the pins of
//! `c_arith_guard`, `c_arr_cap`, `c_assoc_array`, `c_buf_copy`,
//! `c_capture_wrap`, `c_checked_arith` and `c_dec_str`.
//!
//! Each test calls the REAL emitter / decision function in this module and
//! asserts the concrete value or emitted C text the model transcribes, so a
//! change in the source breaks the test, not only the proof. They are a
//! child module of `c_backend`, so the private helpers are reachable.
use super::*;
use crate::ir::{AssignTarget, StrStyle};

fn prog_of(stmts: Vec<IrStmt>) -> IrProgram {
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

fn st(s: &str) -> IrExpr {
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

// ── c_arith_guard ────────────────────────────────────────────────────

/// `pin_const_tests`: the num_spec pair follows the typed width. A u32
/// same-width product renders `%u` with no cast; a mixed i64 leaf keeps
/// `%lld` and the cast; a Str var and an int literal also keep the pair.
#[test]
fn c_arith_guard_num_spec_follows_the_typed_width() {
    let mut r = Render::default();
    r.var_types.insert("i".to_string(), IrType::Int);
    r.var_ranges.insert("i".to_string(), (1, 10_000));
    r.var_widths.insert("i".to_string(), Width::U32);
    let same = IrExpr::Arith(
        Box::new(ArithAst::Bin {
            op: "*".to_string(),
            lhs: Box::new(ArithAst::Var("i".to_string())),
            rhs: Box::new(ArithAst::Var("i".to_string())),
        }),
        None,
    );
    assert_eq!(r.num_spec(&same), NumSpec::Num("%u", false));

    r.var_types.insert("n".to_string(), IrType::Int);
    r.var_ranges
        .insert("n".to_string(), (1_000_000_000_000, 1_000_000_000_000));
    r.var_widths.insert("n".to_string(), Width::I64);
    let mixed = IrExpr::Arith(
        Box::new(ArithAst::Bin {
            op: "*".to_string(),
            lhs: Box::new(ArithAst::Var("i".to_string())),
            rhs: Box::new(ArithAst::Var("n".to_string())),
        }),
        None,
    );
    assert_eq!(r.num_spec(&mixed), NumSpec::Num("%lld", true));

    r.var_types.insert("s".to_string(), IrType::Str);
    assert_eq!(
        r.num_spec(&IrExpr::Var("s".to_string(), None)),
        NumSpec::Num("%lld", true)
    );
    assert_eq!(r.num_spec(&IrExpr::Int(42)), NumSpec::Num("%lld", true));
}

/// `pin_guard_shape`: `x=$((a / b))` with a dynamic divisor emits bash's
/// zero guard `(b == 0 ? 0 : (a / b))`; a proven positive literal
/// divisor takes the bare arm.
#[test]
fn c_arith_guard_dynamic_divisor_gets_the_zero_guard() {
    let mut p = prog_of(vec![assign(
        "x",
        IrExpr::Arith(
            Box::new(ArithAst::Bin {
                op: "/".to_string(),
                lhs: Box::new(ArithAst::Var("a".to_string())),
                rhs: Box::new(ArithAst::Var("b".to_string())),
            }),
            None,
        ),
    )]);
    p.var_types = vec![
        ("a".to_string(), IrType::Int),
        ("b".to_string(), IrType::Int),
        ("x".to_string(), IrType::Int),
    ];
    let guarded = shir_to_c(&p);
    assert!(
        guarded.contains("== 0 ? 0 :"),
        "a dynamic divisor must keep the zero guard:\n{guarded}"
    );

    let mut p = prog_of(vec![assign(
        "y",
        IrExpr::Arith(
            Box::new(ArithAst::Bin {
                op: "/".to_string(),
                lhs: Box::new(ArithAst::Var("a".to_string())),
                rhs: Box::new(ArithAst::Num(2)),
            }),
            None,
        ),
    )]);
    p.var_types = vec![
        ("a".to_string(), IrType::Int),
        ("y".to_string(), IrType::Int),
    ];
    let bare = shir_to_c(&p);
    assert!(
        !bare.contains("== 0 ? 0 :"),
        "a positive literal divisor is guarded-nonzero, so the guard is dead:\n{bare}"
    );
}

// ── c_arr_cap ────────────────────────────────────────────────────────

/// `need_nonneg`, `base_le_need`, `cap_ge_need`: a fixed table's declared
/// cap covers its literal bulk, and a literal at the ceiling is routed to
/// the growable vec instead of being declared too small.
#[test]
fn c_arr_cap_covers_the_bulk_and_routes_at_the_ceiling() {
    fn set_array(n: usize) -> IrStmt {
        let items: Vec<IrExpr> = (0..n).map(|i| st(&i.to_string())).collect();
        IrStmt::Expr(IrExpr::Call {
            func: "setArray".to_string(),
            args: vec![st("a"), IrExpr::Array(items), IrExpr::Bool(false)],
        })
    }
    let none = HashSet::new();
    let (caps, routed) = array_fixed_caps(&prog_of(vec![set_array(5)]), &none);
    assert_eq!(caps.get("a"), Some(&5), "cap must equal the literal bulk");
    assert!(!routed.contains("a"));

    let (caps, routed) = array_fixed_caps(&prog_of(vec![set_array(ARR_CAP)]), &none);
    assert!(
        !caps.contains_key("a"),
        "a literal at ARR_CAP must not be a fixed table"
    );
    assert!(routed.contains("a"), "it must be routed to the vec");
    for cap in caps.values() {
        assert!(*cap >= 1, "a fixed table's cap is at least 1");
    }
}

// ── c_assoc_array ────────────────────────────────────────────────────

/// `skip_update0`, `insert_same`, `insert_commute`: the emitted
/// `_sh_assoc_set` ignores a null key, REPLACES a present key in place
/// (copy the new value before freeing the old one), and appends a fresh
/// key at `*n` in insertion order.
#[test]
fn c_assoc_set_replaces_a_present_key_and_appends_a_fresh_one() {
    let bulk = IrStmt::Expr(IrExpr::Call {
        func: "setArray".to_string(),
        args: vec![
            st("m"),
            IrExpr::Array(vec![st("[a]=1"), st("[b]=2")]),
            IrExpr::Bool(true),
        ],
    });
    let out = shir_to_c(&prog_of(vec![bulk]));
    assert!(
        out.contains("static inline void _sh_assoc_set(char **k, char **v, size_t *n, size_t cap, const char *key, const char *val) {"),
        "the assoc helper must be emitted:\n{out}"
    );
    assert!(
        out.contains("if (!key) return;"),
        "a null key is skipped (skip_update0):\n{out}"
    );
    assert!(
        out.contains("char *_nv = (char*)_sh_xstrdup(val ? val : \"\"); free(v[i]); v[i] = _nv; return;"),
        "a present key is replaced in place (insert_same):\n{out}"
    );
    assert!(
        out.contains("if (*n < cap) { k[*n] = (char*)_sh_xstrdup(key); v[*n] = (char*)_sh_xstrdup(val ? val : \"\"); (*n)++; }"),
        "a fresh key is appended at *n (insert_commute):\n{out}"
    );
}

// ── c_buf_copy ───────────────────────────────────────────────────────

/// `pin_decl_shapes` and `pin_trunc_shape`: a proof-bounded name gets a
/// fixed `char n[N+1]`; a capture receiver stays `char *` because command
/// output under-bounds.
#[test]
fn c_buf_copy_bounded_name_is_fixed_but_a_capture_stays_a_pointer() {
    let mut p = prog_of(vec![assign("n", st("hello"))]);
    p.var_types = vec![("n".to_string(), IrType::Str)];
    p.var_lengths = vec![("n".to_string(), Some(20))];
    let fixed = shir_to_c(&p);
    assert!(
        fixed.contains("char n[") && !fixed.contains("char *n"),
        "a bounded string name is a fixed buffer:\n{fixed}"
    );

    let capture = IrStmt::Assign {
        targets: vec![AssignTarget {
            var: "h".to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: IrExpr::Call {
            func: "capture".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".to_string(),
                args: vec![st("date"), IrExpr::Array(vec![])],
            })])],
        },
        asm: None,
    };
    let mut p = prog_of(vec![capture]);
    p.var_types = vec![("h".to_string(), IrType::Str)];
    let captured = shir_to_c(&p);
    assert!(
        captured.contains("char *h") && !captured.contains("char h["),
        "a capture receiver never gets a fixed bound:\n{captured}"
    );
}

/// `pin_literal_fast_shape`: the fitting-literal arm copies exactly the
/// literal body into the bounded buffer (the `"yes"` spelling).
#[test]
fn c_buf_copy_literal_arm_copies_the_literal_body() {
    let mut p = prog_of(vec![assign("n", st("yes"))]);
    p.var_types = vec![("n".to_string(), IrType::Str)];
    p.var_lengths = vec![("n".to_string(), Some(20))];
    let out = shir_to_c(&p);
    assert!(
        out.contains("const char n[4] = \"yes\";"),
        "the fitting literal is the exact 3+NUL image:\n{out}"
    );
}

// ── c_capture_wrap ───────────────────────────────────────────────────

/// `pin_call_sites`: the emitted capture wrapper maps popen failure to
/// 127 and a signal death to 1, and keeps the exit status otherwise.
#[test]
fn c_capture_wrap_maps_failure_and_signal_status() {
    let capture = IrStmt::Assign {
        targets: vec![AssignTarget {
            var: "h".to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: IrExpr::Call {
            func: "capture".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".to_string(),
                args: vec![st("date"), IrExpr::Array(vec![])],
            })])],
        },
        asm: None,
    };
    let p = prog_of(vec![capture]);
    let out = shir_to_c(&p);
    assert!(
        out.contains("(rc == -1) ? 127 : (WIFEXITED(rc) ? WEXITSTATUS(rc) : 1)"),
        "the wrapper's status mapping is the model's:\n{out}"
    );
}

// ── c_checked_arith ──────────────────────────────────────────────────

/// `flag_iff_exact_exits`: the speculative checked arm tests every + - *
/// for overflow with the builtin, sets the flag and BREAKS instead of
/// storing a wrapped value.
#[test]
fn c_checked_arith_overflow_sets_the_flag_and_breaks() {
    let mut r = Render::default();
    r.spec_ovf = Some("_ovf".to_string());
    let e = ArithAst::Bin {
        op: "*".to_string(),
        lhs: Box::new(ArithAst::Num(2)),
        rhs: Box::new(ArithAst::Num(3)),
    };
    r.spec_checked_expr(&e);
    let text = r.out.join("\n");
    assert!(
        text.contains("__builtin_mul_overflow(2LL, 3LL,"),
        "the product must be checked:\n{text}"
    );
    assert!(
        text.contains("_ovf = 1; break;"),
        "overflow sets the flag and leaves the arm:\n{text}"
    );
}

// ── c_dec_str ────────────────────────────────────────────────────────

/// `ndigits_max_ll_mag_le_19`, `ndigits_ge_1`: a numeric temp is a
/// 32-byte static and the fast itoa keeps a 24-byte scratch (20 digits,
/// sign and NUL fit), so every long long spelling fits.
#[test]
fn c_dec_str_num_temp_buffer_holds_the_whole_long_long() {
    let mut r = Render::default();
    let t = r.num_temp("v");
    let text = r.out.join("\n");
    assert!(
        text.contains(&format!("static char {t}[32];")),
        "the temp is a 32-byte static:\n{text}"
    );
    assert!(
        text.contains(&format!("_sh_ll2s({t}, (long long)(v));")),
        "and it is filled by the fast itoa:\n{text}"
    );
}
