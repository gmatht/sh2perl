// PROOF OF THE REAL `collect_array_names` (array-variable census)
// sh2perl/src/transforms/text_ops.rs
//
// `collect_array_names` walks a statement list and records every variable
// that is an ARRAY somewhere in the program:
//   - `DeclareArray { var, .. }` records `var`;
//   - `Assign { targets, expr, .. }` records each target `t.var` when
//     `!t.indices.is_empty()` OR the RHS is an `Array` literal OR a
//     `setArray`/`setArrayAppend` call (the RHS marker is shared by every
//     target of the assignment);
//   - `Expr(Call { func, args })` for `setArray`, `setArrayAppend`,
//     `readarray`, `mapfile` records the first argument when it is a `Str`,
//     with leading `-` characters stripped (`trim_start_matches('-')`);
//   - the walk recurses into nested bodies: `If` (then, every elsif, else),
//     `While`/`DoWhile`/`For`/`Function`/`Subshell`/`Background`/`Block`/
//     `Try` (body), `Redirect` (inner), `ForInit` (init and body), and
//     `Case` (every clause body).
//
// The model collapses every recursive-body statement shape into
// `Stmt::Nested(body)`: the source pushes all nested bodies into `sub` and
// runs the same recursion on each, so the model's single nested constructor
// has the same semantics. The generator checks every concrete source arm.
//
// The model is a membership predicate `census(stmts, name, fuel)`: `name` is
// in the collected set exactly when some statement in the tree has a marker
// for it. Fuel bounds the structural depth; `census_monotone_fuel` shows
// that enough fuel captures the same result as one more step. The real
// `HashSet` insertion order is irrelevant to membership, so the model
// ignores order.

use vstd::prelude::*;

verus! {

/// The RHS shapes the assignment arm distinguishes.
pub enum ExprShape {
    /// `IrExpr::Array(..)`.
    Array,
    /// `IrExpr::Call { func: "setArray", .. }`.
    CallSetArray,
    /// `IrExpr::Call { func: "setArrayAppend", .. }`.
    CallSetArrayAppend,
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// Any other expression.
    Other,
}

/// One assignment target: its name and whether it has indices.
pub struct Target {
    pub var: Seq<char>,
    pub indexed: bool,
}

/// The statement shapes the census distinguishes.
pub enum Stmt {
    DeclareArray(Seq<char>),
    Assign(Seq<Target>, ExprShape),
    ExprCall(Seq<char>, Seq<ExprShape>),
    /// Any statement that recurses into one or more nested bodies (`If`,
    /// loop bodies, function/subshell/background/block/try bodies,
    /// `Redirect` inner, `ForInit` init+body, `Case` clause bodies).
    Nested(Seq<Stmt>),
    /// Any other statement (no marker and no nested body).
    Other,
}

// ── source primitives over `Seq<char>` ───────────────────────────────

pub open spec fn name_set_array() -> Seq<char> {
    seq!['s', 'e', 't', 'A', 'r', 'r', 'a', 'y']
}

pub open spec fn name_set_array_append() -> Seq<char> {
    seq!['s', 'e', 't', 'A', 'r', 'r', 'a', 'y', 'A', 'p', 'p', 'e', 'n', 'd']
}

pub open spec fn name_readarray() -> Seq<char> {
    seq!['r', 'e', 'a', 'd', 'a', 'r', 'r', 'a', 'y']
}

pub open spec fn name_mapfile() -> Seq<char> {
    seq!['m', 'a', 'p', 'f', 'i', 'l', 'e']
}

/// `s.trim_start_matches('-')`: drop every leading `-`.
pub open spec fn strip_dashes(s: Seq<char>) -> Seq<char>
    decreases s.len(),
{
    if s.len() > 0 && s[0] == '-' {
        strip_dashes(s.subrange(1, s.len() as int))
    } else {
        s
    }
}

// ── the census decision ──────────────────────────────────────────────

/// `IrExpr::Array(..)` or a `setArray` / `setArrayAppend` call RHS.
pub open spec fn is_array_rhs(e: ExprShape) -> bool {
    match e {
        ExprShape::Array => true,
        ExprShape::CallSetArray => true,
        ExprShape::CallSetArrayAppend => true,
        _ => false,
    }
}

/// A target is recorded when it is indexed or the RHS is an array marker.
pub open spec fn target_marks(t: Target, rhs: ExprShape) -> bool {
    t.indexed || is_array_rhs(rhs)
}

/// The four function names in the `Expr(Call)` arm.
pub open spec fn call_names_array(f: Seq<char>) -> bool {
    f == name_set_array() || f == name_set_array_append()
        || f == name_readarray() || f == name_mapfile()
}

/// `any target of the assignment is recorded for `name`` — the source's
/// `for t in targets { if !t.indices.is_empty() || arr_rhs { ... } }`.
pub open spec fn targets_mark(
    targets: Seq<Target>,
    rhs: ExprShape,
    name: Seq<char>,
) -> bool {
    exists|i: int|
        0 <= i < targets.len() && targets[i].var == name
            && target_marks(targets[i], rhs)
}

/// The marker check on a single statement (no recursion).
pub open spec fn stmt_has_marker(s: Stmt, name: Seq<char>) -> bool {
    match s {
        Stmt::DeclareArray(v) => v == name,
        Stmt::Assign(targets, rhs) => targets_mark(targets, rhs, name),
        Stmt::ExprCall(func, args) => call_names_array(func) && args.len() >= 1
            && (match args[0] {
                ExprShape::Str(n) => strip_dashes(n) == name,
                _ => false,
            }),
        _ => false,
    }
}

/// The nested bodies a statement contributes to the recursion.
pub open spec fn children(s: Stmt) -> Seq<Stmt> {
    match s {
        Stmt::Nested(body) => body,
        _ => Seq::empty(),
    }
}

/// Membership in the collected set: `name` has a marker in `stmts` or in a
/// nested body, bounded by `fuel`. Matches the source's per-statement
/// `match` followed by recursion into `sub`.
pub open spec fn census(stmts: Seq<Stmt>, name: Seq<char>, fuel: nat) -> bool
    decreases fuel, stmts.len(),
{
    if fuel == 0 {
        false
    } else if stmts.len() == 0 {
        false
    } else {
        stmt_has_marker(stmts[0], name)
            || census(children(stmts[0]), name, (fuel - 1) as nat)
            || census(stmts.subrange(1, stmts.len() as int), name, fuel)
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// A singleton sequence has length 1 and its element at index 0.
pub proof fn seq_len1<T>(x: T)
    ensures
        seq![x].len() == 1,
        seq![x][0] == x,
{
    assert(seq![x].len() == 1);
    assert(seq![x][0] == x);
}

/// The empty statement list records nothing, at any fuel.
pub proof fn empty_no_census(name: Seq<char>, fuel: nat)
    ensures
        !census(Seq::empty(), name, fuel),
{
    reveal_with_fuel(census, 2);
}

/// A one-statement list with no children and no marker records nothing.
pub proof fn other_stmt_no_census(name: Seq<char>, fuel: nat)
    requires
        fuel >= 1,
    ensures
        !census(seq![Stmt::Other], name, fuel),
{
    reveal_with_fuel(census, 3);
}

/// The fuel bounds the depth: the result only grows with more fuel.
pub proof fn census_monotone_fuel(
    stmts: Seq<Stmt>,
    name: Seq<char>,
    fuel: nat,
)
    ensures
        census(stmts, name, fuel) ==> census(stmts, name, (fuel + 1) as nat),
    decreases fuel, stmts.len(),
{
    reveal_with_fuel(census, 3);
    if fuel == 0 {
    } else if stmts.len() == 0 {
    } else {
        if census(stmts, name, fuel) {
            if children(stmts[0]).len() > 0 {
                census_monotone_fuel(
                    children(stmts[0]),
                    name,
                    (fuel - 1) as nat,
                );
            }
            census_monotone_fuel(
                stmts.subrange(1, stmts.len() as int),
                name,
                fuel,
            );
        }
    }
}

/// A `DeclareArray` records exactly its own variable.
pub proof fn declare_array_marks(declared: Seq<char>, name: Seq<char>, fuel: nat)
    requires
        fuel >= 1,
    ensures
        census(seq![Stmt::DeclareArray(declared)], name, fuel)
            <==> declared == name,
{
    reveal_with_fuel(census, 3);
}

/// An indexed target marks the variable even with a non-array RHS.
pub proof fn indexed_assign_marks(
    var: Seq<char>,
    name: Seq<char>,
    rhs: ExprShape,
    fuel: nat,
)
    requires
        fuel >= 1,
        var == name,
    ensures
        census(
            seq![Stmt::Assign(
                seq![Target { var, indexed: true }],
                rhs,
            )],
            name,
            fuel,
        ),
{
    reveal_with_fuel(census, 3);
    let ts = seq![Target { var, indexed: true }];
    seq_len1(Target { var, indexed: true });
    assert(target_marks(ts[0], rhs));
    assert(targets_mark(ts, rhs, name));
    assert(stmt_has_marker(Stmt::Assign(ts, rhs), name));
    assert(census(seq![Stmt::Assign(ts, rhs)], name, fuel));
}

/// An indexed target is not recorded under another variable's name.
pub proof fn indexed_assign_refuses(
    var: Seq<char>,
    name: Seq<char>,
    rhs: ExprShape,
    fuel: nat,
)
    requires
        fuel >= 1,
        var != name,
    ensures
        !census(
            seq![Stmt::Assign(
                seq![Target { var, indexed: true }],
                rhs,
            )],
            name,
            fuel,
        ),
{
    reveal_with_fuel(census, 3);
    let ts = seq![Target { var, indexed: true }];
    seq_len1(Target { var, indexed: true });
    assert(!targets_mark(ts, rhs, name));
    assert(!stmt_has_marker(Stmt::Assign(ts, rhs), name));
    assert(!census(seq![Stmt::Assign(ts, rhs)], name, fuel));
}

/// A plain scalar target with a plain RHS is not recorded.
pub proof fn plain_scalar_assign_ignored(var: Seq<char>, fuel: nat)
    requires
        fuel >= 1,
    ensures
        !census(
            seq![Stmt::Assign(
                seq![Target { var, indexed: false }],
                ExprShape::Other,
            )],
            var,
            fuel,
        ),
{
    reveal_with_fuel(census, 3);
}

/// An `Array` RHS adds every target of the assignment, even an unindexed one.
pub proof fn array_rhs_marks_all_targets(
    a: Seq<char>,
    b: Seq<char>,
    name: Seq<char>,
    fuel: nat,
)
    requires
        fuel >= 1,
    ensures
        census(
            seq![Stmt::Assign(
                seq![
                    Target { var: a, indexed: false },
                    Target { var: b, indexed: false },
                ],
                ExprShape::Array,
            )],
            name,
            fuel,
        ) <==> (name == a || name == b),
{
    reveal_with_fuel(census, 3);
}

/// A `setArray` call records its first `Str` argument with leading dashes
/// stripped, and refuses non-`Str` or missing arguments.
pub proof fn expr_call_marks_stripped(name: Seq<char>, arg: Seq<char>, fuel: nat)
    requires
        fuel >= 1,
    ensures
        census(
            seq![Stmt::ExprCall(
                name_set_array(),
                seq![ExprShape::Str(arg)],
            )],
            name,
            fuel,
        ) <==> strip_dashes(arg) == name,
        !census(
            seq![Stmt::ExprCall(name_set_array(), Seq::empty())],
            name,
            fuel,
        ),
        !census(
            seq![Stmt::ExprCall(
                name_set_array(),
                seq![ExprShape::Other],
            )],
            name,
            fuel,
        ),
{
    reveal_with_fuel(census, 3);
    reveal_with_fuel(strip_dashes, 10);
}

/// An unrelated call is ignored.
pub proof fn unrelated_call_ignored(name: Seq<char>, fuel: nat)
    requires
        fuel >= 1,
    ensures
        !census(
            seq![Stmt::ExprCall(
                seq!['e', 'c', 'h', 'o'],
                seq![ExprShape::Str(name)],
            )],
            name,
            fuel,
        ),
{
    reveal_with_fuel(census, 3);
}

/// A nested statement is searched exactly through its body at the next
/// fuel level.
pub proof fn parens_are_searched_through(
    body: Seq<Stmt>,
    name: Seq<char>,
    fuel: nat,
)
    requires
        fuel >= 1,
    ensures
        census(seq![Stmt::Nested(body)], name, fuel)
            <==> census(body, name, (fuel - 1) as nat),
{
    reveal_with_fuel(census, 4);
}

// ── pins ─────────────────────────────────────────────────────────────

pub proof fn strip_dashes_pins() {
    reveal_with_fuel(strip_dashes, 10);
    assert(strip_dashes(seq!['-', '-', 'p']) == seq!['p']);
    assert(strip_dashes(seq!['-', 'p']) == seq!['p']);
    assert(strip_dashes(seq!['p']) == seq!['p']);
    // Only LEADING dashes are stripped, as `trim_start_matches` does.
    assert(strip_dashes(seq!['-', 'a', '-', 'b']) == seq!['a', '-', 'b']);
    assert(strip_dashes(seq!['-', '-']) == Seq::empty());
    assert(strip_dashes(Seq::empty()) == Seq::empty());
}

pub proof fn marker_pins() {
    reveal_with_fuel(census, 4);
    reveal_with_fuel(strip_dashes, 10);
    // DeclareArray.
    assert(census(seq![Stmt::DeclareArray(seq!['a'])], seq!['a'], 1));
    assert(seq!['a'] != seq!['b']) by (compute);
    assert(!census(seq![Stmt::DeclareArray(seq!['a'])], seq!['b'], 1));
    // Indexed target.
    let t_idx = Target { var: seq!['a'], indexed: true };
    seq_len1(t_idx);
    assert(!target_marks(Target { var: seq!['a'], indexed: false }, ExprShape::Other));
    assert(census(
        seq![Stmt::Assign(seq![t_idx], ExprShape::Other)],
        seq!['a'],
        1,
    ));
    // Array-literal RHS adds an unindexed target.
    let t_plain = Target { var: seq!['p'], indexed: false };
    seq_len1(t_plain);
    assert(census(
        seq![Stmt::Assign(seq![t_plain], ExprShape::Array)],
        seq!['p'],
        1,
    ));
    // setArray / setArrayAppend RHS adds the target.
    assert(census(
        seq![Stmt::Assign(seq![t_plain], ExprShape::CallSetArray)],
        seq!['p'],
        1,
    ));
    assert(census(
        seq![Stmt::Assign(seq![t_plain], ExprShape::CallSetArrayAppend)],
        seq!['p'],
        1,
    ));
    // Call form, with dash stripping, for all four function names.
    assert(census(
        seq![Stmt::ExprCall(
            name_set_array(),
            seq![ExprShape::Str(seq!['p'])],
        )],
        seq!['p'],
        1,
    ));
    assert(census(
        seq![Stmt::ExprCall(
            name_set_array_append(),
            seq![ExprShape::Str(seq!['p'])],
        )],
        seq!['p'],
        1,
    ));
    assert(census(
        seq![Stmt::ExprCall(
            name_readarray(),
            seq![ExprShape::Str(seq!['p'])],
        )],
        seq!['p'],
        1,
    ));
    assert(call_names_array(name_mapfile()));
    assert(strip_dashes(seq!['-', 'p']) == seq!['p']);
    assert(stmt_has_marker(
        Stmt::ExprCall(
            name_mapfile(),
            seq![ExprShape::Str(seq!['-', 'p'])],
        ),
        seq!['p'],
    ));
    assert(census(
        seq![Stmt::ExprCall(
            name_mapfile(),
            seq![ExprShape::Str(seq!['-', 'p'])],
        )],
        seq!['p'],
        1,
    ));
    // A non-first argument does not count.
    assert(!census(
        seq![Stmt::ExprCall(
            name_set_array(),
            seq![ExprShape::Other, ExprShape::Str(seq!['p'])],
        )],
        seq!['p'],
        1,
    ));
    // Plain scalar assign and unrelated call do not count.
    assert(!census(
        seq![Stmt::Assign(
            seq![Target { var: seq!['x'], indexed: false }],
            ExprShape::Other,
        )],
        seq!['x'],
        1,
    ));
    assert(!census(
        seq![Stmt::ExprCall(
            seq!['p', 'r', 'i', 'n', 't', 'f'],
            seq![ExprShape::Str(seq!['x'])],
        )],
        seq!['x'],
        1,
    ));
}

pub proof fn recursion_pins() {
    reveal_with_fuel(census, 6);
    // A marker one level down is found with fuel 2 and missed with fuel 1.
    assert(census(
        seq![Stmt::Nested(seq![Stmt::DeclareArray(seq!['a'])])],
        seq!['a'],
        2,
    ));
    assert(!census(
        seq![Stmt::Nested(seq![Stmt::DeclareArray(seq!['a'])])],
        seq!['a'],
        1,
    ));
    // Two nesting levels need fuel 3.
    assert(census(
        seq![Stmt::Nested(seq![Stmt::Nested(seq![Stmt::DeclareArray(seq!['a'])])])],
        seq!['a'],
        3,
    ));
    assert(!census(
        seq![Stmt::Nested(seq![Stmt::Nested(seq![Stmt::DeclareArray(seq!['a'])])])],
        seq!['a'],
        2,
    ));
    // A sibling statement after the nested body reaches the top level
    // (sibling's own marker is found at fuel 1).
    assert(census(
        seq![Stmt::DeclareArray(seq!['b']), Stmt::DeclareArray(seq!['a'])],
        seq!['a'],
        1,
    ));
}

fn main() {}

} // verus!
