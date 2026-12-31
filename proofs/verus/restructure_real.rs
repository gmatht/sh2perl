// REAL-CODE PROOF of `src/shir_passes/restructure.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// pure shape helpers (`st`, `var`, `assign_stmt`, `break_stmt`, `truthy`,
// `is_loop_stmt`, and the extracted constructor helpers `backward_guard_if`,
// `forward_inverted_if`, `while_true`, `cond_while`, `dead_region_if`,
// `flag_guard_if`, `flag_tail_guard_if`, `flag_set_stmt`, `flag_clear_stmt`)
// carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `vstd` imports in the shipped file are erased under the
//     normal build.
//   * The `ir` and `shir_passes` modules below are STUBS of `src/ir.rs` and
//     `src/shir_passes/mod.rs` carrying only the node surface this pass file
//     touches. They abstract the real IR types and the PassContext/Transform
//     trait.
//   * The Vec/region drivers (`restructure_stmts`, `restructure_children`,
//     `restructure_pass`, `handle_bare_goto`, `handle_guarded_goto`,
//     `find_nested`, `descend_from`, `push_and_walk`, `handle_nested`,
//     `forward_skip_site`, `list_at`, `descend_mut`,
//     `convert_successor_exits`, `strip_jumps`, `program_has_goto`) are not
//     verified here: they mutate `Vec<IrStmt>` through `drain`/`splice`/
//     `remove`/`retain` and descend through `ir` paths. The proof covers the
//     real constructor shapes the handlers place into those lists.
//
// PROVED (for every condition / statement sequence / label / expression):
//   * `is_loop_stmt(s)` is true exactly for While/DoWhile/For/ForInit
//     (`spec_is_loop_stmt`): a Block/Subshell/Function body wrapper is NOT a
//     loop and must not receive an outer-loop guard (model `pin_block_not_loop`).
//   * `break_stmt()` is `Expr(Call { func: "break", args: [] })`
//     (`spec_break_stmt`) and `truthy()` is `Call { func: "exec",
//     args: [Str("true", DoubleQuoted)] }` (`spec_truthy_expr`).
//   * `st(s)` is `Str(s, DoubleQuoted)` (`spec_quoted_str`), `var(n)` is
//     `Var(n, None)` (`spec_var_expr`), and `assign_stmt(n, v)` is the
//     one-target `Assign` of `n` to `v` with no sigil/indices/asm
//     (`spec_assign_stmt_ok`).
//   * `backward_guard_if(cond)` is `If { cond, then: [], elsifs: [],
//     else_: [break] }` (`spec_backward_guard_if`): the model's
//     `Branch([], [Brk])` exit arm (model `span_identity_guarded` /
//     `pin_backward_span`).
//   * `forward_inverted_if(cond, skipped)` is `If { cond, then: [],
//     elsifs: [], else_: skipped }` (`spec_forward_inverted_if`): the
//     model's `Branch([], skip)` (model `branch_identity` /
//     `pin_forward_inversion`).
//   * `while_true(body)` is `While { cond: truthy(), body }`
//     (`spec_while_true`), and `cond_while(cond, body)` is
//     `While { cond, body }` (`spec_cond_while`): the model's `Loop(body)`
//     and `CondLoop(body)` (model `pin_backward_span` / `cond_identity`).
//   * `dead_region_if(skipped)` is `If { cond: Str("false",
//     DoubleQuoted), then: [], elsifs: [], else_: skipped }`
//     (`spec_dead_region_if`): the model's `Dead(skipped)` and never a loop
//     or flag node, so a forward skip needs no flag (model `list_skip` /
//     `pin_forward_skip_no_flag`).
//   * `flag_guard_if(flag)` is `If { cond: Var(flag, None), then: [break],
//     elsifs: [], else_: [] }` (`spec_flag_guard_if`);
//     `flag_tail_guard_if(flag, tail)` is `If { cond: Var(flag, None),
//     then: [], elsifs: [], else_: tail }` (`spec_flag_tail_guard_if`);
//     `flag_set_stmt(flag)` sets `flag = "1"`, and `flag_clear_stmt(flag)`
//     sets `flag = "0"` (`spec_flag_set_stmt` / `spec_flag_clear_stmt`).
//     Together they are the four protocol nodes of the model's `nested_exit`
//     `[FlagSet, Brk, FlagGuard(tail), FlagClear]` (model `flag_order` /
//     `pin_flag_protocol` / `pin_tail_guarded`).
//   * Fidelity pins mirror the model's eight `pin_*` facts on real node
//     shapes: loop predicate (block is not a loop), break/truthy constructors,
//     backward exit arm, forward inversion, dead-region skip, flag protocol,
//     and shared tail preservation for the loop/if wrappers.
//
// SOURCE EDITS (semantics-preserving):
//   * the inline `IrStmt::While`/`IrStmt::If`/`Assign` constructors in
//     `handle_bare_goto`, `handle_guarded_goto`, `handle_nested` and the
//     body-inside-if branch are extracted into the named helper functions
//     above; every field and value is unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * the stub `ir`/`shir_passes` types stand for the real IR and pass
//     plumbing;
//   * the `Vec` mutation/traversal drivers and path descent listed above are
//     outside this proof slice; the standalone model's structural laws in
//     `proofs/verus/restructure.rs` are the separate Tier-1 contract;
//   * the vstd specs for String/str/Vec/Seq primitives.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/restructure_real.rs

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

#[derive(Debug, PartialEq, Eq)]
pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

#[derive(Debug)]
pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<String>,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug)]
pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrSub {
    pub name: String,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Bool(bool),
    Var(String, Option<String>),
    Call { func: String, args: Vec<IrExpr> },
    Other,
}

#[derive(Debug)]
pub enum IrStmt {
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        asm: Option<String>,
    },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt> },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Redirect { inner: Vec<IrStmt> },
    Function { name: String, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Label(String),
    Goto(String),
    Expr(IrExpr),
    Other,
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

pub mod shir_passes {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

use crate::ir::{IrProgram, IrStmt};

pub struct PassContext;

impl PassContext {
    pub fn default() -> (r: Self) { PassContext }
}

pub trait Transform {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &mut IrProgram, _ctx: &PassContext);
}

} // verus!
}

verus! {

// ---- shape specifications over the real IR node surface -------------------

pub open spec fn spec_double_quoted(st: ir::StrStyle) -> bool {
    match st {
        ir::StrStyle::DoubleQuoted => true,
        _ => false,
    }
}

pub open spec fn spec_quoted_str(s: Seq<char>, out: ir::IrExpr) -> bool {
    match out {
        ir::IrExpr::Str(t, st) => t@ == s && spec_double_quoted(st),
        _ => false,
    }
}

pub open spec fn spec_false_str(out: ir::IrExpr) -> bool {
    spec_quoted_str("false"@, out)
}

pub open spec fn spec_var_expr(name: Seq<char>, out: ir::IrExpr) -> bool {
    match out {
        ir::IrExpr::Var(n, sig) => n@ == name && sig is None,
        _ => false,
    }
}

pub open spec fn spec_break_stmt(out: ir::IrStmt) -> bool {
    match out {
        ir::IrStmt::Expr(e) => match e {
            ir::IrExpr::Call { func, args } => func@ == "break"@ && args@.len() == 0,
            _ => false,
        },
        _ => false,
    }
}

pub open spec fn spec_truthy_expr(out: ir::IrExpr) -> bool {
    match out {
        ir::IrExpr::Call { func, args } => {
            func@ == "exec"@
                && args@.len() == 1
                && spec_quoted_str("true"@, args@[0])
        }
        _ => false,
    }
}

pub open spec fn spec_target_flag(name: Seq<char>, t: ir::AssignTarget) -> bool {
    match t {
        ir::AssignTarget { var, sigil, indices } => {
            var@ == name && sigil is None && indices@.len() == 0
        }
    }
}

pub open spec fn spec_assign_stmt_ok(
    name: Seq<char>,
    value: ir::IrExpr,
    out: ir::IrStmt,
) -> bool {
    match out {
        ir::IrStmt::Assign { targets, expr, asm } => {
            asm is None
                && expr == value
                && targets@.len() == 1
                && spec_target_flag(name, targets@[0])
        }
        _ => false,
    }
}

pub open spec fn spec_flag_assign(
    name: Seq<char>,
    digit: Seq<char>,
    out: ir::IrStmt,
) -> bool {
    match out {
        ir::IrStmt::Assign { targets, expr, asm } => {
            asm is None
                && targets@.len() == 1
                && spec_target_flag(name, targets@[0])
                && spec_quoted_str(digit, expr)
        }
        _ => false,
    }
}

pub open spec fn spec_flag_set_stmt(name: Seq<char>, out: ir::IrStmt) -> bool {
    spec_flag_assign(name, "1"@, out)
}

pub open spec fn spec_flag_clear_stmt(name: Seq<char>, out: ir::IrStmt) -> bool {
    spec_flag_assign(name, "0"@, out)
}

pub open spec fn spec_is_loop_stmt(s: ir::IrStmt) -> bool {
    match s {
        ir::IrStmt::While { .. }
        | ir::IrStmt::DoWhile { .. }
        | ir::IrStmt::For { .. }
        | ir::IrStmt::ForInit { .. } => true,
        _ => false,
    }
}

pub open spec fn spec_backward_guard_if(cond: ir::IrExpr, out: ir::IrStmt) -> bool {
    match out {
        ir::IrStmt::If { cond: c, then, elsifs, else_ } => {
            c == cond
                && then@.len() == 0
                && elsifs@.len() == 0
                && else_@.len() == 1
                && spec_break_stmt(else_@[0])
        }
        _ => false,
    }
}

pub open spec fn spec_forward_inverted_if(
    cond: ir::IrExpr,
    skipped: Seq<ir::IrStmt>,
    out: ir::IrStmt,
) -> bool {
    match out {
        ir::IrStmt::If { cond: c, then, elsifs, else_ } => {
            c == cond
                && then@.len() == 0
                && elsifs@.len() == 0
                && else_@ == skipped
        }
        _ => false,
    }
}

pub open spec fn spec_while_true(body: Seq<ir::IrStmt>, out: ir::IrStmt) -> bool {
    match out {
        ir::IrStmt::While { cond, body: b } => {
            spec_truthy_expr(cond) && b@ == body
        }
        _ => false,
    }
}

pub open spec fn spec_cond_while(
    cond: ir::IrExpr,
    body: Seq<ir::IrStmt>,
    out: ir::IrStmt,
) -> bool {
    match out {
        ir::IrStmt::While { cond: c, body: b } => c == cond && b@ == body,
        _ => false,
    }
}

pub open spec fn spec_dead_region_if(skipped: Seq<ir::IrStmt>, out: ir::IrStmt) -> bool {
    match out {
        ir::IrStmt::If { cond, then, elsifs, else_ } => {
            spec_false_str(cond)
                && then@.len() == 0
                && elsifs@.len() == 0
                && else_@ == skipped
        }
        _ => false,
    }
}

pub open spec fn spec_flag_guard_if(flag: Seq<char>, out: ir::IrStmt) -> bool {
    match out {
        ir::IrStmt::If { cond, then, elsifs, else_ } => {
            spec_var_expr(flag, cond)
                && then@.len() == 1
                && spec_break_stmt(then@[0])
                && elsifs@.len() == 0
                && else_@.len() == 0
        }
        _ => false,
    }
}

pub open spec fn spec_flag_tail_guard_if(
    flag: Seq<char>,
    tail: Seq<ir::IrStmt>,
    out: ir::IrStmt,
) -> bool {
    match out {
        ir::IrStmt::If { cond, then, elsifs, else_ } => {
            spec_var_expr(flag, cond)
                && then@.len() == 0
                && elsifs@.len() == 0
                && else_@ == tail
        }
        _ => false,
    }
}

// ---- fidelity pins (mirror the model's eight pins) ------------------------

// Block/Subshell/Function wrappers are transparent body containers, NOT loops.
proof fn pin_block_not_loop(var: String, body: Vec<ir::IrStmt>, cond: ir::IrExpr) {
    assert(spec_is_loop_stmt(ir::IrStmt::Block(body)) == false);
    assert(spec_is_loop_stmt(ir::IrStmt::While { cond, body }) == true);
    assert(spec_is_loop_stmt(ir::IrStmt::DoWhile { cond, body }) == true);
    assert(spec_is_loop_stmt(ir::IrStmt::For { var, iter: ir::IrExpr::Other, body }) == true);
}

// t27: backward guarded exit arm is Branch([], [Brk]) and the loop wrapper
// has the canonical truthy condition.
proof fn pin_backward_span(span: Vec<ir::IrStmt>, cond: ir::IrExpr, out: ir::IrStmt, out_loop: ir::IrStmt)
    requires
        spec_backward_guard_if(cond, out),
        spec_while_true(span@, out_loop),
{
    match out {
        ir::IrStmt::If { cond: c, then, else_, .. } => {
            assert(c == cond);
            assert(then@.len() == 0);
            assert(else_@.len() == 1 && spec_break_stmt(else_@[0]));
        }
        _ => {}
    }
    match out_loop {
        ir::IrStmt::While { body, .. } => assert(body@ == span@),
        _ => {}
    }
}

// t31: forward guarded inversion keeps the skipped region in the else arm
// with an empty taken arm.
proof fn pin_forward_inversion(
    cond: ir::IrExpr,
    skipped: Vec<ir::IrStmt>,
    out: ir::IrStmt,
)
    requires
        spec_forward_inverted_if(cond, skipped@, out),
{
    match out {
        ir::IrStmt::If { then, else_, .. } => {
            assert(then@.len() == 0);
            assert(else_@ == skipped@);
        }
        _ => {}
    }
}

// t30: nested protocol shapes: flag set is `flag = "1"`, clear is
// `flag = "0"`, the guard breaks on `flag`, and the tail guard puts the tail
// in the else arm.
proof fn pin_flag_protocol(flag: String, tail: Vec<ir::IrStmt>, set: ir::IrStmt, clr: ir::IrStmt, guard: ir::IrStmt, tailg: ir::IrStmt)
    requires
        spec_flag_set_stmt(flag@, set),
        spec_flag_clear_stmt(flag@, clr),
        spec_flag_guard_if(flag@, guard),
        spec_flag_tail_guard_if(flag@, tail@, tailg),
{
    assert(match set {
        ir::IrStmt::Assign { expr, .. } => spec_quoted_str("1"@, expr),
        _ => false,
    });
    assert(match clr {
        ir::IrStmt::Assign { expr, .. } => spec_quoted_str("0"@, expr),
        _ => false,
    });
    assert(match guard {
        ir::IrStmt::If { then, .. } => then@.len() == 1 && spec_break_stmt(then@[0]),
        _ => false,
    });
    assert(match tailg {
        ir::IrStmt::If { else_, .. } => else_@ == tail@,
        _ => false,
    });
}

// A dead-region wrapper is `If(false)` with the skipped region in the else
// arm; it is never a loop (so a forward skip adds no flag guard).
proof fn pin_forward_skip_no_flag(skipped: Vec<ir::IrStmt>, out: ir::IrStmt)
    requires
        spec_dead_region_if(skipped@, out),
{
    assert(spec_is_loop_stmt(out) == false);
    match out {
        ir::IrStmt::If { cond, then, else_, .. } => {
            assert(spec_false_str(cond));
            assert(then@.len() == 0);
            assert(else_@ == skipped@);
        }
        _ => {}
    }
}

// Body-inside-if wrapper is a conditional while with the exact body.
proof fn pin_cond_identity(cond: ir::IrExpr, body: Vec<ir::IrStmt>, out: ir::IrStmt)
    requires
        spec_cond_while(cond, body@, out),
{
    match out {
        ir::IrStmt::While { cond: c, body: b } => {
            assert(c == cond && b@ == body@);
        }
        _ => {}
    }
}

// Empty-list skip: an empty skipped region stays an empty else arm.
proof fn pin_empty_noop(out: ir::IrStmt)
    requires
        spec_dead_region_if(Seq::<ir::IrStmt>::empty(), out),
{
    match out {
        ir::IrStmt::If { else_, .. } => {
            assert(else_@ == Seq::<ir::IrStmt>::empty());
        }
        _ => {}
    }
}

// Shared tails: both the loop body and the inverted-if else arm carry the
// caller's statements unchanged.
proof fn pin_shapes_agree(body: Vec<ir::IrStmt>, cond: ir::IrExpr, out_loop: ir::IrStmt, out_if: ir::IrStmt)
    requires
        spec_cond_while(cond, body@, out_loop),
        spec_forward_inverted_if(cond, body@, out_if),
{
    match out_loop {
        ir::IrStmt::While { body: b, .. } => assert(b@ == body@),
        _ => {}
    }
    match out_if {
        ir::IrStmt::If { else_, .. } => assert(else_@ == body@),
        _ => {}
    }
}

// t30 top-level loop exit: tail guard reads the flag in its condition and
// puts the tail in the else arm.
proof fn pin_tail_guarded(flag: String, tail: Vec<ir::IrStmt>, out: ir::IrStmt)
    requires
        spec_flag_tail_guard_if(flag@, tail@, out),
{
    match out {
        ir::IrStmt::If { cond, then, else_, .. } => {
            assert(spec_var_expr(flag@, cond));
            assert(then@.len() == 0);
            assert(else_@ == tail@);
        }
        _ => {}
    }
}

// Constructors: break/truthy exact shapes and quoted/var expression shapes.
proof fn pin_constructors(func: String, args: Vec<ir::IrExpr>, e: ir::IrExpr) {
    assert(spec_break_stmt(ir::IrStmt::Expr(ir::IrExpr::Call { func, args }))
        == (func@ == "break"@ && args@.len() == 0));
    assert(spec_truthy_expr(e) ==> match e {
        ir::IrExpr::Call { func, args } => func@ == "exec"@ && args@.len() == 1,
        _ => false,
    });
}

} // verus!

#[path = "../../src/shir_passes/restructure.rs"]
mod real;

fn main() {}
