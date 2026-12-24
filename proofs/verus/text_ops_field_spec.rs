// PROOF OF THE REAL `parse_field_spec` — sh2perl/src/transforms/text_ops.rs::parse_field_spec
//
// `parse_field_spec` turns `cut -f LIST` into the sorted, deduplicated list of
// one-based field indices the `FieldExtract` node selects:
//
//   "2"       -> [2]
//   "1,3"     -> [1, 3]
//   "2-"      -> 2..=count (the open range needs a known field count)
//   "2,2-3"   -> [2, 3] (duplicates collapse)
//   "1-5" over a 2-field line -> [1, 2] (clamped to the line count)
//
// Refusals (each returns None, so the original `cut` command stays exact):
//   "4-2"     reversed range
//   "0"       field 0 is not a field
//   "1,x"     a non-numeric part
//   "2-"      open range over an unknown field count
//   ""        an empty part (including the whole string)
//
// The spec below re-states the source's decision over `Seq<char>` (the source
// primitives `str::split(',')` / `split_once('-')` / `u32::parse` are unfolded
// into their exact decisions: split at the first comma / dash, and an
// all-decimal number that fits u32). The verification guard
// `gen_text_ops_field_spec.py` re-extracts the source anchors and fails if the
// source's comma/dash/empty/parse/zero/reverse/dedup/sort/retain order moves.
//
// NOT MODELLED: `FieldRange` (the caller wraps each Single(n) around the
// index; the index list is the decision), the Rust allocation order, and
// `cut`'s per-line execution (the node's FieldExtract contract).

use vstd::prelude::*;

verus! {

// ── the unfolded source primitives ───────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn pow10(n: nat) -> nat
    decreases n,
{
    if n == 0 { 1 } else { 10 * pow10((n - 1) as nat) }
}

/// `s.parse::<u32>()` on a non-empty all-decimal string: the value, or None
/// on a non-digit or an overflow past u32::MAX.
pub open spec fn parse_u32(s: Seq<char>) -> Option<nat>
    decreases s.len(),
{
    if s.len() == 0 {
        None
    } else if !digit(s[0]) {
        None
    } else if s.len() == 1 {
        Some(((s[0] as nat) - ('0' as nat)) as nat)
    } else {
        match parse_u32(s.skip(1)) {
            Some(rest) => {
                let v: nat = ((((s[0] as nat) - ('0' as nat)) as nat) * pow10((s.len() - 1) as nat) + rest) as nat;
                if v <= 4294967295 { Some(v) } else { None }
            }
            None => None,
        }
    }
}

/// Index of the first `c` in `s` at or after `i`, or -1 when absent.
pub open spec fn first_char(s: Seq<char>, i: int, c: char) -> int
    decreases s.len() - i,
{
    if i >= s.len() {
        -1
    } else if s[i] == c {
        i
    } else {
        first_char(s, i + 1, c)
    }
}

/// `s.split(',')`: the parts between commas, including empty ones.
pub open spec fn split_comma(s: Seq<char>, fuel: nat) -> Seq<Seq<char>>
    decreases fuel,
{
    if fuel == 0 {
        seq![s]
    } else {
        let k = first_char(s, 0, ',');
        if k < 0 {
            seq![s]
        } else {
            seq![s.subrange(0, k)].add(
                split_comma(s.subrange(k + 1, s.len() as int), (fuel - 1) as nat))
        }
    }
}

/// The inclusive run `i, i+1, ..., end`, built one element at a time (the
/// terminator `end < start` gives the empty run).
pub open spec fn range_from(i: nat, end: nat, fuel: nat) -> Seq<nat>
    decreases fuel,
{
    if fuel == 0 || i > end {
        Seq::empty()
    } else {
        seq![i].add(range_from((i + 1) as nat, end, (fuel - 1) as nat))
    }
}

/// One inclusive range `start..=end` as an ascending sequence.
pub open spec fn range_seq(start: nat, end: nat) -> Seq<nat> {
    if end < start {
        Seq::empty()
    } else {
        range_from(start, end, (end - start + 1) as nat)
    }
}

pub open spec fn mem_from(s: Seq<nat>, n: nat, i: int) -> bool
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        false
    } else if s[i] == n {
        true
    } else {
        mem_from(s, n, i + 1)
    }
}

pub open spec fn mem_seq(s: Seq<nat>, n: nat) -> bool {
    mem_from(s, n, 0)
}

/// Append each element of `r`, skipping one already in `acc` (`!idx.contains`).
pub open spec fn push_unique(acc: Seq<nat>, r: Seq<nat>, i: int) -> Seq<nat>
    decreases (r.len() - i) as nat,
{
    if i >= r.len() {
        acc
    } else if mem_seq(acc, r[i]) {
        push_unique(acc, r, i + 1)
    } else {
        push_unique(acc.push(r[i]), r, i + 1)
    }
}

/// `part.split_once('-')` then the source's range/field branch. An open
/// range (`b` empty) needs the known count; a reversed open range is skipped
/// (cut `-f5-` over a 3-field line selects nothing); every other zero or
/// reversed endpoint refuses.
pub open spec fn parse_part(part: Seq<char>, count: Option<nat>) -> Option<Seq<nat>> {
    if part.len() == 0 {
        None
    } else {
        let k = first_char(part, 0, '-');
        if k < 0 {
            match parse_u32(part) {
                Some(n) => if n == 0 { None } else { Some(seq![n]) },
                None => None,
            }
        } else {
            let a = part.subrange(0, k);
            let b = part.subrange(k + 1, part.len() as int);
            let start_opt = if a.len() == 0 { Some(1) } else { parse_u32(a) };
            let end_opt = if b.len() == 0 {
                match count { Some(c) => Some(c), None => None }
            } else {
                parse_u32(b)
            };
            match (start_opt, end_opt) {
                (Some(start), Some(end)) => {
                    if b.len() == 0 && start > end {
                        Some(Seq::empty())
                    } else if start == 0 || end == 0 || end < start {
                        None
                    } else {
                        Some(range_seq(start, end))
                    }
                }
                _ => None,
            }
        }
    }
}

/// Walk the comma parts, refusing on the first bad part.
pub open spec fn parse_parts(parts: Seq<Seq<char>>, i: int, count: Option<nat>, acc: Seq<nat>)
    -> Option<Seq<nat>>
    decreases (parts.len() - i) as nat,
{
    if i >= parts.len() {
        Some(acc)
    } else {
        match parse_part(parts[i], count) {
            Some(r) => parse_parts(parts, i + 1, count, push_unique(acc, r, 0)),
            None => None,
        }
    }
}

/// Insertion sort: the source's `idx.sort_unstable()`.
pub open spec fn insert_sorted(n: nat, s: Seq<nat>) -> Seq<nat>
    decreases s.len(),
{
    if s.len() == 0 {
        seq![n]
    } else if n <= s[0] {
        seq![n].add(s)
    } else {
        seq![s[0]].add(insert_sorted(n, s.skip(1)))
    }
}

pub open spec fn sort_nat(s: Seq<nat>) -> Seq<nat>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        insert_sorted(s[0], sort_nat(s.skip(1)))
    }
}

/// The source's `idx.retain(|n| (*n as usize) <= c)`.
pub open spec fn retain_le(s: Seq<nat>, c: nat) -> Seq<nat>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else if s[0] <= c {
        seq![s[0]].add(retain_le(s.skip(1), c))
    } else {
        retain_le(s.skip(1), c)
    }
}

/// THE DECISION: parse the comma-separated field list, refuse any bad part,
/// deduplicate ranges, sort ascending, and clamp to `count` when known.
pub open spec fn parse_field_spec_spec(s: Seq<char>, count: Option<nat>) -> Option<Seq<nat>> {
    match parse_parts(split_comma(s, s.len() as nat), 0, count, Seq::empty()) {
        Some(idx) => {
            let sorted = sort_nat(idx);
            match count {
                Some(c) => Some(retain_le(sorted, c)),
                None => Some(sorted),
            }
        }
        None => None,
    }
}

// ── the laws ─────────────────────────────────────────────────────────

/// A closed range is a sorted, duplicate-free sequence of its members.
proof fn range_from_props(i: nat, end: nat, fuel: nat)
    requires
        i <= end + 1,
        fuel == (end - i + 1) as nat,
    ensures
        range_from(i, end, fuel).len() == (end - i + 1) as nat,
        forall |k: int| 0 <= k < range_from(i, end, fuel).len()
            ==> range_from(i, end, fuel)[k] == i + k,
        forall |k: int, l: int|
            0 <= k < l < range_from(i, end, fuel).len()
            ==> range_from(i, end, fuel)[k] < range_from(i, end, fuel)[l],
    decreases fuel,
{
    if i > end {
        assert(fuel == 0);
        assert(range_from(i, end, fuel) == Seq::<nat>::empty());
    } else {
        assert(fuel >= 1);
        assert(range_from(i, end, fuel)
            == seq![i].add(range_from((i + 1) as nat, end, (fuel - 1) as nat)));
        if i < end {
            range_from_props((i + 1) as nat, end, (fuel - 1) as nat);
        } else {
            assert((fuel - 1) as nat == 0);
            assert(range_from((i + 1) as nat, end, (fuel - 1) as nat)
                == Seq::<nat>::empty());
        }
        assert forall |k: int| 0 <= k < range_from(i, end, fuel).len()
            implies range_from(i, end, fuel)[k] == i + k by {
            if k == 0 {
                assert(range_from(i, end, fuel)[0] == i);
            } else {
                assert(range_from(i, end, fuel)[k]
                    == range_from((i + 1) as nat, end, (fuel - 1) as nat)[k - 1]);
            }
        };
        assert forall |k: int, l: int|
            0 <= k < l < range_from(i, end, fuel).len()
            implies range_from(i, end, fuel)[k] < range_from(i, end, fuel)[l] by {
            if k == 0 {
                assert(range_from(i, end, fuel)[l]
                    == range_from((i + 1) as nat, end, (fuel - 1) as nat)[l - 1]);
            } else {
                assert(range_from((i + 1) as nat, end, (fuel - 1) as nat)[k - 1]
                    < range_from((i + 1) as nat, end, (fuel - 1) as nat)[l - 1]);
            }
        };
    }
}

proof fn range_seq_is_sorted_unique(start: nat, end: nat)
    requires
        start >= 1,
        end >= start,
    ensures
        range_seq(start, end).len() == end - start + 1,
        forall |i: int| 0 <= i < range_seq(start, end).len()
            ==> range_seq(start, end)[i] == start + i,
        forall |i: int, j: int|
            0 <= i < j < range_seq(start, end).len()
            ==> range_seq(start, end)[i] < range_seq(start, end)[j],
{
    range_from_props(start, end, (end - start + 1) as nat);
}

/// `-f1-3` expands to the ascending indices 1, 2, 3.
proof fn field_spec_expands_range() {
    assert(split_comma(seq!['1', '-', '3'], 3)
        == seq![seq!['1', '-', '3']]) by (compute);
    assert(first_char(seq!['1', '-', '3'], 0, '-') == 1) by (compute);
    assert(seq!['1', '-', '3'].subrange(0, 1) == seq!['1']) by (compute);
    assert(seq!['1', '-', '3'].subrange(2, 3) == seq!['3']) by (compute);
    assert(parse_u32(seq!['1']) == Some(1nat)) by (compute);
    assert(parse_u32(seq!['3']) == Some(3nat)) by (compute);
    assert(range_seq(1nat, 3nat) == seq![1nat, 2nat, 3nat]) by (compute);
    assert(parse_part(seq!['1', '-', '3'], None) == Some(seq![1nat, 2nat, 3nat]));
    assert(push_unique(Seq::empty(), seq![1nat, 2nat, 3nat], 0)
        == seq![1nat, 2nat, 3nat]) by (compute);
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['1', '-', '3']], 0, None, Seq::empty())
        == Some(seq![1nat, 2nat, 3nat]));
    assert(sort_nat(seq![1nat, 2nat, 3nat]) == seq![1nat, 2nat, 3nat]) by (compute);
    assert(parse_field_spec_spec(seq!['1', '-', '3'], None)
        == Some(seq![1nat, 2nat, 3nat]));
}

/// `-f3,1` is sorted to `[1, 3]`, and `-f2,2-3` deduplicates to `[2, 3]`.
proof fn field_spec_sorts_and_dedups() {
    assert(split_comma(seq!['3', ',', '1'], 3)
        == seq![seq!['3'], seq!['1']]) by (compute);
    assert(first_char(seq!['3'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['3']) == Some(3nat)) by (compute);
    assert(parse_part(seq!['3'], Some(4)) == Some(seq![3nat]));
    assert(first_char(seq!['1'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['1']) == Some(1nat)) by (compute);
    assert(parse_part(seq!['1'], Some(4)) == Some(seq![1nat]));
    assert(push_unique(Seq::empty(), seq![3nat], 0) == seq![3nat]) by (compute);
    assert(push_unique(seq![3nat], seq![1nat], 0) == seq![3nat, 1nat]) by (compute);
    reveal_with_fuel(parse_parts, 3);
    assert(parse_parts(seq![seq!['3'], seq!['1']], 0, Some(4), Seq::empty())
        == Some(seq![3nat, 1nat]));
    assert(sort_nat(seq![3nat, 1nat]) == seq![1nat, 3nat]) by (compute);
    assert(retain_le(seq![1nat, 3nat], 4) == seq![1nat, 3nat]) by (compute);
    assert(parse_field_spec_spec(seq!['3', ',', '1'], Some(4))
        == Some(seq![1nat, 3nat]));

    assert(split_comma(seq!['2', ',', '2', '-', '3'], 5)
        == seq![seq!['2'], seq!['2', '-', '3']]) by (compute);
    assert(first_char(seq!['2'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['2']) == Some(2nat)) by (compute);
    assert(parse_part(seq!['2'], Some(3)) == Some(seq![2nat]));
    assert(first_char(seq!['2', '-', '3'], 0, '-') == 1) by (compute);
    assert(seq!['2', '-', '3'].subrange(0, 1) == seq!['2']) by (compute);
    assert(seq!['2', '-', '3'].subrange(2, 3) == seq!['3']) by (compute);
    assert(parse_u32(seq!['2']) == Some(2nat)) by (compute);
    assert(parse_u32(seq!['3']) == Some(3nat)) by (compute);
    assert(range_seq(2nat, 3nat) == seq![2nat, 3nat]) by (compute);
    assert(parse_part(seq!['2', '-', '3'], Some(3)) == Some(seq![2nat, 3nat]));
    assert(push_unique(Seq::empty(), seq![2nat], 0) == seq![2nat]) by (compute);
    assert(push_unique(seq![2nat], seq![2nat, 3nat], 0)
        == seq![2nat, 3nat]) by (compute);
    reveal_with_fuel(parse_parts, 3);
    assert(parse_parts(seq![seq!['2'], seq!['2', '-', '3']], 0, Some(3), Seq::empty())
        == Some(seq![2nat, 3nat]));
    assert(sort_nat(seq![2nat, 3nat]) == seq![2nat, 3nat]) by (compute);
    assert(retain_le(seq![2nat, 3nat], 3) == seq![2nat, 3nat]) by (compute);
    assert(parse_field_spec_spec(seq!['2', ',', '2', '-', '3'], Some(3))
        == Some(seq![2nat, 3nat]));
}

/// The open range `-f2-` runs to the known count.
proof fn field_spec_open_range_uses_count() {
    assert(split_comma(seq!['2', '-'], 2)
        == seq![seq!['2', '-']]) by (compute);
    assert(first_char(seq!['2', '-'], 0, '-') == 1) by (compute);
    assert(seq!['2', '-'].subrange(0, 1) == seq!['2']) by (compute);
    assert(seq!['2', '-'].subrange(2, 2) == Seq::<char>::empty()) by (compute);
    assert(parse_u32(seq!['2']) == Some(2nat)) by (compute);
    assert(range_seq(2nat, 4nat) == seq![2nat, 3nat, 4nat]) by (compute);
    assert(parse_part(seq!['2', '-'], Some(4)) == Some(seq![2nat, 3nat, 4nat]));
    assert(push_unique(Seq::empty(), seq![2nat, 3nat, 4nat], 0)
        == seq![2nat, 3nat, 4nat]) by (compute);
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['2', '-']], 0, Some(4), Seq::empty())
        == Some(seq![2nat, 3nat, 4nat]));
    assert(sort_nat(seq![2nat, 3nat, 4nat]) == seq![2nat, 3nat, 4nat]) by (compute);
    assert(retain_le(seq![2nat, 3nat, 4nat], 4) == seq![2nat, 3nat, 4nat]) by (compute);
    assert(parse_field_spec_spec(seq!['2', '-'], Some(4))
        == Some(seq![2nat, 3nat, 4nat]));
}

/// `-f1-5` over a two-field line keeps the two fields it has.
proof fn field_spec_clamps_to_count() {
    assert(split_comma(seq!['1', '-', '5'], 3)
        == seq![seq!['1', '-', '5']]) by (compute);
    assert(first_char(seq!['1', '-', '5'], 0, '-') == 1) by (compute);
    assert(seq!['1', '-', '5'].subrange(0, 1) == seq!['1']) by (compute);
    assert(seq!['1', '-', '5'].subrange(2, 3) == seq!['5']) by (compute);
    assert(parse_u32(seq!['1']) == Some(1nat)) by (compute);
    assert(parse_u32(seq!['5']) == Some(5nat)) by (compute);
    assert(range_seq(1nat, 5nat) == seq![1nat, 2nat, 3nat, 4nat, 5nat]) by (compute);
    assert(parse_part(seq!['1', '-', '5'], Some(2))
        == Some(seq![1nat, 2nat, 3nat, 4nat, 5nat]));
    assert(push_unique(Seq::empty(), seq![1nat, 2nat, 3nat, 4nat, 5nat], 0)
        == seq![1nat, 2nat, 3nat, 4nat, 5nat]) by (compute);
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['1', '-', '5']], 0, Some(2), Seq::empty())
        == Some(seq![1nat, 2nat, 3nat, 4nat, 5nat]));
    assert(sort_nat(seq![1nat, 2nat, 3nat, 4nat, 5nat])
        == seq![1nat, 2nat, 3nat, 4nat, 5nat]) by (compute);
    assert(retain_le(seq![1nat, 2nat, 3nat, 4nat, 5nat], 2)
        == seq![1nat, 2nat]) by (compute);
    assert(parse_field_spec_spec(seq!['1', '-', '5'], Some(2))
        == Some(seq![1nat, 2nat]));
}

/// A selection that hits no field of the literal line is the empty list.
proof fn field_spec_may_select_nothing() {
    assert(split_comma(seq!['4'], 1) == seq![seq!['4']]) by (compute);
    assert(first_char(seq!['4'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['4']) == Some(4nat)) by (compute);
    assert(parse_part(seq!['4'], Some(3)) == Some(seq![4nat]));
    assert(push_unique(Seq::empty(), seq![4nat], 0) == seq![4nat]) by (compute);
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['4']], 0, Some(3), Seq::empty())
        == Some(seq![4nat]));
    assert(sort_nat(seq![4nat]) == seq![4nat]) by (compute);
    assert(retain_le(seq![4nat], 3) == Seq::<nat>::empty()) by (compute);
    assert(parse_field_spec_spec(seq!['4'], Some(3))
        == Some(Seq::<nat>::empty()));

    assert(split_comma(seq!['5', '-'], 2) == seq![seq!['5', '-']]) by (compute);
    assert(first_char(seq!['5', '-'], 0, '-') == 1) by (compute);
    assert(seq!['5', '-'].subrange(0, 1) == seq!['5']) by (compute);
    assert(seq!['5', '-'].subrange(2, 2) == Seq::<char>::empty()) by (compute);
    assert(parse_u32(seq!['5']) == Some(5nat)) by (compute);
    assert(parse_part(seq!['5', '-'], Some(3)) == Some(Seq::<nat>::empty()));
    assert(push_unique(Seq::empty(), Seq::<nat>::empty(), 0)
        == Seq::<nat>::empty()) by (compute);
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['5', '-']], 0, Some(3), Seq::empty())
        == Some(Seq::<nat>::empty()));
    assert(sort_nat(Seq::<nat>::empty()) == Seq::<nat>::empty()) by (compute);
    assert(retain_le(Seq::<nat>::empty(), 3) == Seq::<nat>::empty()) by (compute);
    assert(parse_field_spec_spec(seq!['5', '-'], Some(3))
        == Some(Seq::<nat>::empty()));
}

/// Reversed range refuses.
proof fn field_spec_refuses_reversed() {
    assert(split_comma(seq!['4', '-', '2'], 3)
        == seq![seq!['4', '-', '2']]) by (compute);
    assert(first_char(seq!['4', '-', '2'], 0, '-') == 1) by (compute);
    assert(seq!['4', '-', '2'].subrange(0, 1) == seq!['4']) by (compute);
    assert(seq!['4', '-', '2'].subrange(2, 3) == seq!['2']) by (compute);
    assert(parse_u32(seq!['4']) == Some(4nat)) by (compute);
    assert(parse_u32(seq!['2']) == Some(2nat)) by (compute);
    assert(parse_part(seq!['4', '-', '2'], Some(4)).is_none());
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['4', '-', '2']], 0, Some(4), Seq::empty()).is_none());
    assert(parse_field_spec_spec(seq!['4', '-', '2'], Some(4)).is_none());
}

/// Field 0 refuses.
proof fn field_spec_refuses_zero() {
    assert(split_comma(seq!['0'], 1) == seq![seq!['0']]) by (compute);
    assert(first_char(seq!['0'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['0']) == Some(0nat)) by (compute);
    assert(parse_part(seq!['0'], Some(4)).is_none());
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['0']], 0, Some(4), Seq::empty()).is_none());
    assert(parse_field_spec_spec(seq!['0'], Some(4)).is_none());
}

/// A non-numeric part refuses.
proof fn field_spec_refuses_non_number() {
    assert(split_comma(seq!['1', ',', 'x'], 3)
        == seq![seq!['1'], seq!['x']]) by (compute);
    assert(first_char(seq!['1'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['1']) == Some(1nat)) by (compute);
    assert(parse_part(seq!['1'], Some(4)) == Some(seq![1nat]));
    assert(first_char(seq!['x'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['x']).is_none()) by (compute);
    assert(parse_part(seq!['x'], Some(4)).is_none());
    assert(push_unique(Seq::empty(), seq![1nat], 0) == seq![1nat]) by (compute);
    reveal_with_fuel(parse_parts, 3);
    assert(parse_parts(seq![seq!['1'], seq!['x']], 0, Some(4), Seq::empty()).is_none());
    assert(parse_field_spec_spec(seq!['1', ',', 'x'], Some(4)).is_none());
}

/// An open range without a known count refuses.
proof fn field_spec_refuses_open_without_count() {
    assert(split_comma(seq!['2', '-'], 2) == seq![seq!['2', '-']]) by (compute);
    assert(first_char(seq!['2', '-'], 0, '-') == 1) by (compute);
    assert(seq!['2', '-'].subrange(0, 1) == seq!['2']) by (compute);
    assert(seq!['2', '-'].subrange(2, 2) == Seq::<char>::empty()) by (compute);
    assert(parse_u32(seq!['2']) == Some(2nat)) by (compute);
    assert(parse_part(seq!['2', '-'], None).is_none());
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq!['2', '-']], 0, None, Seq::empty()).is_none());
    assert(parse_field_spec_spec(seq!['2', '-'], None).is_none());
}

/// The empty string and an empty comma part refuse.
proof fn field_spec_refuses_empty_parts() {
    assert(split_comma(seq![], 0) == seq![seq![]]) by (compute);
    assert(parse_part(seq![], None).is_none());
    reveal_with_fuel(parse_parts, 2);
    assert(parse_parts(seq![seq![]], 0, None, Seq::empty()).is_none());
    assert(parse_field_spec_spec(seq![], None).is_none());

    assert(split_comma(seq!['1', ',', ','], 3)
        == seq![seq!['1'], seq![], seq![]]) by (compute);
    assert(first_char(seq!['1'], 0, '-') == -1) by (compute);
    assert(parse_u32(seq!['1']) == Some(1nat)) by (compute);
    assert(parse_part(seq!['1'], None) == Some(seq![1nat]));
    assert(push_unique(Seq::empty(), seq![1nat], 0) == seq![1nat]) by (compute);
    assert(parse_part(seq![], None).is_none());
    reveal_with_fuel(parse_parts, 3);
    assert(parse_parts(seq![seq!['1'], seq![], seq![]], 0, None, Seq::empty())
        .is_none());
    assert(parse_field_spec_spec(seq!['1', ',', ','], None).is_none());
}

fn main() {}

} // verus!
