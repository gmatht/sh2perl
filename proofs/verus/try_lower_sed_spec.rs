// PROOF OF THE REAL `try_lower_sed` FLAG DECISION —
// sh2perl/src/transforms/text_ops.rs::try_lower_sed
//
// `try_lower_sed` lowers `sed 's/pattern/replacement/flags'` to the
// `Substitute` node. It accepts ONLY the flags the node covers: `g` (every
// non-overlapping match) and `i` (ignore case). Every other flag refuses
// the whole command, so the original text stays exact:
//
//   - `p`    — print. Makes the command's OUTPUT differ from its input
//              line set (it prints the match), so the node's denotation
//              does not cover it.
//   - `w file` — write. Writes a FILE; the node has no file output.
//   - `N`    — reads the NEXT line. Changes the input stream, not just
//              the output of one line.
//   - any DIGIT, including a leading one (`s/x/y/2`) — selects the Nth
//              match, a different function.
//
// The spec below re-pastes that decision as a pure predicate over the
// flag TAIL (everything after the second `/`). `accepted` is true exactly
// when the tail is non-empty and every character is `g` or `i`. A tail
// that fails it yields None, so the caller never rewrites and the original
// command is preserved. The proofs exhibit the offending character for
// each refusal, which is how the negated universal is discharged.
//
// The guard `gen_try_lower_sed_spec.py` re-extracts the decision from the
// real source and fails if this file drifts from it.

use vstd::prelude::*;

verus! {

/// One character of the flag tail: `g` and `i` are the only accepted
/// letters. A digit is refused by the same test (it is neither `g` nor
/// `i`), which is what the source's two checks together express.
pub open spec fn ok_flag(c: char) -> bool {
    c == 'g' || c == 'i'
}

/// The real decision, as a pure function of the flag tail: non-empty and
/// every character is `g` or `i`.
pub open spec fn accepted(flags: Seq<char>) -> bool {
    flags.len() > 0
        && forall |i: int| 0 <= i < flags.len() ==> ok_flag(flags[i])
}

/// THE LAW: a tail with a forbidden character anywhere is refused, and the
/// lowering keeps the original command. The witness index makes the
/// negation of the universal concrete.
pub proof fn refused_by_one_char(flags: Seq<char>, i: int)
    requires
        0 <= i < flags.len(),
        !ok_flag(flags[i]),
    ensures
        !accepted(flags),
{
    assert(!accepted(flags));
}

/// `p` — print, a VALUE-CHANGING flag: it makes the command print the
/// match, so its output differs from the input line set. Refused.
pub proof fn refused_p_keeps_the_command() {
    let flags: Seq<char> = seq!['p'];
    assert(!ok_flag(flags[0]));
    assert(!accepted(flags));
}

/// `w file` — write to a FILE. The node has no file output, so a `w`
/// flag must keep the original command. Refused.
pub proof fn refused_w_keeps_the_command() {
    let flags: Seq<char> = seq!['w'];
    assert(!ok_flag(flags[0]));
    assert(!accepted(flags));
}

/// `N` — read the NEXT line, changing the input stream. Refused.
pub proof fn refused_upper_n_keeps_the_command() {
    let flags: Seq<char> = seq!['N'];
    assert(!ok_flag(flags[0]));
    assert(!accepted(flags));
}

/// A leading digit (`s/x/y/2`) selects the Nth match. Refused.
pub proof fn refused_leading_digit_keeps_the_command() {
    let flags: Seq<char> = seq!['2'];
    assert(!ok_flag(flags[0]));
    assert(!accepted(flags));
}

/// Any digit in the tail (`g2`, `gi3`) is refused even though the leading
/// `g` would otherwise be fine: the tail is the whole flag set, so one
/// digit disqualifies the whole command.
pub proof fn refused_digit_in_tail_keeps_the_command() {
    let flags: Seq<char> = seq!['g', '2'];
    assert(!ok_flag(flags[1]));
    assert(!accepted(flags));
}

pub proof fn refused_any_digit_keeps_the_command() {
    let flags: Seq<char> = seq!['g', 'i', '3'];
    assert(!ok_flag(flags[2]));
    assert(!accepted(flags));
}

/// The accepted side: a non-empty tail of `g`/`i` alone is accepted.
pub proof fn accepted_only_g_i() {
    let flags: Seq<char> = seq!['g', 'i', 'g'];
    assert(accepted(flags));
}

/// The node reads both flags off the tail: `g` sets global, `i` sets
/// ignore_case, and each is a subset of the accepted characters.
pub proof fn accepted_reads_both_flags() {
    let g: Seq<char> = seq!['g'];
    let i: Seq<char> = seq!['i'];
    assert(accepted(g));
    assert(accepted(i));
    assert(ok_flag('g'));
    assert(ok_flag('i'));
}

fn main() {}

} // verus!