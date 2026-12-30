// PROOF OF THE REAL SUBSHELL SCOPE ISOLATION NORMALISATION
// sh2perl/src/transforms/text_ops.rs::lower_stmt (top block)
//
// At the top of `lower_stmt`, a statement-level `Subshell(body)` is
// normalised so that scalar writes inside the subshell do not leak out.
// In source order:
//
//   1. only when `emit` is true and the statement is `IrStmt::Subshell(body)`;
//   2. `written` is the list `collect_scalar_writes(body, &mut written)`
//      records; `supported` is exactly that call's verdict AND that no
//      recorded name starts with `"__"`;
//   3. when `supported`:
//        - the names are sorted and deduplicated (`sort`, `dedup`);
//        - one fresh counter `k = next_seq()` is taken;
//        - for every unique name `u[i]`, in order, a save assignment
//          `__sv{k}_{i} = Var(u[i])` is emitted;
//        - then the body statements are appended verbatim;
//        - then, for every unique name `u[i]` in the same order, a restore
//          assignment `u[i] = Var(__sv{k}_{i})` is emitted;
//        - the statement becomes `IrStmt::Block(out_stmts)`;
//        - `next_seq()` is called a second time (the block consumed two
//          counter values: the temp id and a trailing "one more");
//        - the function returns (nothing else runs on this statement);
//   4. when not supported (emit false, other statement shape, collect refused,
//      or any recorded name starts with `"__"`), the statement is unchanged
//      and no counter value is consumed.
//
// The model abstracts: the body as a sequence of opaque statement tokens, the
// `collect_scalar_writes` verdict as an input boolean plus the recorded name
// list, and the sorted/deduplicated result as a sequence `u` satisfying
// `norm_ok(written, u)` (same elements both ways, sorted non-decreasing,
// duplicate-free). The temp-name string is `"__sv" + decimal(k) + "_" +
// decimal(i)`, matching the source `format!("__sv{}_{}", k, i)`.
//
// NOT MODELLED: `IrStmt`/`IrExpr` beyond the subshell/body abstraction,
// `collect_scalar_writes` itself (proved in collect_scalar_writes_spec.rs),
// string clones/allocation, and runtime execution.

use vstd::prelude::*;

verus! {

/// Does `v` begin with two underscores (the reserved temp/helper prefix)?
pub open spec fn starts_double_underscore(v: Seq<char>) -> bool {
    v.len() >= 2 && v[0] == '_' && v[1] == '_'
}

/// `written[i..]` contains a name starting with `"__"`.
pub open spec fn any_reserved_from(w: Seq<Seq<char>>, i: int) -> bool
    decreases w.len() - i,
{
    if i >= w.len() {
        false
    } else {
        starts_double_underscore(w[i]) || any_reserved_from(w, i + 1)
    }
}

/// `written.iter().any(|v| v.starts_with("__"))`.
pub open spec fn any_reserved(w: Seq<Seq<char>>) -> bool {
    any_reserved_from(w, 0)
}

/// The statement shape at the isolation block.
pub enum Shape {
    /// `IrStmt::Subshell(body)`; body statements are opaque integer tokens.
    Subshell(Seq<int>),
    /// Any other statement (or no subshell at all).
    Other,
}

/// One statement of the emitted `IrStmt::Block`.
pub enum Emitted {
    /// `Assign { targets: [__sv{k}_{i}], expr: Var(u[i]) }`.
    Save(Seq<char>, Seq<char>),
    /// A body statement copied verbatim.
    Body(int),
    /// `Assign { targets: [u[i]], expr: Var(__sv{k}_{i}) }`.
    Restore(Seq<char>, Seq<char>),
}

/// Outcome of the isolation block: the statement is left unchanged, or it is
/// replaced by a `Block` whose statements are given in order.
pub enum Result {
    Unchanged,
    Replaced(Seq<Emitted>),
}

// ── temp-name string model ───────────────────────────────────────────

/// One decimal digit character `0..9`.
pub open spec fn digit(d: nat) -> char {
    if d == 0 {
        '0'
    } else if d == 1 {
        '1'
    } else if d == 2 {
        '2'
    } else if d == 3 {
        '3'
    } else if d == 4 {
        '4'
    } else if d == 5 {
        '5'
    } else if d == 6 {
        '6'
    } else if d == 7 {
        '7'
    } else if d == 8 {
        '8'
    } else {
        '9'
    }
}

/// Decimal spelling of a natural number, most significant digit first.
pub open spec fn decimal_rec(n: nat) -> Seq<char>
    decreases n,
{
    if n < 10 {
        seq![digit(n)]
    } else {
        decimal_rec(n / 10).push(digit(n % 10))
    }
}

/// `format!("__sv{}_{}", k, i)`.
pub open spec fn temp_name(k: nat, i: nat) -> Seq<char> {
    let rest = decimal_rec(k).add(seq!['_']).add(decimal_rec(i));
    Seq::new(4 + rest.len(), |idx: int|
        if idx == 0 {
            '_'
        } else if idx == 1 {
            '_'
        } else if idx == 2 {
            's'
        } else if idx == 3 {
            'v'
        } else {
            rest[idx - 4]
        })
}

// ── source decision ──────────────────────────────────────────────────

/// `emit && matches!(stmt, Subshell) && collect_ok && !any_reserved(written)`.
pub open spec fn supported(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
) -> bool {
    emit && is_subshell(shape) && collect_ok && !any_reserved(written)
}

pub open spec fn is_subshell(shape: Shape) -> bool {
    match shape {
        Shape::Subshell(_) => true,
        Shape::Other => false,
    }
}

/// Body tokens of a supported shape (`Other` has none).
pub open spec fn body_of(shape: Shape) -> Seq<int> {
    match shape {
        Shape::Subshell(b) => b,
        Shape::Other => Seq::empty(),
    }
}

/// How many `next_seq()` calls the block makes: two when supported, none
/// otherwise.
pub open spec fn next_seq_calls(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
) -> nat {
    if supported(emit, shape, collect_ok, written) {
        2
    } else {
        0
    }
}

// ── emitted block model ──────────────────────────────────────────────

/// Emitted block length: `|u|` saves + `|body|` body statements + `|u|`
/// restores.
pub open spec fn out_len(u: Seq<Seq<char>>, body: Seq<int>) -> nat {
    2 * u.len() + body.len()
}

/// The statement at index `idx` of the emitted block.
pub open spec fn emitted_at(
    u: Seq<Seq<char>>,
    body: Seq<int>,
    k: nat,
    idx: int,
) -> Emitted {
    if idx < u.len() {
        Emitted::Save(temp_name(k, idx as nat), u[idx])
    } else if idx < u.len() + body.len() {
        Emitted::Body(body[idx - u.len()])
    } else {
        let j = idx - (u.len() + body.len());
        Emitted::Restore(u[j], temp_name(k, j as nat))
    }
}

/// The emitted `IrStmt::Block` statement list, in source order.
pub open spec fn out_stmts(
    u: Seq<Seq<char>>,
    body: Seq<int>,
    k: nat,
) -> Seq<Emitted> {
    Seq::new(out_len(u, body), |idx: int| emitted_at(u, body, k, idx))
}

/// The isolation block decision. `u` is the sorted, deduplicated `written`
/// (constrained by `norm_ok` when the block is supported).
pub open spec fn isolation_result(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    k: nat,
    u: Seq<Seq<char>>,
) -> Result {
    if supported(emit, shape, collect_ok, written) {
        Result::Replaced(out_stmts(u, body_of(shape), k))
    } else {
        Result::Unchanged
    }
}

// ── sorted/deduplicated normalisation contract ───────────────────────

/// Lexicographic `<=` on character sequences (Rust `String` ordering).
pub open spec fn str_le(a: Seq<char>, b: Seq<char>) -> bool
    decreases a.len() + b.len(),
{
    if a.len() == 0 {
        true
    } else if b.len() == 0 {
        false
    } else if a[0] < b[0] {
        true
    } else if a[0] > b[0] {
        false
    } else {
        str_le(
            a.subrange(1, a.len() as int),
            b.subrange(1, b.len() as int),
        )
    }
}

/// Every element of `w` is in `u`.
pub open spec fn all_in(w: Seq<Seq<char>>, u: Seq<Seq<char>>) -> bool {
    forall|i: int| 0 <= i < w.len() ==> #[trigger] u.contains(w[i])
}

/// Every element of `u` is in `w`.
pub open spec fn all_in_rev(w: Seq<Seq<char>>, u: Seq<Seq<char>>) -> bool {
    forall|i: int| 0 <= i < u.len() ==> #[trigger] w.contains(u[i])
}

/// `u` has no duplicate entries.
pub open spec fn no_dups(u: Seq<Seq<char>>) -> bool {
    forall|i: int, j: int| 0 <= i < j < u.len() ==> #[trigger] u[i] != #[trigger] u[j]
}

/// `u` is sorted non-decreasing by `str_le`.
pub open spec fn sorted_nondec(u: Seq<Seq<char>>) -> bool {
    forall|i: int, j: int| 0 <= i < j < u.len() ==> #[trigger] str_le(u[i], u[j])
}

/// `u` is a valid result of `written.sort(); written.dedup();`:
/// same elements (permutation), sorted, duplicate-free.
pub open spec fn norm_ok(w: Seq<Seq<char>>, u: Seq<Seq<char>>) -> bool {
    all_in(w, u) && all_in_rev(w, u) && no_dups(u) && sorted_nondec(u)
}

// ── general laws: decision ───────────────────────────────────────────

/// Acceptance is exactly the four source conjuncts.
pub proof fn supported_iff(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
) {
    assert(supported(emit, shape, collect_ok, written)
        <==> (emit && is_subshell(shape) && collect_ok && !any_reserved(written)));
}

/// A supported block is replaced by the save/body/restore sequence.
pub proof fn accepted_result_is_block(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    k: nat,
    u: Seq<Seq<char>>,
)
    requires
        supported(emit, shape, collect_ok, written),
    ensures
        isolation_result(emit, shape, collect_ok, written, k, u)
            == Result::Replaced(out_stmts(u, body_of(shape), k)),
        out_stmts(u, body_of(shape), k).len()
            == 2 * u.len() + body_of(shape).len(),
{
}

/// An unsupported block leaves the statement unchanged and consumes no
/// counter value.
pub proof fn unsupported_unchanged(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    k: nat,
    u: Seq<Seq<char>>,
)
    requires
        !supported(emit, shape, collect_ok, written),
    ensures
        isolation_result(emit, shape, collect_ok, written, k, u)
            == Result::Unchanged,
        next_seq_calls(emit, shape, collect_ok, written) == 0,
{
}

/// A supported block consumes two counter values (the temp id and the
/// trailing `next_seq()`).
pub proof fn accepted_consumes_two_seq(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
)
    requires
        supported(emit, shape, collect_ok, written),
    ensures
        next_seq_calls(emit, shape, collect_ok, written) == 2,
{
}

// ── general laws: emitted block indices ──────────────────────────────

/// Save prefix: index `i < |u|` is `Save(__sv{k}_{i}, u[i])`.
pub proof fn accepted_save_index(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    k: nat,
    u: Seq<Seq<char>>,
    i: int,
)
    requires
        supported(emit, shape, collect_ok, written),
        0 <= i < u.len(),
    ensures
        out_stmts(u, body_of(shape), k)[i]
            == Emitted::Save(temp_name(k, i as nat), u[i]),
{
}

/// Body middle: index `|u| + j` is `Body(body[j])`, verbatim.
pub proof fn accepted_body_index(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    k: nat,
    u: Seq<Seq<char>>,
    j: int,
)
    requires
        supported(emit, shape, collect_ok, written),
        0 <= j < body_of(shape).len(),
    ensures
        out_stmts(u, body_of(shape), k)[u.len() + j]
            == Emitted::Body(body_of(shape)[j]),
{
}

/// Restore suffix: index `|u| + |body| + j` is
/// `Restore(u[j], __sv{k}_{j})`.
pub proof fn accepted_restore_index(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    k: nat,
    u: Seq<Seq<char>>,
    j: int,
)
    requires
        supported(emit, shape, collect_ok, written),
        0 <= j < u.len(),
    ensures
        out_stmts(u, body_of(shape), k)[u.len() + body_of(shape).len() + j]
            == Emitted::Restore(u[j], temp_name(k, j as nat)),
{
}

// ── general laws: temp names are reserved ────────────────────────────

/// Every temp name starts with two underscores.
pub proof fn temp_name_reserved(k: nat, i: nat)
    ensures
        starts_double_underscore(temp_name(k, i)),
{
    let rest = decimal_rec(k).add(seq!['_']).add(decimal_rec(i));
    let name = temp_name(k, i);
    assert(name.len() == 4 + rest.len());
    assert(name[0] == '_');
    assert(name[1] == '_');
}

/// A reserved name at `idx` makes the scan from any earlier index true.
pub proof fn reserved_at_implies_any_from(
    w: Seq<Seq<char>>,
    idx: int,
    i: int,
)
    requires
        0 <= i <= idx < w.len(),
        starts_double_underscore(w[idx]),
    ensures
        any_reserved_from(w, i),
    decreases idx - i,
{
    if i == idx {
        assert(any_reserved_from(w, i));
    } else {
        reserved_at_implies_any_from(w, idx, i + 1);
        assert(any_reserved_from(w, i + 1));
        assert(any_reserved_from(w, i));
    }
}

/// A reserved name found in `w` makes `any_reserved(w)` true.
pub proof fn reserved_in_written_implies_any(
    w: Seq<Seq<char>>,
    idx: int,
)
    requires
        0 <= idx < w.len(),
        starts_double_underscore(w[idx]),
    ensures
        any_reserved(w),
{
    reserved_at_implies_any_from(w, idx, 0);
    assert(any_reserved_from(w, 0));
}

/// A supported block never uses a user variable as a temp name: every
/// element of a valid normalized `u` is a written name (so not reserved),
/// while every temp is reserved.
pub proof fn temps_never_collide_with_user_names(
    emit: bool,
    shape: Shape,
    collect_ok: bool,
    written: Seq<Seq<char>>,
    u: Seq<Seq<char>>,
    i: int,
    j: int,
    k: nat,
)
    requires
        supported(emit, shape, collect_ok, written),
        norm_ok(written, u),
        0 <= i < u.len(),
        0 <= j < u.len(),
    ensures
        temp_name(k, i as nat) != u[j],
{
    // `u[j]` is in `written`; if it started with "__", the block would
    // have refused.
    let idx = choose|idx: int|
        0 <= idx < written.len() && written[idx] == u[j];
    assert(written.contains(u[j]));
    if starts_double_underscore(u[j]) {
        reserved_in_written_implies_any(written, idx);
        assert(false);
    }
    temp_name_reserved(k, i as nat);
    assert(starts_double_underscore(temp_name(k, i as nat)));
    assert(temp_name(k, i as nat) != u[j]);
}

// ── pins: temp names ─────────────────────────────────────────────────

pub proof fn pins_temp_name() {
    reveal_with_fuel(decimal_rec, 4);
    assert(decimal_rec(0) == seq!['0']);
    assert(decimal_rec(3) == seq!['3']);
    assert(12nat / 10nat == 1nat);
    assert(12nat % 10nat == 2nat);
    assert(decimal_rec(1) == seq!['1']);
    assert(digit(2) == '2');
    assert(decimal_rec(12) == seq!['1', '2']);
    let n30 = temp_name(3, 0);
    assert(n30.len() == 7);
    assert(n30[0] == '_');
    assert(n30[1] == '_');
    assert(n30[2] == 's');
    assert(n30[3] == 'v');
    assert(n30[4] == '3');
    assert(n30[5] == '_');
    assert(n30[6] == '0');
    assert(n30 == seq!['_', '_', 's', 'v', '3', '_', '0']);
    let n123 = temp_name(12, 3);
    assert(n123.len() == 8);
    assert(n123[0] == '_');
    assert(n123[1] == '_');
    assert(n123[2] == 's');
    assert(n123[3] == 'v');
    assert(n123[4] == '1');
    assert(n123[5] == '2');
    assert(n123[6] == '_');
    assert(n123[7] == '3');
    assert(n123 == seq!['_', '_', 's', 'v', '1', '2', '_', '3']);
}

// ── pins: normalisation contract ─────────────────────────────────────

/// `["b", "a", "b"]` sorts and deduplicates to `["a", "b"]`.
pub proof fn pin_norm_ab()
    ensures
        norm_ok(
            seq![seq!['b'], seq!['a'], seq!['b']],
            seq![seq!['a'], seq!['b']],
        ),
{
    assert(all_in(
        seq![seq!['b'], seq!['a'], seq!['b']],
        seq![seq!['a'], seq!['b']],
    ));
    assert(all_in_rev(
        seq![seq!['b'], seq!['a'], seq!['b']],
        seq![seq!['a'], seq!['b']],
    ));
    let u = seq![seq!['a'], seq!['b']];
    assert forall|i: int, j: int| 0 <= i < j < u.len() implies u[i] != u[j] by {
        assert(u.len() == 2);
        assert(u[0] == seq!['a']);
        assert(u[1] == seq!['b']);
        assert(i == 0 && j == 1);
        assert(u[i] == seq!['a']);
        assert(u[j] == seq!['b']);
        assert(seq!['a'] != seq!['b']) by (compute);
        assert(u[i] != u[j]);
    }
    assert(no_dups(u));
    assert(str_le(seq!['a'], seq!['b']));
    assert(sorted_nondec(u));
}

/// The empty written list normalizes to the empty list.
pub proof fn pin_norm_empty()
    ensures
        norm_ok(Seq::<Seq<char>>::empty(), Seq::<Seq<char>>::empty()),
{
    assert(all_in(Seq::<Seq<char>>::empty(), Seq::<Seq<char>>::empty()));
    assert(all_in_rev(Seq::<Seq<char>>::empty(), Seq::<Seq<char>>::empty()));
    assert(no_dups(Seq::<Seq<char>>::empty()));
    assert(sorted_nondec(Seq::<Seq<char>>::empty()));
}

/// A already-sorted unique list is its own normalization.
pub proof fn pin_norm_identity()
    ensures
        norm_ok(
            seq![seq!['a'], seq!['b'], seq!['c']],
            seq![seq!['a'], seq!['b'], seq!['c']],
        ),
{
    assert(all_in(
        seq![seq!['a'], seq!['b'], seq!['c']],
        seq![seq!['a'], seq!['b'], seq!['c']],
    ));
    assert(all_in_rev(
        seq![seq!['a'], seq!['b'], seq!['c']],
        seq![seq!['a'], seq!['b'], seq!['c']],
    ));
    let u = seq![seq!['a'], seq!['b'], seq!['c']];
    assert forall|i: int, j: int| 0 <= i < j < u.len() implies u[i] != u[j] by {
        assert(u.len() == 3);
        assert(u[0] == seq!['a']);
        assert(u[1] == seq!['b']);
        assert(u[2] == seq!['c']);
        assert(seq!['a'] != seq!['b']) by (compute);
        assert(seq!['a'] != seq!['c']) by (compute);
        assert(seq!['b'] != seq!['c']) by (compute);
        assert(u[i] != u[j]);
    }
    assert(no_dups(u));
    assert(str_le(seq!['a'], seq!['b']));
    assert(str_le(seq!['a'], seq!['c']));
    assert(str_le(seq!['b'], seq!['c']));
    assert(sorted_nondec(seq![seq!['a'], seq!['b'], seq!['c']]));
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn pin_accepted_shape() {
    reveal_with_fuel(any_reserved_from, 8);
    let written = seq![seq!['b'], seq!['a'], seq!['b']];
    let u = seq![seq!['a'], seq!['b']];
    let body = seq![10, 11];
    let shape = Shape::Subshell(body);

    assert(supported(true, shape, true, written));
    assert(next_seq_calls(true, shape, true, written) == 2);
    assert(isolation_result(true, shape, true, written, 3, u)
        == Result::Replaced(out_stmts(u, body, 3)));

    let out = out_stmts(u, body, 3);
    assert(out.len() == 6);
    assert(out[0] == Emitted::Save(temp_name(3, 0), seq!['a']));
    assert(out[1] == Emitted::Save(temp_name(3, 1), seq!['b']));
    assert(out[2] == Emitted::Body(10));
    assert(out[3] == Emitted::Body(11));
    assert(out[4] == Emitted::Restore(seq!['a'], temp_name(3, 0)));
    assert(out[5] == Emitted::Restore(seq!['b'], temp_name(3, 1)));
}

/// Empty written list: no saves/restores, only the body, still a Block.
pub proof fn pin_empty_written() {
    let shape = Shape::Subshell(seq![7]);
    assert(supported(true, shape, true, Seq::<Seq<char>>::empty()));
    let out = out_stmts(Seq::<Seq<char>>::empty(), seq![7], 0);
    assert(out.len() == 1);
    assert(out[0] == Emitted::Body(7));
    assert(isolation_result(
        true,
        shape,
        true,
        Seq::<Seq<char>>::empty(),
        0,
        Seq::<Seq<char>>::empty(),
    ) == Result::Replaced(out));
}

/// Empty body: saves then restores, no body statements.
pub proof fn pin_empty_body() {
    let u = seq![seq!['x']];
    let out = out_stmts(u, Seq::<int>::empty(), 4);
    assert(out.len() == 2);
    assert(out[0] == Emitted::Save(temp_name(4, 0), seq!['x']));
    assert(out[1] == Emitted::Restore(seq!['x'], temp_name(4, 0)));
}

/// A single underscore or a non-prefix `__` later in the name is not the
/// reserved prefix and does not refuse.
pub proof fn pin_non_reserved_names() {
    reveal_with_fuel(any_reserved_from, 8);
    assert(!starts_double_underscore(seq!['_']));
    assert(!starts_double_underscore(seq!['x', '_', '_']));
    assert(!starts_double_underscore(Seq::<char>::empty()));
    assert(!any_reserved(seq![seq!['_'], seq!['a', '_', '_']]));
    let shape = Shape::Subshell(seq![1]);
    assert(supported(
        true,
        shape,
        true,
        seq![seq!['_'], seq!['a', '_', '_']],
    ));
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn pin_refused_reserved() {
    reveal_with_fuel(any_reserved_from, 8);
    let written = seq![seq!['x'], seq!['_', '_', 'y']];
    let shape = Shape::Subshell(seq![1]);
    assert(starts_double_underscore(seq!['_', '_', 'y']));
    assert(any_reserved(written));
    assert(!supported(true, shape, true, written));
    assert(next_seq_calls(true, shape, true, written) == 0);
    assert(isolation_result(true, shape, true, written, 0, Seq::empty())
        == Result::Unchanged);
}

pub proof fn pin_refused_collect() {
    let written = seq![seq!['x']];
    let shape = Shape::Subshell(seq![1]);
    assert(!supported(true, shape, false, written));
    assert(next_seq_calls(true, shape, false, written) == 0);
    assert(isolation_result(true, shape, false, written, 0, written)
        == Result::Unchanged);
}

pub proof fn pin_refused_no_emit() {
    let written = seq![seq!['x']];
    let shape = Shape::Subshell(seq![1]);
    assert(!supported(false, shape, true, written));
    assert(isolation_result(false, shape, true, written, 0, written)
        == Result::Unchanged);
}

pub proof fn pin_refused_other_shape() {
    let written = seq![seq!['x']];
    assert(!is_subshell(Shape::Other));
    assert(!supported(true, Shape::Other, true, written));
    assert(isolation_result(true, Shape::Other, true, written, 0, written)
        == Result::Unchanged);
}

pub proof fn pins_refused() {
    pin_refused_reserved();
    pin_refused_collect();
    pin_refused_no_emit();
    pin_refused_other_shape();
}

pub proof fn pins_accepted() {
    reveal_with_fuel(any_reserved_from, 8);
    pin_accepted_shape();
    pin_empty_written();
    pin_empty_body();
    pin_non_reserved_names();
    pin_norm_ab();
    pin_norm_empty();
    pin_norm_identity();
    pins_temp_name();
    // Use the general collision law on a concrete instance.
    temps_never_collide_with_user_names(
        true,
        Shape::Subshell(seq![1]),
        true,
        seq![seq!['b'], seq!['a'], seq!['b']],
        seq![seq!['a'], seq!['b']],
        0,
        1,
        3,
    );
}

fn main() {}

} // verus!
