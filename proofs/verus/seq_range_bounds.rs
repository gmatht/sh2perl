use vstd::prelude::*;

// PROOF OF THE REAL `bounds` — sh2perl/src/transforms/seq_range_for.rs::bounds
//
// The spec fn below IS the real function's logic, derived from the source by
// proofs/verus/gen_seq_range_bounds.py, which unfolds two std primitives into
// their exact definitions so the body is a pure spec (i64::abs_diff = |a-b|,
// bool::then_some = if c {Some(v)} else {None}) and uses unbounded `int` for
// the span. Run that generator; it fails if the proof and the source ever
// disagree, so the spec cannot drift from the source.
//
// LAW (the seq-range Tier-1 obligation's core):
//   bounds(start, end) == Some((s, e))  <=>  s == start && e == end
//                                      && |end - start| <= MAX_SPAN
//   bounds(start, end) == None          <=>  |end - start| > MAX_SPAN
// and the returned pair is the identity inputs.
//
// This moves the `bounds` cluster off the hand-written model
// (seq_range.rs) onto a spec on the real function.

verus! {
    pub const MAX_SPAN: i64 = 1_000_000;

    // The real bounds logic as a pure spec (abs_diff/then_some unfolded).
    pub open spec fn bounds(start: i64, end: i64) -> Option<(i64, i64)> {
        let span: int = if end >= start { (end - start) as int } else { (start - end) as int };
        if span <= MAX_SPAN as int { Some((start, end)) } else { None }
    }

    // THE LAW on the real function:
    //   Some((s,e)) <=> s==start && e==end && |end-start| <= MAX_SPAN
    //   None        <=> |end-start| > MAX_SPAN
    pub proof fn bounds_law(start: i64, end: i64)
        ensures match bounds(start, end) {
            Some((s, e)) => s == start && e == end
                && (if end >= start { (end - start) as int } else { (start - end) as int }) <= MAX_SPAN as int,
            None => (if end >= start { (end - start) as int } else { (start - end) as int }) > MAX_SPAN as int,
        }
    {}
}

fn main() {}