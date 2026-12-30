//! stray-reserved-word — a command whose NAME is a bare shell grammar token
//! (`)` / `}`) is a bash syntax error; lower it (and everything after it) to
//! the abort, preserving the statements that bash already ran.
//!
//! ## Need
//!
//! bash treats `)` and `}` as reserved words in grammar positions. A stray
//! one is a *parse* error: bash runs the lines before it, prints
//! `syntax error near unexpected token ...` on stderr, and exits 2 —
//! discarding the rest of the script.
//!
//! The core parser does not reject them: it recovers a stray top-level `)`
//! as `SimpleCommand { name: Word::literal(")") }` (parser/commands.rs,
//! "the ESTree runner's stray-`)` path then matches bash"), and the same
//! shape reaches the IR for `}`. Every backend then treats `)` as a program
//! to EXECUTE:
//!
//! ```text
//! perl → system('bash', '-c', q(')')); $? >> 8    → rc 127
//! shir → {"func":"exec","args":[{"Str":")"},{"Array":[]}]}
//! ```
//!
//! So the gate saw `exit code (bash=2 perl=127)`
//! (parse-unexpected-parenclose.sh) and `stdout mismatch, exit code
//! (bash=2 perl=0)` (parse-unexpected-braceclose.sh) — bash has already
//! printed the preceding `echo "hello"` in both.
//!
//! ## Lowering
//!
//! At the first stray reserved word: keep the statements BEFORE it (bash
//! already ran them — their output must survive), then replace it and the
//! whole tail with `IrStmt::Exit(Some(2))`. The diagnostic goes to stderr
//! the way bash prints it.
//!
//! ## Placement
//!
//! A shared transform (`transforms.rs`), like the rest of the marketplace:
//! "a stray reserved word is a syntax error" is a property of the SOURCE
//! language, not of any one backend, so every renderer should inherit it.
//!
//! ## Semantics / limits
//!
//! - Only a command NAME is inspected. `)` / `}` as a *quoted* word
//!   (`echo ')'`, `echo ")"`) is a legal argument in bash and arrives as a
//!   Str/Interpolate inside an `Array`, never as the command name — so
//!   those are untouched.
//! - An unquoted `)` used as an *argument* (`echo hi )`) is dropped by the
//!   parser before we see it (the args array is empty), so this transform
//!   cannot catch that variant; it stays a core-parser gap.
//! - The stderr text mirrors bash's shape but not its byte-exact wording
//!   (bash quotes the token and the offending line). The gate compares
//!   stdout and exit status, not stderr.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{IrExpr, IrStmt, StrStyle};

/// A bare shell grammar token that can never be a command name.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (cmd@ == ")"@ || cmd@ == "}"@),
))]
fn stray_reserved_word(cmd: &str) -> bool {
    cmd == ")" || cmd == "}"
}

/// A literal that round-trips through the A1 contract: `StrStyle::Raw` has
/// no wire representation (the deserializer's `_` arm maps it to
/// `DoubleQuoted`), and shir_json_in's `corpus_roundtrip_byte_equal` test
/// fails on the drift. `SingleQuoted` is on the wire AND renders as a Perl
/// single-quoted literal (no `$`/`@` interpolation) — which matters for the
/// diagnostic, whose token text can contain either.
fn st(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::SingleQuoted)
}

/// The command-name word of an exec/builtin call, if literal.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r is Some <==> crate::spec_exec_name(*e) is Some,
        r is Some ==> r->Some_0@ == crate::spec_exec_name(*e)->Some_0,
))]
fn exec_name(e: &IrExpr) -> Option<&str> {
    let IrExpr::Call { func, args } = e else {
        return None;
    };
    if !(func.as_str() == "exec" || func.as_str() == "builtin") {
        return None;
    }
    match args.first() {
        Some(IrExpr::Str(cmd, _)) => Some(cmd.as_str()),
        _ => None,
    }
}

/// Whether a statement is a stray-reserved-word command.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (crate::spec_stray_at(*s) is Some),
))]
fn stmt_is_stray(s: &IrStmt) -> bool {
    match s {
        IrStmt::Expr(e) => match exec_name(e) {
            Some(cmd) => stray_reserved_word(cmd),
            None => false,
        },
        _ => false,
    }
}

/// The stray token of a statement, as a string (only meaningful when
/// `stmt_is_stray(s)` holds).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_stray_at(*s) is Some ==> r@ == crate::spec_stray_at(*s)->Some_0,
))]
fn stray_token(s: &IrStmt) -> String {
    match s {
        IrStmt::Expr(e) => match exec_name(e) {
            Some(cmd) => cmd.to_string(),
            None => ")".to_string(),
        },
        _ => ")".to_string(),
    }
}

/// The unconditional abort statement: bash's syntax-error verdict.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_abort_shape(r, token@),
))]
fn syntax_error_exit(token: &str) -> IrStmt {
    IrStmt::Block(vec![
        IrStmt::Warn {
            expr: st(&format!(
                "syntax error near unexpected token `{}'",
                token.replace('\'', "\\'")
            )),
            carp: false,
        },
        IrStmt::Exit(Some(IrExpr::Int(2))),
    ])
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r == crate::spec_has_stray(old(stmts)@),
        !r ==> final(stmts)@ == old(stmts)@,
        r ==> crate::spec_replaced(
            old(stmts)@,
            final(stmts)@,
            crate::spec_first_pos(old(stmts)@),
            crate::spec_first_tok(old(stmts)@),
        ),
))]
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let mut pos: usize = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= pos <= stmts@.len(),
        crate::spec_first_stray_from(stmts@, 0) == crate::spec_first_stray_from(stmts@, pos as int),
        decreases stmts@.len() - pos,
    ))]
    while pos < stmts.len() && !stmt_is_stray(&stmts[pos]) {
        pos += 1;
    }
    if pos >= stmts.len() {
        #[cfg(verus_only)]
        proof! {
            assert(pos as int >= stmts@.len());
            assert(crate::spec_first_stray_from(stmts@, pos as int) is None);
        }
        return false;
    }
    #[cfg(verus_only)]
    proof! {
        assert(pos < stmts@.len());
        assert(crate::spec_stray_at(stmts@[pos as int]) is Some);
        assert(crate::spec_first_stray_from(stmts@, pos as int)
            == Some((pos as int, crate::spec_stray_at(stmts@[pos as int])->Some_0)));
        assert(crate::spec_first_stray_from(stmts@, 0)
            == Some((pos as int, crate::spec_stray_at(stmts@[pos as int])->Some_0)));
    }
    let token = stray_token(&stmts[pos]);
    #[cfg(verus_only)]
    proof! {
        assert(token@ == crate::spec_first_tok(stmts@));
    }
    // keep the prefix (bash already ran it), drop the stray word and tail
    stmts.truncate(pos);
    stmts.push(syntax_error_exit(&token));
    #[cfg(verus_only)]
    proof! {
        assert(final(stmts)@.subrange(0, pos as int) == old(stmts)@.subrange(0, pos as int));
        assert(final(stmts)@.len() == pos as int + 1);
        assert(crate::spec_abort_shape(final(stmts)@[pos as int], crate::spec_first_tok(old(stmts)@)));
        assert(crate::spec_replaced(
            old(stmts)@,
            final(stmts)@,
            crate::spec_first_pos(old(stmts)@),
            crate::spec_first_tok(old(stmts)@),
        ));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrExpr, IrStmt};

    fn echo(word: &str) -> IrStmt {
        IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![
                IrExpr::Str("echo".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![IrExpr::Str(word.to_string(), StrStyle::DoubleQuoted)]),
            ],
        })
    }

    fn exec_word(word: &str) -> IrStmt {
        IrStmt::Expr(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                IrExpr::Str(word.to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![]),
            ],
        })
    }

    #[test]
    fn stray_parenclose_keeps_prefix_and_exits_2() {
        let mut stmts = vec![echo("hello"), exec_word(")"), echo("never")];
        assert!(transform(&mut stmts));
        // prefix survives, tail is replaced by the abort
        assert_eq!(stmts.len(), 2);
        assert!(matches!(&stmts[0], IrStmt::Expr(IrExpr::Call { func, .. }) if func == "builtin"));
        let IrStmt::Block(body) = &stmts[1] else { panic!("expected Block") };
        assert!(matches!(body.last(), Some(IrStmt::Exit(Some(IrExpr::Int(2))))));
    }

    #[test]
    fn stray_braceclose_is_caught() {
        let mut stmts = vec![echo("hi"), exec_word("}")];
        assert!(transform(&mut stmts));
        assert_eq!(stmts.len(), 2);
    }

    #[test]
    fn quoted_and_ordinary_words_are_untouched() {
        // a quoted `)` is an ARGUMENT (inside the Array), not the name
        let mut stmts = vec![echo(")"), echo("done")];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts.len(), 2);
        let mut stmts = vec![exec_word("date")];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts.len(), 1);
    }
}
