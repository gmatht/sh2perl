//! Executed witnesses for five Verus models whose pins had no source test:
//! `shir_native_quoting`, `shir_native_test_render`, `shir_native_cond`,
//! `shir_native_herestring` and `shir_native_while_multi`.
//!
//! Every test calls the REAL function the model describes (the models are in
//! `sh2perl/proofs/verus/`), so a source change breaks a test and not only a
//! proof. The doc comment on each test names the pin it isolates.

use super::*;
use crate::ir::IrRedirect;

// ── helpers ─────────────────────────────────────────────────────────────

fn call_expr(cmd: &str, words: &[&str]) -> IrExpr {
    IrExpr::Call {
        func: "exec".to_string(),
        args: vec![
            st(cmd),
            IrExpr::Array(words.iter().map(|w| st(w)).collect()),
        ],
    }
}

fn exec_stmt(cmd: &str, words: &[&str]) -> IrStmt {
    IrStmt::Expr(call_expr(cmd, words))
}

fn echo_stmt(text: &str) -> IrStmt {
    exec_stmt("echo", &[text])
}

fn block(st: IrStmt) -> IrStmt {
    IrStmt::Block(vec![st])
}

fn herestring(inner: IrStmt, content: &str) -> IrStmt {
    IrStmt::Redirect {
        inner: vec![inner],
        redirects: vec![IrRedirect {
            fd: Some(0),
            mode: "herestring".to_string(),
            target: st(content),
            interpolate: false,
        }],
    }
}

fn is_true_exec(st: &IrStmt) -> bool {
    matches!(st, IrStmt::Expr(IrExpr::Call { func, args })
        if func == "exec"
            && matches!(args.as_slice(), [IrExpr::Str(c, _), IrExpr::Array(w)]
                if c == "true" && w.is_empty()))
}

fn is_false_exec(st: &IrStmt) -> bool {
    matches!(st, IrStmt::Expr(IrExpr::Call { func, args })
        if func == "exec"
            && matches!(args.as_slice(), [IrExpr::Str(c, _), IrExpr::Array(w)]
                if c == "false" && w.is_empty()))
}

fn raw_text(st: &IrStmt) -> Option<&str> {
    match st {
        IrStmt::RawText(s) => Some(s.as_str()),
        _ => None,
    }
}

// ── shir_native_quoting ─────────────────────────────────────────────────

/// Isolates `pin_perl_dollar_is_escaped`: `$` and `@` cannot stay live in a
/// Perl double-quoted literal.
#[test]
fn perl_quote_escapes_dollar_and_at() {
    assert_eq!(perl_quote("$HOME"), "\"\\$HOME\"");
    assert_eq!(perl_quote("@ARGV"), "\"\\@ARGV\"");
    let quoted = perl_quote("a$b");
    let body = quoted
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .expect("perl_quote wraps the body in quotes");
    assert!(
        body.match_indices('$')
            .all(|(i, _)| body[..i].ends_with('\\')),
        "every `$` in the body must be escaped: {body}"
    );
}

/// Isolates `pin_perl_double_quote_is_escaped`: a `"` in the value cannot
/// terminate the emitted literal.
#[test]
fn perl_quote_escapes_a_double_quote() {
    assert_eq!(perl_quote("say \"hi\""), "\"say \\\"hi\\\"\"");
    assert_eq!(perl_quote("\\"), "\"\\\\\"");
}

/// Isolates `pin_plain_letters_pass_through`: text with no escape character
/// is copied unchanged, inside the one pair of quotes.
#[test]
fn perl_quote_leaves_plain_letters_alone() {
    assert_eq!(perl_quote("abcXYZ 09_-/"), "\"abcXYZ 09_-/\"");
}

/// Isolates `pin_tr_newline_is_escaped`: a raw newline would end the `tr///`
/// operator, so the three control characters are written as escapes.
#[test]
fn tr_set_escape_spells_every_control_character() {
    assert_eq!(tr_set_escape("\n\t\r"), "\\n\\t\\r");
    assert_eq!(tr_set_escape("\x0c\0\\"), "\\f\\0\\\\");
    assert_eq!(tr_set_escape("abc"), "abc");
}

/// Isolates `pin_echo_unknown_escape_refused`: `echo -e` accepts the named
/// escapes and refuses anything else.
#[test]
fn echo_escapes_decode_the_named_set_and_refuse_others() {
    assert_eq!(
        decode_echo_escapes("\\a\\b\\f\\n\\r\\t\\v\\\\\\0"),
        Some("\x07\x08\x0c\n\r\t\x0b\\\0".to_string())
    );
    assert_eq!(decode_echo_escapes("\\q"), None);
    assert_eq!(decode_echo_escapes("tail\\"), None);
}

/// Isolates `pin_capture_unknown_escape_refused`: the capture subset is
/// `\n \t \r \\` only.
#[test]
fn capture_escapes_decode_the_known_subset_and_refuse_others() {
    assert_eq!(
        decode_capture_escapes("a\\nb\\tc\\rd\\\\e"),
        Some("a\nb\tc\rd\\e".to_string())
    );
    assert_eq!(decode_capture_escapes("\\q"), None);
    assert_eq!(decode_capture_escapes("tail\\"), None);
}

/// Isolates `pin_bre_metacharacters_are_escaped`: every BRE metacharacter
/// gains one backslash.
#[test]
fn bre_metacharacters_are_escaped() {
    assert_eq!(
        regex_escape_literal("a.b+c(d)[e]{f}^$|\\q"),
        "a\\.b\\+c\\(d\\)\\[e\\]\\{f\\}\\^\\$\\|\\\\q"
    );
    assert_eq!(regex_escape_literal("plain text"), "plain text");
}

// ── shir_native_test_render ─────────────────────────────────────────────

fn rendered(text: &str) -> String {
    match render_test_text(text.to_string()) {
        IrExpr::Str(s, _) => s,
        other => panic!("expected a rendered string for {text:?}, got {other:?}"),
    }
}

/// Isolates `pin_bare_word_is_truthiness`: a bare operand becomes a length
/// test, not a constant true.
#[test]
fn a_bare_word_test_is_a_length_test() {
    let s = rendered("foo");
    assert!(s.starts_with("length("), "bare word must test length: {s}");
    assert!(s.contains("foo"), "the operand must survive: {s}");
}

/// Isolates `pin_dash_f_is_a_file_test`: `-f` renders as Perl's own file
/// test on the operand.
#[test]
fn dash_f_renders_a_file_test() {
    let s = rendered("-f /etc/hosts");
    assert!(s.starts_with("-f "), "-f must stay a file test: {s}");
    assert!(s.contains("/etc/hosts"), "the path must survive: {s}");
}

/// Isolates `pin_dash_a_is_existence`: `-a` is POSIX existence, which Perl
/// spells `-e`.
#[test]
fn dash_a_renders_as_existence() {
    let s = rendered("-a /etc/hosts");
    assert!(s.starts_with("-e "), "-a must render as existence: {s}");
}

/// Isolates `pin_z_and_n_are_length_tests`: emptiness is `length == 0` and
/// non-emptiness is `length != 0`.
#[test]
fn dash_z_and_n_are_length_comparisons() {
    match render_test_text("-z \"$x\"".to_string()) {
        IrExpr::BinOp { op: BinOpKind::Eq, lhs, rhs } => {
            assert!(matches!(*rhs, IrExpr::Int(0)));
            assert!(format!("{lhs:?}").contains("length("), "lhs must be a length");
        }
        other => panic!("-z must be length == 0, got {other:?}"),
    }
    match render_test_text("-n \"$x\"".to_string()) {
        IrExpr::BinOp { op: BinOpKind::Ne, lhs, rhs } => {
            assert!(matches!(*rhs, IrExpr::Int(0)));
            assert!(format!("{lhs:?}").contains("length("), "lhs must be a length");
        }
        other => panic!("-n must be length != 0, got {other:?}"),
    }
}

/// Isolates `pin_numeric_numifies`: `-lt` compares numeric values, with
/// bash's `0 + text` reading of each operand.
#[test]
fn numeric_comparisons_numify_both_operands() {
    match render_test_text("$a -lt 5".to_string()) {
        IrExpr::BinOp { op: BinOpKind::Lt, lhs, rhs } => {
            assert!(format!("{lhs:?}").contains("(0+"), "lhs must numify: {lhs:?}");
            assert!(format!("{rhs:?}").contains("(0+"), "rhs must numify: {rhs:?}");
        }
        other => panic!("-lt must be a numeric comparison, got {other:?}"),
    }
}

/// Isolates `pin_equality_is_string_equality`: `=` is a string comparison,
/// not a regex or a numeric one.
#[test]
fn equality_renders_a_string_comparison() {
    let s = rendered("\"$a\" = \"$b\"");
    assert!(s.contains("eq"), "`=` must render a string eq: {s}");
    assert!(!s.contains("=~"), "`=` must not become a regex: {s}");
}


// ── shir_native_cond ────────────────────────────────────────────────────

/// Isolates `pin_body_failure_wins`: the `test && B` fold writes BOTH status
/// variables from the condition before the conditional body, so a failing
/// test leaves its status for the short-circuit path.
#[test]
fn test_and_writes_both_status_variables() {
    let mut stmt = IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::And,
        lhs: Box::new(call_expr("test", &["-f", "/nope"])),
        rhs: Box::new(call_expr("echo", &["hi"])),
    });
    assert!(native_if_test_cond(&mut stmt), "the chain shape must fold");
    let code = raw_text(&stmt).expect("the fold emits RawText");
    assert!(
        code.contains("$main_exit_code = $CHILD_ERROR = ("),
        "both status variables must be written: {code}"
    );
    assert!(code.contains("if ("), "the body must be conditional: {code}");
    assert!(code.contains("hi"), "the body must survive: {code}");
}

/// Isolates `pin_while_reads_the_variable`: the while guard is rendered from
/// the variable, so the emitted comparison reads it instead of shelling out.
#[test]
fn while_test_guard_reads_the_variable() {
    let mut stmt = IrStmt::While {
        cond: call_expr("test", &["$i", "-lt", "5"]),
        body: vec![echo_stmt("tick")],
    };
    assert!(native_while_test_cond(&mut stmt));
    match &stmt {
        IrStmt::While { cond, .. } => {
            let IrExpr::BinOp { op: BinOpKind::Lt, lhs, .. } = cond else {
                panic!("the guard must become a comparison, got {cond:?}");
            };
            assert!(format!("{lhs:?}").contains("$i"), "the variable must be read: {lhs:?}");
        }
        other => panic!("expected the while loop, got {other:?}"),
    }
}


/// Isolates `pin_missing_reset_diverges`: the `test || exit N` fold writes
/// status 0 on the continuing path, after the guard.
#[test]
fn test_or_exit_writes_status_zero_after_the_guard() {
    let mut stmt = IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs: Box::new(call_expr("test", &["-f", "/nope"])),
        rhs: Box::new(call_expr("exit", &["3"])),
    });
    assert!(native_test_exit_stmt(&mut stmt));
    let code = raw_text(&stmt).expect("the fold emits RawText");
    assert!(code.contains("exit 3"), "the requested code must survive: {code}");
    assert!(
        code.contains("$main_exit_code = $CHILD_ERROR = 0;"),
        "the continuing path must reset both status variables: {code}"
    );
}

/// Isolates `pin_wrong_negation_diverges`: the `|| exit` guard is emitted as
/// `unless`, so a true condition continues instead of exiting.
#[test]
fn test_or_exit_uses_unless() {
    let mut stmt = IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs: Box::new(call_expr("test", &["-f", "/etc/hosts"])),
        rhs: Box::new(call_expr("exit", &["1"])),
    });
    assert!(native_test_exit_stmt(&mut stmt));
    let code = raw_text(&stmt).expect("the fold emits RawText");
    assert!(
        code.starts_with("do { unless ("),
        "a negated guard would exit on success: {code}"
    );
}

// ── shir_native_herestring ──────────────────────────────────────────────

/// Isolates `pin_shapes`: `cat <<< ''` collapses to the provable status 0.
#[test]
fn an_empty_herestring_cat_is_status_true() {
    let mut stmt = herestring(exec_stmt("cat", &[]), "");
    assert!(empty_herestring_to_status(&mut stmt));
    assert!(is_true_exec(&stmt), "cat on empty input exits 0: {stmt:?}");
}

/// Isolates `pin_shapes`: `grep PAT <<< ''` collapses to the provable
/// status 1 (there is no line to match).
#[test]
fn an_empty_herestring_grep_is_status_false() {
    let mut stmt = herestring(exec_stmt("grep", &["x"]), "");
    assert!(empty_herestring_to_status(&mut stmt));
    assert!(is_false_exec(&stmt), "grep with no input exits 1: {stmt:?}");
}

/// Isolates `pin_refusals`: the shapes the fold cannot prove keep the
/// redirect instead of guessing a status.
#[test]
fn empty_herestring_refusals_keep_the_shell_out() {
    let mut counted = herestring(exec_stmt("grep", &["-c", "x"]), "");
    assert!(!empty_herestring_to_status(&mut counted), "grep -c prints 0");

    let mut bare_tr = herestring(exec_stmt("tr", &[]), "");
    assert!(!empty_herestring_to_status(&mut bare_tr), "bare tr exits 1");

    let mut cat_file = herestring(exec_stmt("cat", &["/etc/hosts"]), "");
    assert!(!empty_herestring_to_status(&mut cat_file), "cat reads the file");

    let mut non_empty = herestring(exec_stmt("cat", &[]), "text\n");
    assert!(!empty_herestring_to_status(&mut non_empty), "non-empty body");
}

/// Isolates `pin_bash_shapes`: the model's two answers are measured on the
/// real shell, on the same witnesses.
#[test]
fn bash_agrees_that_an_empty_herestring_has_a_provable_status() {
    let ok = std::process::Command::new("bash")
        .arg("-c")
        .arg("cat <<< ''")
        .status()
        .expect("bash");
    assert!(ok.success(), "bash: `cat <<< ''` exits 0");
    let no_match = std::process::Command::new("bash")
        .arg("-c")
        .arg("grep x <<< ''")
        .status()
        .expect("bash");
    assert!(!no_match.success(), "bash: `grep x <<< ''` exits 1");
}

// ── shir_native_while_multi ─────────────────────────────────────────────

fn multi_cond_while(prefix: &str, test_words: &[&str]) -> IrStmt {
    IrStmt::While {
        cond: IrExpr::Arrow(vec![
            block(echo_stmt(prefix)),
            exec_stmt("test", test_words),
        ]),
        body: vec![echo_stmt("body")],
    }
}

/// Isolates `pin_echo_runs_before_the_test`: the folded loop keeps the echo
/// ahead of the guard, so the failing iteration still prints.
#[test]
fn the_prefix_echo_stays_before_the_guard() {
    let mut stmt = multi_cond_while("c", &["$i", "-lt", "5"]);
    assert!(native_while_multi_cond(&mut stmt));
    let IrStmt::While { cond, body } = &stmt else {
        panic!("expected the loop");
    };
    assert!(matches!(cond, IrExpr::Bool(true)), "the fold runs while (1)");
    assert_eq!(body.len(), 3, "echo, the guard, then the original body");
    assert!(
        matches!(&body[0], IrStmt::Output { value: IrExpr::Str(s, _), .. } if s == "c"),
        "the echo is the first statement: {:?}",
        body[0]
    );
    assert!(matches!(&body[1], IrStmt::If { .. }), "the guard is second");
    assert!(
        matches!(&body[2], IrStmt::Expr(IrExpr::Call { func, args })
            if func == "exec"
                && format!("{args:?}").contains("body")),
        "the original body follows the guard: {:?}",
        body[2]
    );
}

/// Isolates `pin_guard_failure_zeroes_status` and
/// `pin_dropped_reset_leaks_status`: the false arm resets both status
/// variables BEFORE it breaks.
#[test]
fn the_failing_guard_resets_status_then_breaks() {
    let mut stmt = multi_cond_while("c", &["$i", "-lt", "5"]);
    assert!(native_while_multi_cond(&mut stmt));
    let IrStmt::While { body, .. } = &stmt else {
        panic!("expected the loop");
    };
    let IrStmt::If { elsifs, else_, .. } = &body[1] else {
        panic!("expected the guard If");
    };
    assert!(elsifs.is_empty());
    assert_eq!(else_.len(), 2, "reset then break");
    assert!(
        matches!(&else_[0], IrStmt::RawText(s)
            if s.contains("$main_exit_code = $CHILD_ERROR = 0")),
        "the reset must zero both status variables: {:?}",
        else_[0]
    );
    assert!(
        matches!(&else_[1], IrStmt::Expr(IrExpr::Call { func, args })
            if func == "break" && args.is_empty()),
        "the false arm must leave the loop: {:?}",
        else_[1]
    );
}

/// Isolates `pin_refuses_non_echo_prefix`: anything but a literal echo in
/// the prefix keeps the original loop.
#[test]
fn a_non_echo_prefix_is_refused() {
    let mut stmt = multi_cond_while("c", &["$i", "-lt", "5"]);
    let IrStmt::While { cond, .. } = &mut stmt else { panic!("loop") };
    *cond = IrExpr::Arrow(vec![
        block(exec_stmt("ls", &[])),
        block(echo_stmt("c")),
        exec_stmt("test", &["$i", "-lt", "5"]),
    ]);
    assert!(!native_while_multi_cond(&mut stmt), "ls is not a literal echo");
}

