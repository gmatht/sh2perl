// REAL-CODE PROOF of `src/shir_passes/definedor_hoist.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `is_leaf` and `hoist_one` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts, so Verus checks them on the shipped source.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. `shir_passes` is a stub of the real
//     trait/signature surface (`Transform`, `PassContext`).
//   * The recursive walkers (`rewrite_block`, `descend`) and `DefinedOrHoist`
//     are not verified here. This proof covers the hoist decision and the
//     exact hoisted pair it builds.
//
// PROVED (for every statement / counter):
//   * `is_leaf(e)` is true iff `e` is `Var`/`Int`/`Str`/`Bool`
//     (spec `spec_is_leaf`).
//   * `hoist_one(st, n)`:
//       - when `st` is `Assign` with one target and a `DefinedOr` expression
//         whose subject is not a leaf (`spec_hoistable`), it returns
//         `Ok((bind, assign))`, increments `n` by 1, and names the temp
//         `spec_temp_name(old n)`:
//           - `bind` is `Assign` with one plain target (`var == tmp`, no
//             sigil, no indices), the original subject as its expression, and
//             `asm: None` (`spec_bind_matches`);
//           - `assign` is the original assignment with the same targets and
//             `asm`, and a `DefinedOr` over `Var(tmp)` and the original
//             default (`spec_rewrite_shape`);
//       - otherwise it returns `Err(st)` with `st` unchanged, `n` unchanged,
//         and `st` not hoistable.
//
// SOURCE EDITS (semantics-preserving):
//   * the inline hoist branch in `rewrite_block` is extracted into
//     `hoist_one(st: IrStmt, n: &mut usize) -> Result<(IrStmt, IrStmt), IrStmt>`;
//     `rewrite_block` pushes the returned bind then the rewritten assignment
//     on `Ok`, or recurses into `descend` and pushes the statement on `Err`.
//   * the temp name is built by `temp_name(n)` (`__sh2_dor_<n>`).
//
// TRUSTED BOUNDARY (not proved here):
//   * `temp_name` is marked `external_body` in the shipped file: Verus does
//     not model `format!`, so its contract `r@ == spec_temp_name(n as int)`
//     is assumed;
//   * the vstd specs for String/Vec/char primitives;
//   * the stub `ir` / `shir_passes` types stand for the real IR and pass trait;
//   * temp-name freshness (a user variable named `__sh2_dor_<n>` could
//     collide) is the standalone model's hypothesis in
//     `proofs/verus/definedor_hoist.rs` (`hoist_matches_bash`), not proved
//     here;
//   * value/evaluation-count equivalence of the hoisted pair is the
//     standalone model's law in `proofs/verus/definedor_hoist.rs`, not
//     re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/definedor_hoist_real.rs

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

pub enum Sigil { S }

pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub struct AsmSpec { pub t: String }

pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<Sigil>,
    pub indices: Vec<IrExpr>,
}

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Var(String, Option<Sigil>),
    Bool(bool),
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
}

pub enum IrStmt {
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    Try { body: Vec<IrStmt>, excepts: Vec<TryExcept>, else_body: Vec<IrStmt>, finally_body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    For { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Case { clauses: Vec<IrCaseClause> },
    Redirect { inner: Vec<IrStmt> },
    Function { body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Select { clauses: Vec<IrCaseClause> },
    Shaderize { body: Vec<IrStmt> },
}

pub struct Sub {
    pub body: Vec<IrStmt>,
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<Sub>,
}

} // verus!
}

pub mod shir_passes {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub struct PassContext { }

pub trait Transform {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &mut crate::ir::IrProgram, ctx: &PassContext);
}

} // verus!
}

verus! {

// ---- temp name spec ------------------------------------------------------

pub open spec fn spec_num_digits(n: int) -> Seq<char>
    decreases n,
{
    if n < 0 {
        seq![]
    } else if n < 10 {
        seq![(('0' as nat + n as nat) as int) as char]
    } else {
        spec_num_digits(n / 10).push((('0' as nat + (n % 10) as nat) as int) as char)
    }
}

pub open spec fn spec_temp_name(n: int) -> Seq<char> {
    "__sh2_dor_"@ + spec_num_digits(n)
}

// ---- leaf decision -------------------------------------------------------

pub open spec fn spec_is_leaf(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Var(_, _) | ir::IrExpr::Int(_) | ir::IrExpr::Str(_, _) | ir::IrExpr::Bool(_) => true,
        _ => false,
    }
}

// ---- hoist decision and shape --------------------------------------------

pub open spec fn spec_no_sigil(s: Option<ir::Sigil>) -> bool {
    match s {
        None => true,
        _ => false,
    }
}

pub open spec fn spec_no_asm(a: Option<ir::AsmSpec>) -> bool {
    match a {
        None => true,
        _ => false,
    }
}

/// True when `st` is a single-target `Assign` of a `DefinedOr` whose subject
/// is not a leaf — the exact shape `hoist_one` rewrites.
pub open spec fn spec_hoistable(st: ir::IrStmt) -> bool {
    match st {
        ir::IrStmt::Assign { targets, expr, .. } => {
            targets@.len() == 1 && match expr {
                ir::IrExpr::DefinedOr { expr: subject, .. } => !spec_is_leaf(*subject),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Shape of the temp binding: one plain target named `tmp`, the subject as
/// its expression, no `asm`.
pub open spec fn spec_bind_shape(bind: ir::IrStmt, subject: ir::IrExpr, tmp: Seq<char>) -> bool {
    match bind {
        ir::IrStmt::Assign { targets, expr, asm } => {
            targets@.len() == 1
            && targets@[0].var@ == tmp
            && spec_no_sigil(targets@[0].sigil)
            && targets@[0].indices@.len() == 0
            && expr == subject
            && spec_no_asm(asm)
        }
        _ => false,
    }
}

pub open spec fn spec_bind_matches(bind: ir::IrStmt, st: ir::IrStmt, tmp: Seq<char>) -> bool {
    match st {
        ir::IrStmt::Assign { expr, .. } => match expr {
            ir::IrExpr::DefinedOr { expr: subject, .. } => spec_bind_shape(bind, *subject, tmp),
            _ => false,
        },
        _ => false,
    }
}

/// Shape of the rewritten assignment: the original targets and `asm`, and a
/// `DefinedOr` over `Var(tmp)` and the original default.
pub open spec fn spec_rewrite_shape(assign: ir::IrStmt, old: ir::IrStmt, tmp: Seq<char>) -> bool {
    match old {
        ir::IrStmt::Assign { targets: old_targets, expr: old_expr, asm: old_asm } => {
            match assign {
                ir::IrStmt::Assign { targets, expr, asm } => {
                    targets@ == old_targets@
                    && asm == old_asm
                    && match old_expr {
                        ir::IrExpr::DefinedOr { expr: subject, default } => {
                            !spec_is_leaf(*subject) && match expr {
                                ir::IrExpr::DefinedOr { expr: new_subj, default: new_default } => {
                                    (match *new_subj {
                                        ir::IrExpr::Var(v, s) => v@ == tmp && spec_no_sigil(s),
                                        _ => false,
                                    }) && *new_default == *default
                                }
                                _ => false,
                            }
                        }
                        _ => false,
                    }
                }
                _ => false,
            }
        }
        _ => false,
    }
}

} // verus!

#[path = "../../src/shir_passes/definedor_hoist.rs"]
mod real;

fn main() {}
