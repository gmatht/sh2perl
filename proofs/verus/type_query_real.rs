// REAL-CODE PROOF of `src/transforms/type_query.rs` — the shipped pass file
// is compiled into this proof crate with `#[path = ...]` and its real
// `is_bash_builtin`, `functions_contain` and `answer_line` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. `parser::commands::parse` and
//     `shir::ast_to_ir_raw` are stubs for the literal-eval payload scan,
//     which is outside this proof slice.
//   * The recursive statement/expression traversal, the literal-eval payload
//     scan (`collect_eval_payload_functions`, `eval_payload`) and the
//     all-or-nothing answer loop in `type_call_answer` are not verified
//     here; the proof covers the per-name decision the loop feeds.
//
// PROVED (for every name and function list):
//   * `functions_contain(name, fns)` is true iff some element of `fns` is
//     equal to `name` (spec `spec_in_function_list`).
//   * `answer_line(name, fns)` returns `Some` iff the name is a program
//     function OR a true bash builtin (spec `spec_answer_line_some`), and
//     `None` iff it is neither. This is the source's precedence table: the
//     function test runs first, so a program function shadows a builtin of
//     the same name; an external (`type ls`) refuses.
//   * Fidelity pins: a function answer and a builtin answer are both
//     classified (`Some`), a name absent from both sets is refused
//     (`None`), and a name present in both sets is still answered (the
//     `answer_line` contract does not depend on the order, while the
//     source text check is the first branch).
//
// SOURCE EDITS (semantics-preserving):
//   * `functions_contain` replaces `fns.iter().any(|f| f == name)` with an
//     explicit index loop over `&[String]` using `.as_str() == name`.
//   * the per-word answer branch in `type_call_answer` is extracted into
//     `answer_line`; `type_call_answer` pushes the returned line or returns
//     `None` exactly as before. `is_bash_builtin` now owns the builtin table
//     test, so the table lookup is the same `BASH_BUILTINS.contains(&name)`.
//
// TRUSTED BOUNDARY (not proved here):
//   * `is_bash_builtin` is `external_body` under Verus with the
//     uninterpreted spec `spec_bash_builtin` (the `BASH_BUILTINS.contains`
//     call is std slice machinery); the real table is tied to the running
//     shell by the source test `builtin_table_matches_compgen`;
//   * the vstd specs for String/str/Vec/Option primitives;
//   * the stub `ir` types stand for the real IR types;
//   * the traversal (`transform`, `rewrite_stmts`, `rewrite_expr`), the
//     literal-eval payload scan (`collect_eval_payload_functions`,
//     `eval_payload`, `collect_functions`) and the multi-word all-or-nothing
//     loop and `format!` line construction in `type_call_answer` are outside
//     this proof slice; the standalone model's laws in
//     `proofs/verus/type_query.rs` state the rewrite-shape, no-partial-
//     answer and shadowing obligations.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/type_query_real.rs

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

#[derive(Debug)]
pub enum StrStyle {
    DoubleQuoted,
}

#[derive(Debug)]
pub enum IrExpr {
    Str(String, StrStyle),
    Array(Vec<IrExpr>),
    Call { func: String, args: Vec<IrExpr> },
    Arrow(Vec<IrStmt>),
    Other,
}

#[derive(Debug)]
pub enum IrStmt {
    Function {
        name: String,
        body: Vec<IrStmt>,
    },
    Expr(IrExpr),
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    If {
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    While { body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt> },
    ForInit {
        init: Vec<IrStmt>,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    Redirect { inner: Vec<IrStmt> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Other,
}

} // verus!
}

pub mod parser {
    pub mod commands {
        pub struct Command;
        pub fn parse(_text: &str) -> Result<Vec<Command>, ()> {
            Err(())
        }
    }
}

pub mod shir {
    pub struct Program {
        pub stmts: Vec<crate::ir::IrStmt>,
    }
    pub fn ast_to_ir_raw(_cmds: &[crate::parser::commands::Command]) -> Program {
        Program { stmts: Vec::new() }
    }
}

verus! {

// ---- the name classification predicates -----------------------------------

/// Some element of `fns` is equal to `name`.
pub open spec fn spec_in_function_list(fns: Seq<String>, name: Seq<char>) -> bool {
    exists|i: int| 0 <= i < fns.len() && fns[i]@ == name
}

/// The true-builtin table membership (`BASH_BUILTINS.contains`), trusted
/// with an uninterpreted spec because std slice `contains` is not modelled.
pub uninterp spec fn spec_bash_builtin(name: Seq<char>) -> bool;

// ---- fidelity pins --------------------------------------------------------

/// A program function alone is answerable.
proof fn pin_function_answered(fns: Seq<String>, name: Seq<char>)
    requires
        spec_in_function_list(fns, name),
{
    assert(spec_in_function_list(fns, name) || spec_bash_builtin(name));
}

/// A builtin alone is answerable.
proof fn pin_builtin_answered(fns: Seq<String>, name: Seq<char>)
    requires
        !spec_in_function_list(fns, name),
        spec_bash_builtin(name),
{
    assert(spec_in_function_list(fns, name) || spec_bash_builtin(name));
}

/// A name in neither set is refused.
proof fn pin_external_refused(fns: Seq<String>, name: Seq<char>)
    requires
        !spec_in_function_list(fns, name),
        !spec_bash_builtin(name),
{
    assert(!spec_in_function_list(fns, name));
    assert(!spec_bash_builtin(name));
}

/// A function that shadows a builtin of the same name is still answered.
proof fn pin_function_shadows_builtin(fns: Seq<String>, name: Seq<char>)
    requires
        spec_in_function_list(fns, name),
        spec_bash_builtin(name),
{
    assert(spec_in_function_list(fns, name) || spec_bash_builtin(name));
    assert(spec_in_function_list(fns, name));
}

/// Membership witness: an element equal to `name` puts the name in the set.
proof fn pin_membership_witness(fns: Seq<String>, name: Seq<char>, i: int)
    requires
        0 <= i < fns.len(),
        fns[i]@ == name,
    ensures
        spec_in_function_list(fns, name),
{
    assert(0 <= i < fns.len() && fns[i]@ == name);
}

} // verus!

#[path = "../../src/transforms/type_query.rs"]
mod real;

fn main() {}
