// REAL-CODE PROOF of `src/transforms/unreachable_after_exit.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `keep_len` body carries a `#[cfg_attr(verus_only, verus_spec(...))]`
// contract, so Verus checks the truncation boundary on the shipped source.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. `shir` is a stub for the shared
//     terminator predicate (`crate::shir::stmt_terminates`) called by the
//     transform.
//   * `pass` / `transform` (the structural walker and nested-body rebuild)
//     are not verified here. This proof covers the list cutoff decision:
//     `keep_len(stmts, in_fn)` scans from the front and returns the length
//     of the kept prefix through the first direct terminator (or the whole
//     list when no terminator is present). `pass` uses that cutoff to keep
//     exactly the prefix and to mark a dropped tail as changed.
//
// PROVED (for every statement list and `in_fn`):
//   * `keep_len(stmts, in_fn)` equals `spec_keep_len(stmts@, in_fn)`: the
//     index just past the first statement for which the shared terminator
//     predicate is true, or `stmts.len()` when none is true.
//   * If the first terminating position is `k`, the cutoff is `k + 1`.
//   * If no statement terminates, the cutoff is the full list length.
//
// SOURCE EDITS (semantics-preserving):
//   * the scan for the first direct terminator is extracted into
//     `keep_len(&[IrStmt], bool) -> usize`; `pass` computes that cutoff and
//     keeps the same prefix as the old `dead` flag loop, still marking the
//     pass changed exactly when a tail is dropped, and still skipping the
//     body walk of the terminating statement itself.
//
// TRUSTED BOUNDARY (not proved here):
//   * `crate::shir::stmt_terminates` is modelled by the uninterpreted spec
//     `spec_terminates`; the shipped predicate is shared with renderers and
//     its arm laws are the standalone models `proofs/verus/uae_terminators.rs`
//     and `proofs/verus/elim_trio.rs`.
//   * the vstd specs for slice/Vec/String primitives;
//   * the stub `ir` / `shir` types stand for the real IR and terminator
//     predicate;
//   * semantic soundness of dropping the unreachable tail is the standalone
//     model's law (`uae_sound`, `trunc_sound`), not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/unreachable_after_exit_real.rs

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

pub struct IrExpr;

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

pub enum IrStmt {
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For {
        var: String,
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    While {
        cond: IrExpr,
        body: Vec<IrStmt>,
    },
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    Exit(Option<IrExpr>),
    Break,
    Continue,
    Return(Option<IrExpr>),
    Expr(IrExpr),
}

} // verus!
}

verus! {

pub uninterp spec fn spec_terminates(st: ir::IrStmt, in_fn: bool) -> bool;

} // verus!

pub mod shir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[verifier::external_body]
pub fn stmt_terminates(st: &crate::ir::IrStmt, in_fn: bool) -> (r: bool)
    ensures r == crate::spec_terminates(*st, in_fn),
{
    false
}

} // verus!
}

verus! {

// ---- list cutoff spec ----------------------------------------------------

pub open spec fn spec_first_term(s: Seq<ir::IrStmt>, i: int, in_fn: bool) -> int
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        s.len() as int
    } else if spec_terminates(s[i], in_fn) {
        i + 1
    } else {
        spec_first_term(s, i + 1, in_fn)
    }
}

pub open spec fn spec_keep_len(s: Seq<ir::IrStmt>, in_fn: bool) -> int {
    spec_first_term(s, 0, in_fn)
}

// ---- laws about the cutoff -----------------------------------------------

pub proof fn lemma_first_term_at(s: Seq<ir::IrStmt>, i: int, in_fn: bool)
    requires
        0 <= i < s.len(),
        spec_terminates(s[i], in_fn),
    ensures spec_first_term(s, i, in_fn) == i + 1,
{
    reveal_with_fuel(spec_first_term, 2);
}

pub proof fn lemma_first_term_past(s: Seq<ir::IrStmt>, i: int, in_fn: bool)
    requires
        0 <= i < s.len(),
        !spec_terminates(s[i], in_fn),
    ensures spec_first_term(s, i, in_fn) == spec_first_term(s, i + 1, in_fn),
{
    reveal_with_fuel(spec_first_term, 2);
}

proof fn lemma_first_term_reaches(s: Seq<ir::IrStmt>, k: int, in_fn: bool)
    requires
        0 <= k <= s.len(),
        forall|j: int| 0 <= j < k ==> !spec_terminates(s[j], in_fn),
    ensures spec_first_term(s, 0, in_fn) == spec_first_term(s, k, in_fn),
    decreases k,
{
    if k > 0 {
        lemma_first_term_reaches(s, k - 1, in_fn);
        lemma_first_term_past(s, k - 1, in_fn);
    }
}

pub proof fn lemma_keep_len_at(s: Seq<ir::IrStmt>, k: int, in_fn: bool)
    requires
        0 <= k < s.len(),
        forall|j: int| 0 <= j < k ==> !spec_terminates(s[j], in_fn),
        spec_terminates(s[k], in_fn),
    ensures spec_keep_len(s, in_fn) == k + 1,
{
    lemma_first_term_reaches(s, k, in_fn);
    lemma_first_term_at(s, k, in_fn);
}

pub proof fn lemma_keep_len_all_keep(s: Seq<ir::IrStmt>, in_fn: bool)
    requires forall|j: int| 0 <= j < s.len() ==> !spec_terminates(s[j], in_fn),
    ensures spec_keep_len(s, in_fn) == s.len(),
{
    reveal_with_fuel(spec_first_term, 2);
    lemma_first_term_reaches(s, s.len() as int, in_fn);
}

} // verus!

#[path = "../../src/transforms/unreachable_after_exit.rs"]
mod real;

fn main() {}
