// PROOF OF THE REAL `streaming_line_count` AND `loop_var_read`
// sh2perl/src/transforms/text_ops.rs
//
// `streaming_line_count(source, guard) -> Option<IrStmt>` builds the
// O(1)-memory line counter block:
//
//   - first refuse unless `offered("ForEachLine")` (a target without that
//     node keeps the original command);
//   - take one fresh id `k = next_seq()`, name the counter `__lc{k}` and the
//     loop variable `__l{k}`;
//   - the increment statement assigns `cnt = cnt + 1` (plain scalar target:
//     no sigil, no indices; `BinOp { Var(cnt), Add, Int(1) }`);
//   - the loop body is ONE statement:
//       guard None       -> the bare increment;
//       guard Some(pat)  -> `If StringContains { text: loop_var_read(lv),
//                          pattern: pat } then [increment]` with no elsifs and
//                          an empty else;
//   - the returned `Block` is exactly three statements:
//       1. `Assign cnt = Int(0)` (plain scalar target, no sigil/indices),
//       2. `Ext(ForEachLine { source, var: __l{k}, limit: None, body })`,
//       3. `Output { value: Call getVar(Str(__lc{k})), newline: true,
//          target: None }`.
//
// `loop_var_read(lv) -> IrExpr` is simply `IrExpr::Var(lv, None)`: a plain
// variable read with no scope.
//
// The model names the two generated variables `VarId::Count(k)` and
// `VarId::Loop(k)` (the single fresh id `k` stands for both formatted
// strings `__lc{k}` / `__l{k}`, the same convention as
// `try_lower_find_wc_spec.rs`). The guard pattern is a `Seq<char>` literal
// text; the counter increment is the exact `AddOne` shape built by the
// source. NOT MODELLED: the `next_seq` thread-local counter itself, the
// `offered` manifest lookup, string formatting, and runtime execution.

use vstd::prelude::*;

verus! {

/// The two variables allocated from one fresh id `k`.
pub enum VarId {
    /// `__lc{k}` — the counter.
    Count(nat),
    /// `__l{k}` — the ForEachLine loop variable.
    Loop(nat),
}

/// The expression shapes the construction distinguishes.
pub enum Expr {
    /// `IrExpr::Str(..)` — also the `getVar` argument name.
    Str(Seq<char>),
    /// `IrExpr::Int(..)`.
    Int(int),
    /// A plain variable read: `IrExpr::Var(name, None)` as built by
    /// `loop_var_read`.
    Var(VarId),
    /// `BinOp { lhs: Var(cnt), op: Add, rhs: Int(1) }`.
    AddOne(VarId),
    /// `Ext(StringContains { text: loop_var_read(lv), pattern: pat })`.
    StringContainsVar(VarId, Seq<char>),
    /// `Call { func: "getVar", args: [Str(cnt_name)] }`.
    GetVar(VarId),
}

/// The statement shapes the construction emits.
pub enum Stmt {
    /// `Assign { targets: [AssignTarget { var, sigil: None, indices: [] }],
    ///           expr, asm: None }`.
    AssignVar(VarId, Expr),
    /// `Ext(ForEachLine { source, var, limit, body })`.
    ExtForEachLine(Seq<char>, VarId, Option<int>, Seq<Stmt>),
    /// `Output { value, newline, target: None }`.
    Output(Expr, bool),
    /// `If { cond, then, elsifs: [], else_: [] }` (the `nat`s are the
    /// lengths of `elsifs` and `else_`).
    If(Expr, Seq<Stmt>, nat, nat),
}

// ── the source primitives ────────────────────────────────────────────

/// `loop_var_read(lv)` returns a plain unscoped variable read.
pub open spec fn loop_var_read_spec(lv: VarId) -> Expr {
    Expr::Var(lv)
}

/// The single increment statement `cnt = cnt + 1`.
pub open spec fn incr_stmt(cnt: VarId) -> Stmt {
    Stmt::AssignVar(cnt, Expr::AddOne(cnt))
}

/// The loop body: a guarded `If` or the bare increment.
pub open spec fn guard_body(
    cnt: VarId,
    lv: VarId,
    guard: Option<Seq<char>>,
) -> Seq<Stmt> {
    match guard {
        Some(pat) => seq![Stmt::If(
            Expr::StringContainsVar(lv, pat),
            seq![incr_stmt(cnt)],
            0,
            0,
        )],
        None => seq![incr_stmt(cnt)],
    }
}

/// The `streaming_line_count` decision: `None` when ForEachLine is not
/// offered; otherwise exactly the three-statement block for the fresh id
/// `k`, the source and the guard.
pub open spec fn streaming_line_count_spec(
    offered_foreach: bool,
    k: nat,
    source: Seq<char>,
    guard: Option<Seq<char>>,
) -> Option<Seq<Stmt>> {
    if !offered_foreach {
        None
    } else {
        let cnt = VarId::Count(k);
        let lv = VarId::Loop(k);
        Some(seq![
            Stmt::AssignVar(cnt, Expr::Int(0)),
            Stmt::ExtForEachLine(
                source,
                lv,
                None,
                guard_body(cnt, lv, guard),
            ),
            Stmt::Output(Expr::GetVar(cnt), true),
        ])
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// The result is accepted exactly when ForEachLine is offered.
pub proof fn accepted_iff_offered(
    offered_foreach: bool,
    k: nat,
    source: Seq<char>,
    guard: Option<Seq<char>>,
) {
    assert(streaming_line_count_spec(offered_foreach, k, source, guard).is_some()
        <==> offered_foreach);
}

/// An accepted call emits exactly the three-statement block, in order.
pub proof fn accepted_block_shape(
    k: nat,
    source: Seq<char>,
    guard: Option<Seq<char>>,
) {
    match streaming_line_count_spec(true, k, source, guard) {
        Some(b) => {
            assert(b.len() == 3);
            assert(b[0] == Stmt::AssignVar(VarId::Count(k), Expr::Int(0)));
            assert(b[1] == Stmt::ExtForEachLine(
                source,
                VarId::Loop(k),
                None,
                guard_body(VarId::Count(k), VarId::Loop(k), guard),
            ));
            assert(b[2] == Stmt::Output(Expr::GetVar(VarId::Count(k)), true));
        }
        None => {
            assert(false);
        }
    }
}

/// The guard chooses the loop body: `None` -> one bare increment;
/// `Some(pat)` -> one `If` on `StringContains(loop_var_read(lv), pat)`
/// whose `then` is the increment and whose `elsifs`/`else` are empty.
pub proof fn guard_decides_body(
    k: nat,
    source: Seq<char>,
    guard: Option<Seq<char>>,
) {
    let cnt = VarId::Count(k);
    let lv = VarId::Loop(k);
    match guard {
        None => {
            let body = guard_body(cnt, lv, None);
            assert(body == seq![Stmt::AssignVar(cnt, Expr::AddOne(cnt))]);
            assert(body.len() == 1);
            assert(body[0] == Stmt::AssignVar(cnt, Expr::AddOne(cnt)));
        }
        Some(pat) => {
            let body = guard_body(cnt, lv, Some(pat));
            assert(body == seq![Stmt::If(
                Expr::StringContainsVar(lv, pat),
                seq![Stmt::AssignVar(cnt, Expr::AddOne(cnt))],
                0,
                0,
            )]);
            assert(body.len() == 1);
            match body[0] {
                Stmt::If(cond, then, elsifs_len, else_len) => {
                    assert(cond == Expr::StringContainsVar(lv, pat));
                    assert(then == seq![Stmt::AssignVar(cnt, Expr::AddOne(cnt))]);
                    assert(elsifs_len == 0);
                    assert(else_len == 0);
                }
                _ => {
                    assert(false);
                }
            }
        }
    }
}

/// `loop_var_read` is a plain variable read with no scope.
pub proof fn loop_var_read_is_plain_var(lv: VarId) {
    assert(loop_var_read_spec(lv) == Expr::Var(lv));
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let src = seq!['f'];

    // `wc -l < f`: unguarded count over source `f`, fresh id 0.
    assert(streaming_line_count_spec(true, 0, src, None)
        == Some(seq![
            Stmt::AssignVar(VarId::Count(0), Expr::Int(0)),
            Stmt::ExtForEachLine(
                src,
                VarId::Loop(0),
                None,
                seq![Stmt::AssignVar(
                    VarId::Count(0),
                    Expr::AddOne(VarId::Count(0)),
                )],
            ),
            Stmt::Output(Expr::GetVar(VarId::Count(0)), true),
        ]));

    // `grep ab f | wc -l`: guarded count, fresh id 7, pattern `ab`.
    let pat = seq!['a', 'b'];
    assert(streaming_line_count_spec(true, 7, src, Some(pat))
        == Some(seq![
            Stmt::AssignVar(VarId::Count(7), Expr::Int(0)),
            Stmt::ExtForEachLine(
                src,
                VarId::Loop(7),
                None,
                seq![Stmt::If(
                    Expr::StringContainsVar(VarId::Loop(7), pat),
                    seq![Stmt::AssignVar(
                        VarId::Count(7),
                        Expr::AddOne(VarId::Count(7)),
                    )],
                    0,
                    0,
                )],
            ),
            Stmt::Output(Expr::GetVar(VarId::Count(7)), true),
        ]));

    // The guard pattern is forwarded verbatim, including an empty pattern.
    let empty = Seq::<char>::empty();
    assert(guard_body(
        VarId::Count(3),
        VarId::Loop(3),
        Some(empty),
    )[0] == Stmt::If(
        Expr::StringContainsVar(VarId::Loop(3), empty),
        seq![Stmt::AssignVar(VarId::Count(3), Expr::AddOne(VarId::Count(3)))],
        0,
        0,
    ));

    // `loop_var_read` pin: a plain Var with no scope.
    assert(loop_var_read_spec(VarId::Loop(0)) == Expr::Var(VarId::Loop(0)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let src = seq!['f'];
    let pat = seq!['a', 'b'];

    // ForEachLine not offered refuses both guard shapes.
    assert(streaming_line_count_spec(false, 0, src, None).is_none());
    assert(streaming_line_count_spec(false, 0, src, Some(pat)).is_none());
}

fn main() {}
}
