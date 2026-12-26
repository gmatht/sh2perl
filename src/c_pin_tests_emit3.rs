//! Executed witnesses for the C-emitter Verus models that had no MAPPED pin:
//! `c_printf_v`, `c_redirect`, `c_sparse_array`, `c_str_helpers`,
//! `c_subscript`, `c_vbuf` and `c_write_arm`.
//!
//! Each test drives the REAL source side: the census/extraction helpers, the
//! emitted C helper text from `Render::emit_runtime`, or `shir_to_c` on a
//! program. A test therefore reddens when the source changes the behaviour its
//! pin states, which is what "MAPPED" in the manifest means.

use super::*;
use crate::ir::{Decl, IrExpr, IrProgram, IrRedirect, IrStmt, StrStyle};

fn getvar(name: &str) -> IrExpr {
    IrExpr::Call {
        func: "getVar".to_string(),
        args: vec![st(name)],
    }
}

fn st(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

fn exec(args: Vec<IrExpr>) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args,
    })
}

fn word(w: &str) -> IrExpr {
    IrExpr::Array(vec![st(w)])
}

fn words(ws: &[&str]) -> IrExpr {
    IrExpr::Array(ws.iter().map(|w| st(w)).collect())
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

/// The text of every runtime helper the emitter can write.
fn runtime_text() -> String {
    let mut r = Render::default();
    r.need_sh = true;
    r.need_primitives = true;
    r.emit_runtime();
    r.out.join("\n")
}

// ── c_printf_v ──────────────────────────────────────────────────────────

/// `pin str_face_is_the_identity`: a `printf -v` target is a TEXT write.
/// `printf_v_targets` is the source's own extraction of the `-v` names, and
/// its doc says the write is text, not the numeric exception.
#[test]
fn printf_v_target_is_extracted_as_a_text_write() {
    let stmts = vec![exec(vec![
        st("printf"),
        IrExpr::Array(vec![st("-v"), st("y")]),
        st("%s"),
        word("abc"),
    ])];
    assert!(
        printf_v_targets(&stmts).contains("y"),
        "a printf -v target must be censused as a write site"
    );
}

/// `pin int_face_loses_padding`: `printf -v x '%03d' 4` stores `"004"`, so the
/// target must NOT be declared as an integer. The emitted declaration is the
/// source's storage verdict, and it breaks if the demotion is removed.
#[test]
fn printf_v_target_is_not_an_int_declaration() {
    let stmts = vec![
        IrStmt::Assign {
            targets: vec![crate::ir::AssignTarget {
                var: "x".to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: st("1"),
            asm: None,
        },
        exec(vec![
            st("printf"),
            words(&["-v", "x", "%03d", "4"]),
        ]),
        exec(vec![st("echo"), getvar("x")]),
    ];
    let out = shir_to_c(&prog(stmts));
    let main = &out[out.rfind("int main").expect("a main")..];
    // The `n=1` write must not size a buffer: a formatted write can be
    // longer, so the target is the heap-owning `char *`.
    assert!(
        !main.contains("char x[2]"),
        "the printf -v write must drop the numeric bound:\n{main}"
    );
    // And the later read must be `x`, not the stale folded literal `1`.
    assert!(
        main.contains("x") && !main.contains("\"1\\n\""),
        "the read after printf -v must not fold to the old literal:\n{main}"
    );
}

// ── c_redirect ──────────────────────────────────────────────────────────

fn redirect_program(fd: Option<i32>, target: &str) -> IrStmt {
    IrStmt::Redirect {
        inner: vec![exec(vec![st("echo"), word("hi")])],
        redirects: vec![IrRedirect {
            fd,
            mode: "w".to_string(),
            target: st(target),
            interpolate: false,
        }],
    }
}

/// `pin fd_parse`: an EMPTY prefix is fd 1 (stdout), exactly as bash reads
/// the plain `>` family.
#[test]
fn a_redirect_without_a_prefix_writes_stdout() {
    let out = shir_to_c(&prog(vec![redirect_program(None, "out.txt")]));
    assert!(
        out.contains("_sh_addraw(\">\")") && out.contains("_sh_word(\"out.txt\")"),
        "an empty fd prefix is the plain `>` form:\n{out}"
    );
}

/// `pin digit_roundtrip`: a `2` prefix is exactly fd 2, never fd 1.
#[test]
fn a_redirect_prefix_two_writes_stderr() {
    let out = shir_to_c(&prog(vec![redirect_program(Some(2), "err.txt")]));
    assert!(
        out.contains("_sh_addraw(\"2>\")") && out.contains("_sh_word(\"err.txt\")"),
        "the digit 2 must be the prefix text:\n{out}"
    );
}

/// `pin run_concat`: the fd prefix and the operator are one concatenation
/// (`2>`), and a dup target is raw — a quoted `'&1'` would name a file.
#[test]
fn a_dup_redirect_keeps_the_raw_target() {
    let out = shir_to_c(&prog(vec![redirect_program(Some(2), "&1")]));
    assert!(
        out.contains("_sh_addraw(\"2>\")") && out.contains("_sh_add(\"&1\")"),
        "2>&1 keeps the fd prefix and the raw dup target:\n{out}"
    );
    assert!(
        !out.contains("'&1'") && !out.contains("\\\"&1\\\""),
        "a quoted dup target would name a file:\n{out}"
    );
}

// ── c_sparse_array ──────────────────────────────────────────────────────

/// `pin join_as_fold` / `pin fold_join_lead`: the emitted join skips a NULL
/// slot BEFORE the separator, so a hole contributes no word and no space.
#[test]
fn the_join_helper_skips_holes_before_the_separator() {
    let text = runtime_text();
    let start = text
        .find("static inline void _sh_join_arr(")
        .expect("the join helper must be emitted");
    let body = &text[start..];
    let skip = body
        .find("if (!a[i]) continue;")
        .expect("the join must skip a NULL slot");
    let sep = body
        .find("_f = 0; } else { _sh_vgrow(d, dn + 2); d->p[dn++] = ' ';")
        .expect("the join must write a separator between present elements");
    assert!(
        skip < sep,
        "the hole skip must come before the separator:\n{body}"
    );
}

/// `pin keys_as_fold`: the KEY join uses the same presence fold, so a hole
/// has no key either.
#[test]
fn the_key_join_helper_skips_holes() {
    let text = runtime_text();
    let start = text
        .find("static inline void _sh_join_ikind(")
        .expect("the key join helper must be emitted");
    let body = &text[start..];
    assert!(
        body.contains("if (!a[i]) continue;"),
        "a hole has no key in bash:\n{body}"
    );
}

// ── c_str_helpers ───────────────────────────────────────────────────────

/// `pin pin_call_sites`: the live substr shape is the clamped walk the model
/// proves (`b` from the offset, `e` from the length, then one memcpy).
#[test]
fn the_substr_helper_is_the_clamped_walk() {
    let text = runtime_text();
    let rest = &text[text
        .find("static char *_sh_substr(")
        .expect("the substr helper must be emitted")..];
    // Stop at the helper's closing brace: `d->p[out] = 0;` and its memcpy
    // also appear in the later slice helpers, so a match anywhere below the
    // signature would stay green when THIS helper's terminator changes.
    let end = rest.find("\n}\n").map(|i| i + 3).unwrap_or(rest.len());
    let body = &rest[..end];
    assert!(
        body.contains("long long b = off < 0 ?")
            && body.contains("long long e;")
            && body.contains("memcpy(d->p, s + b, out);"),
        "the substr helper is not the clamped walk:\n{body}"
    );
}

/// `pin pin_replace_aa_step1` / `pin pin_replace_aa_step2`: the replace walk
/// finds the pattern, copies the prefix and the replacement, then resumes
/// AFTER the pattern (step 2 of the `aa` case).
#[test]
fn the_replace_helper_advances_past_the_pattern() {
    let text = runtime_text();
    let rest = &text[text
        .find("static char *_sh_replace(")
        .expect("the replace-all helper must be emitted")..];
    // Stop at the helper's closing brace: `_sh_replace_first` below it also
    // advances past the pattern, and matching THAT line would make this
    // assertion blind to a change in the replace-all helper.
    let end = rest.find("\n}\n").map(|i| i + 3).unwrap_or(rest.len());
    let body = &rest[..end];
    assert!(
        body.contains("const char *hit = strstr(p, pat);")
            && body.contains("memcpy(d->p + dn, repl, rn); dn += rn;")
            && body.contains("p = hit + pn;"),
        "the replace walk must skip the matched pattern:\n{body}"
    );
}

/// `pin pin_nwords_walk`: the word-count helper walks separators and words,
/// not a hard-coded single space.
#[test]
fn the_word_count_helper_walks_separators() {
    let text = runtime_text();
    let start = text
        .find("static size_t _sh_wc_words(")
        .expect("the word-count helper must be emitted");
    let body = &text[start..];
    assert!(
        body.contains("if (*s == ' ' || *s == '\\t' || *s == '\\n') in = 0;"),
        "the word walk must read bash's separators:\n{body}"
    );
}

// ── c_subscript ─────────────────────────────────────────────────────────

/// `pin arith_is_never_assoc`: an arithmetic index is dynamic, so the store is
/// an indexed `_sh_arr_set`, never an assoc hedge that writes a literal key.
#[test]
fn an_arithmetic_index_never_becomes_an_assoc_store() {
    let store = IrStmt::Assign {
        targets: vec![crate::ir::AssignTarget {
            var: "a[$((i+1))]".to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: st("v"),
        asm: None,
    };
    let out = shir_to_c(&prog(vec![store]));
    assert!(
        !out.contains("_sh_assoc_set"),
        "an arithmetic index is not a word key:\n{out}"
    );
}

/// `pin decl_and_store_agree`: a `declare -A` name is stored through the assoc
/// helper, so declaration and store use the same class.
#[test]
fn a_declared_assoc_name_stores_through_the_assoc_helper() {
    let stmts = vec![
        IrStmt::Expr(IrExpr::Call {
            func: "setArray".to_string(),
            args: vec![st("h"), IrExpr::Array(vec![]), IrExpr::Bool(true)],
        }),
        IrStmt::Assign {
            targets: vec![crate::ir::AssignTarget {
                var: "h[k]".to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: st("v"),
            asm: None,
        },
    ];
    let out = shir_to_c(&prog(stmts));
    assert!(
        out.contains("_sh_assoc_set"),
        "a declare -A store must use the assoc helper:\n{out}"
    );
}

// ── c_vbuf ──────────────────────────────────────────────────────────────

/// `pin pin_vgrow_stall` / `pin pin_raw_wrap_to_zero`: the emitted grow loop
/// doubles the raw capacity with no overflow guard (the stall the model
/// records), starting from 256.
#[test]
fn the_vgrow_helper_doubles_the_raw_capacity() {
    let text = runtime_text();
    let start = text
        .find("static inline char *_sh_vgrow(")
        .expect("the vgrow helper must be emitted");
    let body = &text[start..];
    assert!(
        body.contains("size_t ncap = b->cap ? b->cap : 256;")
            && body.contains("while (ncap < need) ncap *= 2;"),
        "the grow loop is not the raw doubling loop:\n{body}"
    );
}

// ── c_write_arm ─────────────────────────────────────────────────────────

/// `pin pin_path_word_value` and `pin pin_bounds_wam5`: `${v=/usr/local}` is
/// a write target `v` whose WORD is the path, and the length census folds the
/// word into the bound (the wam4/wam5 fix). A Declare init is folded too.
#[test]
fn the_write_census_folds_the_word_and_the_declare_init() {
    let args = vec![st("="), st("v"), st("/usr/local")];
    assert_eq!(param_write_target(&args), Some("v".to_string()));

    let mut lens: Vec<(String, Option<u64>)> = vec![];
    supplement_write_lengths_expr(
        &IrExpr::Call {
            func: "param".to_string(),
            args: vec![st(":="), st("x"), st("longword")],
        },
        &mut lens,
    );
    let x = lens
        .iter()
        .find(|(n, _)| n == "x")
        .expect("the := write must enter the census");
    assert_eq!(x.1, Some(8), "the default word must bound the buffer");

    let mut lens: Vec<(String, Option<u64>)> = vec![];
    supplement_write_lengths_stmts(
        &[IrStmt::Declare {
            vars: vec![Decl {
                name: "d".to_string(),
                sigil: None,
            }],
            init: Some(st("local!")),
            local: true,
        }],
        &mut lens,
    );
    let d = lens
        .iter()
        .find(|(n, _)| n == "d")
        .expect("a Declare init must enter the census");
    assert_eq!(d.1, Some(6), "the declared init must bound the buffer");
}

// ── c_let_scope ─────────────────────────────────────────────────────────

/// `pin modes_disagree` / `pin child_write_is_invisible`: an unquoted `let`
/// word arrives glob-marked. The renderer strips the marker and writes
/// NATIVELY — it must not fall back to a child site, whose write the parent
/// could never read back.
#[test]
fn let_marked_word_is_native_and_has_no_child_site() {
    let stmt = IrStmt::Expr(IrExpr::Call {
        func: "builtin".to_string(),
        args: vec![
            st("let"),
            IrExpr::Array(vec![st("\u{1}SH2GLOB\u{1}u=u*2")]),
        ],
    });
    let seed = IrStmt::Assign {
        targets: vec![crate::ir::AssignTarget {
            var: "u".to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: st("7"),
        asm: None,
    };
    let out = shir_to_c(&prog(vec![seed, stmt]));
    assert!(
        !out.contains("_sh_site_"),
        "a marked let word must not fork a child site:\n{out}"
    );
    assert!(
        out.contains("u = (u * 2)"),
        "the native store must fire for the marked word:\n{out}"
    );
}

/// `pin child_site_reports_success_without_effect`: a write in a child shell
/// is lost, yet the child's status is still success. Measured on bash.
#[test]
fn a_child_shell_write_is_invisible_to_the_parent() {
    let out = std::process::Command::new("bash")
        .arg("-c")
        .arg("u=7; (u=u*2); printf '%s %s' \"$u\" \"$?\"")
        .output()
        .expect("bash");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "7 0",
        "the parent keeps 7 and the child reports success"
    );
}
