// PROOF OF THE REAL `reset_seq` AND `next_seq` (THE LIFT COUNTER)
// sh2perl/src/transforms/text_ops.rs
//
// `reset_seq()` sets the thread-local `LIFT_COUNT` to 0.
//
// `next_seq()` reads the current value n, stores n + 1, and returns n. So a
// sequence of m calls from state n returns n, n + 1, ..., n + m - 1; every
// returned value is distinct, and the state after a call is exactly the
// returned value plus one.
//
// The fresh-name uses built from one `next_seq()` call:
//   - `streaming_line_count`: counter `__lc{k}` and loop variable `__l{k}`;
//   - `walk_dir_count`:       counter `__lc{k}` and loop variable `__l{k}`;
//   - `lower_stmt` subshell isolation: scratch `__sv{k}_{i}` for the i-th
//     written scalar (one `k` from `next_seq()`, then a second `next_seq()`
//     after the block is built).
//
// Therefore, for distinct counter values k1 != k2 the names `__lc{k1}` and
// `__lc{k2}` differ, `__l{k1}` and `__l{k2}` differ, and `__sv{k1}_{i}` and
// `__sv{k2}_{i}` differ; within one k, `__sv{k}_{i}` and `__sv{k}_{j}`
// differ when i != j. Also the counter and loop names of one call differ
// (`__lc{k}` vs `__l{k}`), and the name from one call differs from the name
// of a later call.
//
// MODELLED:
//   - the thread-local `LIFT_COUNT` as a `nat` state;
//   - `reset_seq` as state 0; `next_seq` as returning the pre-state and
//     advancing it by one;
//   - a fresh name as the datatype `Name`: `Count(k)` = `__lc{k}`,
//     `Loop(k)` = `__l{k}`, `Scratch(k, i)` = `__sv{k}_{i}`.
// NOT MODELLED:
//   - the actual `thread_local!` / `Cell` storage (each render gets its own
//     counter; the model is a single state per render);
//   - `usize` overflow (the model state is unbounded `nat`);
//   - the decimal formatting of `k`: the `Name` constructors are injective
//     by construction, standing for Rust's `format!` of a decimal integer.
//     That decimal `format!` is injective is a Rust fact, not proved here;
//   - the actual caller sites (checked only by the generator's source
//     anchors, not modelled here).

use vstd::prelude::*;

verus! {

/// The abstract state of the lift counter: a non-negative integer.
pub type State = nat;

/// `next_seq()`: return the current state and store current + 1.
pub open spec fn next_seq_spec(n: State) -> (State, State) {
    (n, n + 1)
}

/// `reset_seq()`: store 0.
pub open spec fn reset_seq_spec() -> State {
    0
}

/// The value returned by the i-th call starting from state `n`
/// (`i = 0` is the first call).
pub open spec fn seq_at(n: State, i: nat) -> State {
    n + i
}

/// Abstract fresh names. Each constructor stands for the formatted string:
///   Count(k)      -> `__lc{k}`
///   Loop(k)       -> `__l{k}`
///   Scratch(k, i) -> `__sv{k}_{i}`
pub enum Name {
    Count(nat),
    Loop(nat),
    Scratch(nat, nat),
}

pub open spec fn count_name(k: nat) -> Name {
    Name::Count(k)
}

pub open spec fn loop_name(k: nat) -> Name {
    Name::Loop(k)
}

pub open spec fn scratch_name(k: nat, i: nat) -> Name {
    Name::Scratch(k, i)
}

/// The pair of names built from one fresh counter `k`.
pub open spec fn fresh_pair(k: nat) -> (Name, Name) {
    (count_name(k), loop_name(k))
}

// ── general laws: the state machine ─────────────────────────────────

/// `next_seq` returns the pre-state unchanged.
pub proof fn returned_is_prestate(n: State)
    ensures
        next_seq_spec(n).0 == n,
{
}

/// `next_seq` stores exactly current + 1.
pub proof fn post_is_successor(n: State)
    ensures
        next_seq_spec(n).1 == n + 1,
{
}

/// `reset_seq` stores 0.
pub proof fn reset_is_zero()
    ensures
        reset_seq_spec() == 0,
{
}

/// The first call after `reset_seq` returns 0 and leaves state 1.
pub proof fn first_after_reset()
    ensures
        next_seq_spec(reset_seq_spec()).0 == 0,
        next_seq_spec(reset_seq_spec()).1 == 1,
{
}

/// The i-th call from state `n` returns `n + i`.
pub proof fn seq_at_is_iterated_call(n: State, i: nat)
    ensures
        seq_at(n, i) == n + i,
{
}

/// `seq_at` starts at the initial state.
pub proof fn seq_at_zero(n: State)
    ensures
        seq_at(n, 0) == n,
{
}

/// Each successive call returns one more than the previous one.
pub proof fn seq_at_successor(n: State, i: nat)
    ensures
        seq_at(n, i + 1) == seq_at(n, i) + 1,
{
}

/// Later calls return strictly larger values.
pub proof fn seq_at_strictly_increasing(n: State, i: nat, j: nat)
    requires
        i < j,
    ensures
        seq_at(n, i) < seq_at(n, j),
{
}

/// No two calls return the same value.
pub proof fn seq_at_distinct(n: State, i: nat, j: nat)
    requires
        i != j,
    ensures
        seq_at(n, i) != seq_at(n, j),
{
    if i < j {
        seq_at_strictly_increasing(n, i, j);
    } else {
        seq_at_strictly_increasing(n, j, i);
    }
}

/// Pairwise distinct over the first `m` calls: indexes below `m` map to
/// pairwise distinct returned values.
pub proof fn first_m_calls_distinct(n: State, m: nat)
    ensures
        forall|i: nat, j: nat|
            0 <= i < m && 0 <= j < m && i != j
                ==> seq_at(n, i) != seq_at(n, j),
{
    assert forall|i: nat, j: nat|
        0 <= i < m && 0 <= j < m && i != j implies seq_at(n, i) != seq_at(n, j) by {
        seq_at_distinct(n, i, j);
    }
}

// ── general laws: fresh names ───────────────────────────────────────

/// Distinct counter values give distinct counter names.
pub proof fn count_name_injective(k1: nat, k2: nat)
    ensures
        count_name(k1) == count_name(k2) <==> k1 == k2,
{
    if k1 == k2 {
    } else {
        assert(Name::Count(k1) != Name::Count(k2));
    }
}

/// Distinct counter values give distinct loop variable names.
pub proof fn loop_name_injective(k1: nat, k2: nat)
    ensures
        loop_name(k1) == loop_name(k2) <==> k1 == k2,
{
    if k1 == k2 {
    } else {
        assert(Name::Loop(k1) != Name::Loop(k2));
    }
}

/// Scratch names are injective in BOTH the counter and the index.
pub proof fn scratch_name_injective(k1: nat, i1: nat, k2: nat, i2: nat)
    ensures
        scratch_name(k1, i1) == scratch_name(k2, i2) <==> (k1 == k2 && i1 == i2),
{
    if k1 == k2 && i1 == i2 {
    } else {
        assert(Name::Scratch(k1, i1) != Name::Scratch(k2, i2));
    }
}

/// The counter and loop names built from the SAME counter differ.
pub proof fn fresh_pair_names_distinct(k: nat)
    ensures
        fresh_pair(k).0 != fresh_pair(k).1,
        fresh_pair(k).0 == Name::Count(k),
        fresh_pair(k).1 == Name::Loop(k),
{
}

/// Names built from different counters differ, even across the pair.
pub proof fn names_differ_for_distinct_counters(k1: nat, k2: nat)
    requires
        k1 != k2,
    ensures
        count_name(k1) != count_name(k2),
        loop_name(k1) != loop_name(k2),
        count_name(k1) != loop_name(k2),
        loop_name(k1) != count_name(k2),
{
    count_name_injective(k1, k2);
    loop_name_injective(k1, k2);
    // Different constructors are distinct: `Count(k1) != Loop(k2)` because
    // the enum arms differ, for any payloads.
    assert(Name::Count(k1) != Name::Loop(k2));
    assert(Name::Loop(k1) != Name::Count(k2));
}

/// Scratch names with different counters differ (same index).
pub proof fn scratch_names_differ_by_counter(k1: nat, k2: nat, i: nat)
    requires
        k1 != k2,
    ensures
        scratch_name(k1, i) != scratch_name(k2, i),
{
    scratch_name_injective(k1, i, k2, i);
}

/// Scratch names with the same counter and different indexes differ.
pub proof fn scratch_names_differ_by_index(k: nat, i1: nat, i2: nat)
    requires
        i1 != i2,
    ensures
        scratch_name(k, i1) != scratch_name(k, i2),
{
    scratch_name_injective(k, i1, k, i2);
}

/// A name from one fresh counter differs from the same kind of name from
/// the next fresh counter.
pub proof fn consecutive_counters_have_different_names(n: State)
    ensures
        next_seq_spec(n).1 != n,
        count_name(next_seq_spec(n).1) != count_name(n),
        loop_name(next_seq_spec(n).1) != loop_name(n),
        scratch_name(next_seq_spec(n).1, 0) != scratch_name(n, 0),
{
    count_name_injective(next_seq_spec(n).1, n);
    loop_name_injective(next_seq_spec(n).1, n);
    scratch_name_injective(next_seq_spec(n).1, 0, n, 0);
}

// ── pins ────────────────────────────────────────────────────────────

pub proof fn pin_first_calls() {
    // Calls from state 0 return 0, 1, 2 and leave states 1, 2, 3.
    assert(next_seq_spec(0).0 == 0);
    assert(next_seq_spec(0).1 == 1);
    assert(next_seq_spec(1).0 == 1);
    assert(next_seq_spec(1).1 == 2);
    assert(next_seq_spec(2).0 == 2);
    assert(next_seq_spec(2).1 == 3);

    assert(seq_at(0, 0) == 0);
    assert(seq_at(0, 1) == 1);
    assert(seq_at(0, 2) == 2);
    assert(seq_at(0, 3) == 3);
    assert(seq_at(5, 2) == 7);
}

pub proof fn pin_reset() {
    // Reset stores 0; the next call returns 0 and stores 1.
    assert(reset_seq_spec() == 0);
    assert(next_seq_spec(reset_seq_spec()).0 == 0);
    assert(next_seq_spec(reset_seq_spec()).1 == 1);

    // A call from a non-zero state returns it and advances by one.
    assert(next_seq_spec(7).0 == 7);
    assert(next_seq_spec(7).1 == 8);
    assert(next_seq_spec(next_seq_spec(7).1).0 == 8);
    assert(next_seq_spec(next_seq_spec(7).1).1 == 9);
}

pub proof fn pin_fresh_names() {
    // Counters 0 and 1 give different names.
    assert(count_name(0) != count_name(1));
    assert(loop_name(0) != loop_name(1));
    assert(scratch_name(0, 0) != scratch_name(1, 0));
    assert(scratch_name(0, 1) != scratch_name(1, 1));

    // Same counter, different scratch indexes.
    assert(scratch_name(0, 0) != scratch_name(0, 1));
    assert(scratch_name(4, 2) != scratch_name(4, 3));

    // One fresh call's counter and loop names differ.
    assert(fresh_pair(3).0 == Name::Count(3));
    assert(fresh_pair(3).1 == Name::Loop(3));
    assert(count_name(3) != loop_name(3));

    // A counter name is not a loop name from another counter either.
    assert(count_name(1) != loop_name(2));
    assert(loop_name(1) != count_name(2));
}

fn main() {}

} // verus!
