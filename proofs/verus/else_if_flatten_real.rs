// REAL-CODE PROOF of `src/transforms/else_if_flatten.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `else_is_flattenable`, `stmt_is_flattenable`, `flatten_one` and
// `flatten_chain` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts, so Verus checks the gate and the chain-flattening loop on the
// shipped source.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches.
//   * The recursive walker (`transform`, `walk`, `stmts_of`) is not verified
//     here. The proof covers the chain decision and the folding loop.
//
// PROVED (for every statement):
//   * `else_is_flattenable(else_)` is true iff `else_` is exactly one
//     `IrStmt::If` whose own `elsifs` vector is empty (`spec_flattenable_seq`).
//   * `stmt_is_flattenable(s)` is true iff `s` is an `If` with such an `else_`.
//   * One `flatten_one(st)` step:
//       - fires iff `st` is an `If` whose `else_` is flattenable
//         (`spec_flattenable_stmt`);
//       - when it does not fire, `st` is unchanged;
//       - when it fires, the result has the same condition and then-body,
//         appends `(nested.cond, nested.then)` to `elsifs`, and replaces
//         `else_` with the nested `If`'s else-body (`spec_step_stmt`);
//       - one firing strictly lowers the chain count.
//   * `flatten_chain(st)` applies `flatten_one` while
//     `stmt_is_flattenable(st)` holds, returns `changed` iff `st` changed,
//     and leaves `st` equal to the repeated-step fixed point
//     `spec_flatten_v(spec_view_stmt(old(st)))`.
//
// SOURCE EDITS (semantics-preserving):
//   * the `matches!` gate is extracted into `else_is_flattenable`, with
//     `stmt_is_flattenable` as the statement-level wrapper;
//   * the loop body is extracted into `flatten_one`, called by
//     `flatten_chain` while the gate holds.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for slice/Vec primitives;
//   * the stub `ir` types stand for the real IR types;
//   * branch-selection preservation of flattening is the standalone model's
//     law (`flatten_sound` in `proofs/verus/elseif_flatten.rs`), not
//     re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/else_if_flatten_real.rs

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

pub enum IrExpr {
    Cond(nat),
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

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
    While {
        cond: IrExpr,
        body: Vec<IrStmt>,
    },
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    For {
        var: String,
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
    },
    Redirect {
        inner: Vec<IrStmt>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Other(nat),
}

} // verus!
}

verus! {

// ---- chain shape and one-step relation ----------------------------------

pub open spec fn spec_inner_flattenable(s: ir::IrStmt) -> bool {
    match s {
        ir::IrStmt::If { elsifs, .. } => elsifs@.len() == 0,
        _ => false,
    }
}

pub open spec fn spec_flattenable_seq(el: Seq<ir::IrStmt>) -> bool {
    el.len() == 1 && spec_inner_flattenable(el[0])
}

pub enum SStmt {
    If {
        cond: ir::IrExpr,
        then: Seq<ir::IrStmt>,
        elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
        else_: Seq<ir::IrStmt>,
    },
    Other(ir::IrStmt),
}

pub open spec fn spec_view_stmt(s: ir::IrStmt) -> SStmt {
    match s {
        ir::IrStmt::If { cond, then, elsifs, else_ } => SStmt::If {
            cond,
            then: then@,
            elsifs: elsifs@,
            else_: else_@,
        },
        _ => SStmt::Other(s),
    }
}

pub open spec fn spec_flattenable_v(v: SStmt) -> bool {
    match v {
        SStmt::If { else_, .. } => spec_flattenable_seq(else_),
        _ => false,
    }
}

pub open spec fn spec_flattenable_stmt(s: ir::IrStmt) -> bool {
    spec_flattenable_v(spec_view_stmt(s))
}

/// Relation form of one step: `out` is the next state of `s`.
pub open spec fn spec_step_stmt(s: ir::IrStmt, out: ir::IrStmt) -> bool {
    match s {
        ir::IrStmt::If { cond, then, elsifs, else_ } => {
            if spec_flattenable_seq(else_@) {
                match else_@[0] {
                    ir::IrStmt::If { cond: c2, then: t2, else_: el2, .. } => match out {
                        ir::IrStmt::If { cond: oc, then: ot, elsifs: oels, else_: oel } => {
                            oc == cond && ot@ == then@
                                && oels@ == elsifs@.push((c2, t2))
                                && oel@ == el2@
                        }
                        _ => false,
                    },
                    _ => false,
                }
            } else {
                out == s
            }
        }
        _ => out == s,
    }
}

pub open spec fn spec_step_v(v: SStmt) -> SStmt {
    match v {
        SStmt::If { cond, then, elsifs, else_ } => {
            if spec_flattenable_seq(else_) {
                match else_[0] {
                    ir::IrStmt::If { cond: c2, then: t2, else_: el2, .. } => SStmt::If {
                        cond,
                        then,
                        elsifs: elsifs.push((c2, t2)),
                        else_: el2@,
                    },
                    _ => v,
                }
            } else {
                v
            }
        }
        _ => v,
    }
}

// ---- chain count and repeated-step fixed point --------------------------

pub open spec fn spec_count_stmt(s: ir::IrStmt) -> nat
    decreases s,
{
    match s {
        ir::IrStmt::If { else_, .. } => 1 + spec_count_seq(else_@),
        _ => 0,
    }
}

pub open spec fn spec_count_seq(el: Seq<ir::IrStmt>) -> nat
    decreases el,
{
    if el.len() == 0 {
        0
    } else {
        spec_count_stmt(el[0]) + spec_count_seq(el.drop_first())
    }
}

pub open spec fn spec_count_v(v: SStmt) -> nat {
    match v {
        SStmt::If { else_, .. } => 1 + spec_count_seq(else_),
        SStmt::Other(s) => spec_count_stmt(s),
    }
}

pub open spec fn spec_flatten_fuel(v: SStmt, fuel: nat) -> SStmt
    decreases fuel,
{
    if fuel == 0 {
        v
    } else {
        let v1 = spec_step_v(v);
        if v1 == v {
            v
        } else {
            spec_flatten_fuel(v1, (fuel - 1) as nat)
        }
    }
}

pub open spec fn spec_flatten_v(v: SStmt) -> SStmt {
    spec_flatten_fuel(v, spec_count_v(v))
}

// ---- helper lemmas ------------------------------------------------------

pub proof fn lemma_step_v_count(v: SStmt)
    requires spec_step_v(v) != v,
    ensures spec_count_v(spec_step_v(v)) < spec_count_v(v),
{
    match v {
        SStmt::If { cond, then, elsifs, else_ } => {
            assert(spec_flattenable_seq(else_));
            assert(else_.len() == 1);
            let nested = else_[0];
            match nested {
                ir::IrStmt::If { cond: c2, then: t2, else_: el2, .. } => {
                    assert(spec_step_v(v) == SStmt::If {
                        cond,
                        then,
                        elsifs: elsifs.push((c2, t2)),
                        else_: el2@,
                    });
                    // old count = 1 + count(else_[0]) = 2 + count(el2);
                    // new count = 1 + count(el2).
                    reveal_with_fuel(spec_count_seq, 3);
                }
                _ => {
                    assert(false);
                }
            }
        }
        SStmt::Other(_) => {
            assert(spec_step_v(v) == v);
        }
    }
}

pub proof fn lemma_flattenable_changes(v: SStmt)
    requires spec_flattenable_v(v),
    ensures spec_step_v(v) != v,
{
    match v {
        SStmt::If { cond, then, elsifs, else_ } => {
            assert(else_.len() == 1);
            let nested = else_[0];
            match nested {
                ir::IrStmt::If { cond: c2, then: t2, else_: el2, .. } => {
                    let pushed = elsifs.push((c2, t2));
                    assert(pushed.len() == elsifs.len() + 1);
                    if spec_step_v(v) == v {
                        assert(pushed == elsifs);
                        assert(false);
                    }
                }
                _ => {
                    assert(false);
                }
            }
        }
        SStmt::Other(_) => {
            assert(false);
        }
    }
}

pub proof fn lemma_step_v_fixed(v: SStmt)
    requires spec_step_v(v) == v,
    ensures spec_flatten_v(v) == v,
{
    reveal_with_fuel(spec_flatten_fuel, 2);
}

pub proof fn lemma_not_flattenable_step(v: SStmt)
    requires !spec_flattenable_v(v),
    ensures spec_step_v(v) == v,
{
    match v {
        SStmt::If { else_, .. } => {
            assert(!spec_flattenable_seq(else_));
        }
        SStmt::Other(_) => {}
    }
}

pub proof fn lemma_flatten_fuel_saturates(v: SStmt, big: nat)
    requires big >= spec_count_v(v),
    ensures spec_flatten_fuel(v, big) == spec_flatten_v(v),
    decreases big,
{
    reveal_with_fuel(spec_flatten_fuel, 2);
    if big > 0 {
        let v1 = spec_step_v(v);
        if v1 != v {
            lemma_step_v_count(v);
            lemma_flatten_fuel_saturates(v1, (big - 1) as nat);
            lemma_flatten_fuel_saturates(v1, (spec_count_v(v) - 1) as nat);
            assert(spec_count_v(v) > 1);
            assert(spec_count_v(v1) <= spec_count_v(v) - 1);
        }
    }
}

pub proof fn lemma_step_v_commute(v: SStmt)
    requires spec_step_v(v) != v,
    ensures spec_flatten_v(v) == spec_flatten_v(spec_step_v(v)),
{
    let v1 = spec_step_v(v);
    lemma_step_v_count(v);
    reveal_with_fuel(spec_flatten_fuel, 2);
    lemma_flatten_fuel_saturates(v1, (spec_count_v(v) - 1) as nat);
}

pub proof fn lemma_step_stmt_ok(s: ir::IrStmt, out: ir::IrStmt)
    requires spec_step_stmt(s, out),
    ensures
        spec_view_stmt(out) == spec_step_v(spec_view_stmt(s)),
        spec_flatten_v(spec_view_stmt(out)) == spec_flatten_v(spec_view_stmt(s)),
        spec_count_v(spec_view_stmt(out)) <= spec_count_v(spec_view_stmt(s)),
        spec_step_v(spec_view_stmt(out)) != spec_view_stmt(out)
            ==> spec_count_v(spec_view_stmt(out)) < spec_count_v(spec_view_stmt(s)),
        spec_flattenable_v(spec_view_stmt(s))
            ==> spec_count_v(spec_view_stmt(out)) < spec_count_v(spec_view_stmt(s)),
{
    let v = spec_view_stmt(s);
    let vo = spec_view_stmt(out);
    match s {
        ir::IrStmt::If { cond, then, elsifs, else_ } => {
            if spec_flattenable_seq(else_@) {
                let nested = else_@[0];
                match nested {
                    ir::IrStmt::If { cond: c2, then: t2, else_: el2, .. } => {
                        assert(vo == spec_step_v(v));
                        lemma_flattenable_changes(v);
                        lemma_step_v_count(v);
                        lemma_step_v_commute(v);
                    }
                    _ => {
                        assert(false);
                    }
                }
            } else {
                assert(out == s);
                assert(vo == v);
            }
        }
        _ => {
            assert(out == s);
            assert(vo == v);
        }
    }
}

} // verus!

#[path = "../../src/transforms/else_if_flatten.rs"]
mod real;

fn main() {}
