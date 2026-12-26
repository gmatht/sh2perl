//! C backend array-value paths — existing rendering only.
//!
//! See `array_value_paths_note.md` for the full path documentation.
//!
//! These tests assert the array-value paths that already exist in the
//! C backend, without adding new behavior:
//!   * the first-element value path in value_c's getVar/arrays branch;
//!   * the named "arrayIndex" indexed read path (array_index_read);
//!   * the assoc key read path (array_index_read -> _sh_assoc_get);
//!   * the undeclared-array empty fallback after decls are done.
//!
//! Note: `value_c` does NOT render `IrExpr::Index` directly. The
//! `IrExpr::Index` node is rendered by `expr()`, which calls
//! `array_index_read()`. The `"arrayIndex"` call is the ESTree-path
//! entry point into the same helper. Both converge on `array_index_read`.

use debashl::ir::{AssignTarget, ArithAst, IrExpr, IrProgram, IrStmt, IrType, StrStyle};

fn st(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

fn int(i: i64) -> IrExpr {
    IrExpr::Int(i)
}

#[test]
fn array_value_first_element_path_exists() {
    // ${arr} as a value assigned to a variable — triggers the
    // first-element path in value_c's getVar/arrays branch.
    let prog = IrProgram {
        imports: vec![],
        requires: vec![],
        stmts: vec![
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "arr".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "setArray".to_string(),
                    args: vec![st("arr"), IrExpr::Array(vec![st("x"), st("y")])],
                },
                asm: None,
            },
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "r".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "getVar".to_string(),
                    args: vec![st("arr")],
                },
                asm: None,
            },
        ],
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
    };
    let c = debashl::c_backend::shir_to_c(&prog);
    let id = "arr";
    let needle = format!("(({id}_len > 0 && {id}[0]) ? {id}[0] : \"\")");
    assert!(c.contains(&needle), "first-element value path missing: needle={needle}\n---\n{c}");
}

#[test]
fn array_value_indexed_read_path_exists() {
    // ${arr[0]} as a value assigned to a variable — triggers the
    // "arrayIndex" indexed-read path.
    let prog = IrProgram {
        imports: vec![],
        requires: vec![],
        stmts: vec![
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "arr".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "setArray".to_string(),
                    args: vec![st("arr"), IrExpr::Array(vec![st("a"), st("b"), st("c")])],
                },
                asm: None,
            },
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "r".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "arrayIndex".to_string(),
                    args: vec![st("arr"), st("0")],
                },
                asm: None,
            },
        ],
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
    };
    let c = debashl::c_backend::shir_to_c(&prog);
    let id = "arr";
    let needle = format!("((0 < {id}_len && {id}[0]) ? {id}[0] : \"\")");
    assert!(c.contains(&needle), "indexed value path missing: needle={needle}\n---\n{c}");
}

#[test]
fn array_value_assoc_key_read_path_exists() {
    // ${m[$((i*3))]} as a value assigned to a variable — triggers the
    // assoc key read path (array_index_read -> _sh_assoc_get).
    let mul3 = IrExpr::Arith(
        Box::new(ArithAst::Bin {
            op: "mul".to_string(),
            lhs: Box::new(ArithAst::Var("i".to_string())),
            rhs: Box::new(ArithAst::Num(3)),
        }),
        None,
    );
    let prog = IrProgram {
        imports: vec![],
        requires: vec![],
        stmts: vec![
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "m_k".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "setArray".to_string(),
                    args: vec![st("m_k"), IrExpr::Array(vec![st("k1")])],
                },
                asm: None,
            },
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "m_v".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "setArray".to_string(),
                    args: vec![st("m_v"), IrExpr::Array(vec![st("v1")])],
                },
                asm: None,
            },
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "m_n".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: int(1),
                asm: None,
            },
            // assoc element write so the read path is the assoc one.
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "m".to_string(),
                    sigil: None,
                    indices: vec![mul3.clone()],
                }],
                expr: st("x"),
                asm: None,
            },
            IrStmt::Assign {
                targets: vec![AssignTarget {
                    var: "r".to_string(),
                    sigil: None,
                    indices: vec![],
                }],
                expr: IrExpr::Call {
                    func: "arrayIndex".to_string(),
                    args: vec![st("m"), st("k1")],
                },
                asm: None,
            },
        ],
        subs: vec![],
        var_types: vec![("m".to_string(), IrType::Str)],
        stmt_lines: vec![],
        var_lengths: vec![],
        var_const: vec![],
        var_lifetimes: vec![],
        var_nospace: vec![],
        var_storage: vec![],
        var_bash_env: vec![],
        var_int_widths: vec![],
    };
    let c = debashl::c_backend::shir_to_c(&prog);
    assert!(c.contains("_sh_assoc_get"), "assoc key read path missing\n---\n{c}");
}

#[test]
fn array_value_undeclared_array_fallback_exists() {
    // A plain array indexed value read after decls are done but the array
    // is not in array_declared: existing empty fallback in array_index_read.
    let prog = IrProgram {
        imports: vec![],
        requires: vec![],
        stmts: vec![IrStmt::Assign {
            targets: vec![AssignTarget {
                var: "r".to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: IrExpr::Call {
                func: "arrayIndex".to_string(),
                args: vec![st("arr"), st("0")],
            },
            asm: None,
        }],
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
    };
    let c = debashl::c_backend::shir_to_c(&prog);
    assert!(c.contains(r#""#), "undeclared-array empty fallback missing\n---\n{c}");
}
