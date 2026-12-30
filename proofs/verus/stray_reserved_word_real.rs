// REAL-CODE PROOF of `src/transforms/stray_reserved_word.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]`
// and its real `stray_reserved_word`, `exec_name`, `stmt_is_stray` and
// `transform` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts, so Verus checks the real decision core and the rebuild on the
// shipped source, not on a hand-copied rewrite.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches.
//
// PROVED (for every statement list):
//   * `stray_reserved_word(cmd)` is true iff `cmd` is exactly ")" or "}".
//   * `exec_name(e)` returns the literal first argument of a `Call` whose
//     `func` is "exec" or "builtin"; otherwise None.
//   * `stmt_is_stray(s)` is true iff `s` is `Expr(e)` whose command name is
//     a stray reserved word.
//   * `transform(stmts)` returns true iff the list has a stray; on false the
//     list is unchanged; on true the result is the prefix before the FIRST
//     stray followed by one abort block (`Warn` + `Exit(2)`), with the stray
//     and the whole tail removed.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/Vec/char primitives;
//   * `syntax_error_exit` is marked `external_body` in the shipped file: its
//     body prints the diagnostic with `format!`/`replace`, which Verus does
//     not model, so its contract (`spec_abort_shape`) is assumed — the
//     diagnostic text is stderr, which the corpus gate does not compare;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/stray_reserved_word_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[derive(Clone)]
pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Call { func: String, args: Vec<IrExpr> },
}

pub enum IrStmt {
    Expr(IrExpr),
    Warn { expr: IrExpr, carp: bool },
    Exit(Option<IrExpr>),
    Block(Vec<IrStmt>),
}

} // verus!
}

verus! {

pub open spec fn spec_is_stray(cmd: Seq<char>) -> bool {
    cmd == ")"@ || cmd == "}"@
}

pub open spec fn spec_exec_name(e: ir::IrExpr) -> Option<Seq<char>> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if (func@ == "exec"@ || func@ == "builtin"@) && args@.len() > 0 {
                match args@[0] {
                    ir::IrExpr::Str(cmd, _) => Some(cmd@),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub open spec fn spec_stray_at(s: ir::IrStmt) -> Option<Seq<char>> {
    match s {
        ir::IrStmt::Expr(e) => match spec_exec_name(e) {
            Some(cmd) => if spec_is_stray(cmd) {
                Some(cmd)
            } else {
                None
            },
            None => None,
        },
        _ => None,
    }
}

// The first stray from index `i`: position and token. None if no stray.
pub open spec fn spec_first_stray_from(p: Seq<ir::IrStmt>, i: int) -> Option<(int, Seq<char>)>
    decreases p.len() - i,
{
    if i >= p.len() {
        None
    } else {
        match spec_stray_at(p[i]) {
            Some(tok) => Some((i, tok)),
            None => spec_first_stray_from(p, i + 1),
        }
    }
}

// `token.replace('\'', "\\'")` over chars.
pub open spec fn spec_escape_sq(s: Seq<char>) -> Seq<char>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else if s[0] == '\'' {
        seq!['\\', '\''] + spec_escape_sq(s.subrange(1, s.len() as int))
    } else {
        seq![s[0]] + spec_escape_sq(s.subrange(1, s.len() as int))
    }
}

pub open spec fn spec_diag(tok: Seq<char>) -> Seq<char> {
    "syntax error near unexpected token `"@ + spec_escape_sq(tok) + "'"@
}

// The abort block's shape: Block([Warn(diagnostic, SingleQuoted, no carp), Exit(2)]).
pub open spec fn spec_abort_shape(s: ir::IrStmt, tok: Seq<char>) -> bool {
    match s {
        ir::IrStmt::Block(v) => {
            v@.len() == 2
            && (match v@[0] {
                ir::IrStmt::Warn { expr: ir::IrExpr::Str(msg, style), carp } => {
                    msg@ == spec_diag(tok) && match style {
                        ir::StrStyle::SingleQuoted => true,
                        _ => false,
                    } && !carp
                }
                _ => false,
            })
            && (match v@[1] {
                ir::IrStmt::Exit(Some(ir::IrExpr::Int(n))) => n == 2,
                _ => false,
            })
        }
        _ => false,
    }
}

pub open spec fn spec_has_stray(p: Seq<ir::IrStmt>) -> bool {
    spec_first_stray_from(p, 0) is Some
}

pub open spec fn spec_first_pos(p: Seq<ir::IrStmt>) -> int {
    match spec_first_stray_from(p, 0) {
        Some((i, _)) => i,
        None => -1,
    }
}

pub open spec fn spec_first_tok(p: Seq<ir::IrStmt>) -> Seq<char> {
    match spec_first_stray_from(p, 0) {
        Some((_, t)) => t,
        None => Seq::empty(),
    }
}

// After replacing: new list is old[..pos] followed by the abort for tok.
pub open spec fn spec_replaced(
    oldp: Seq<ir::IrStmt>,
    newp: Seq<ir::IrStmt>,
    pos: int,
    tok: Seq<char>,
) -> bool {
    &&& 0 <= pos < oldp.len()
    &&& newp.len() == pos + 1
    &&& newp.subrange(0, pos) == oldp.subrange(0, pos)
    &&& spec_abort_shape(newp[pos], tok)
}

} // verus!

#[path = "../../src/transforms/stray_reserved_word.rs"]
mod real;

fn main() {}
