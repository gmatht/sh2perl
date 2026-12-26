// PROOF OF THE REAL `try_lower_sed` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_sed` lowers `sed 's/pattern/replacement/flags'` to the
// `Substitute` node. The source works in three steps:
//
//   1. It collects the literal-string arguments with a `filter_map`
//      (`IrExpr::Str` and a single-literal `IrExpr::Interpolate` are kept;
//      every other argument is DROPPED, not refused).
//   2. It scans the collected words in order and takes the FIRST word that
//      starts with `s/` and whose remainder, split on `/`, has at least two
//      parts (pattern and replacement). A word with fewer than two parts is
//      skipped and the scan continues. A word that qualifies decides the
//      whole command: it either accepts or refuses immediately (a later
//      valid word cannot rescue it).
//   3. For the chosen word the flags are `parts[2]` when present, else the
//      empty string (`parts.get(2).copied().unwrap_or("")`). Extra parts
//      after the third are IGNORED (a pinned quirk). The flags must contain
//      only `g` and `i`; anything else refuses, and a digit refuses too
//      (the digit check is redundant since a digit is not `g` or `i`, but
//      it is modelled as the source's second refusal). An empty flag tail is
//      ACCEPTED: `s/a/b` has neither `g` nor `i`.
//
// Accepted, the result is `Substitute { text, pattern, replacement, global:
// flags.contains('g'), ignore_case: flags.contains('i') }`; the model
// returns `Some(true)` for that one node shape.
//
// `rest.split('/')` is unfolded over `Seq<char>` (`first_char`,
// `split_slash_from` / `split_slash`), so the model makes no unstated
// library assumption and the pins can be computed.
//
// NOT MODELLED: the distinction between `IrExpr::Str` and a single-literal
// `Interpolate` (both arrive as `Some(s)`), the IR extraction beyond
// literal-or-None, the filter_map drop of non-literal arguments (the input
// is the argument list; `filtered` models the drop), the `Substitute` node
// construction, and `sed`'s per-line execution.

use vstd::prelude::*;

verus! {

// ── the unfolded source primitives ───────────────────────────────────

/// One character of the flag tail: `g` and `i` are the only accepted
/// letters. A digit is refused by the same test (it is neither `g` nor
/// `i`), which is what the source's two checks together express.
pub open spec fn ok_flag(c: char) -> bool {
    c == 'g' || c == 'i'
}

/// `flags.chars().all(|c| matches!(c, 'g' | 'i'))`: every flag character is
/// `g` or `i`. The empty tail is accepted.
pub open spec fn flags_ok(flags: Seq<char>) -> bool {
    forall |i: int| 0 <= i < flags.len() ==> ok_flag(flags[i])
}

/// The source's `filter_map(...).collect()`: the literal strings in argument
/// order, with non-literal arguments dropped.
pub open spec fn filtered(args: Seq<Option<Seq<char>>>, i: int) -> Seq<Seq<char>>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        Seq::empty()
    } else {
        match args[i] {
            Some(s) => seq![s].add(filtered(args, i + 1)),
            None => filtered(args, i + 1),
        }
    }
}

/// Index of the first `c` in `s` at or after `i`, or -1 when absent.
pub open spec fn first_char(s: Seq<char>, i: int, c: char) -> int
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        -1
    } else if s[i] == c {
        i
    } else {
        first_char(s, i + 1, c)
    }
}

/// `s.split('/')`: the parts between slashes, including empty ones.
pub open spec fn split_slash_from(s: Seq<char>, fuel: nat) -> Seq<Seq<char>>
    decreases fuel,
{
    if fuel == 0 {
        seq![s]
    } else {
        let k = first_char(s, 0, '/');
        if k < 0 {
            seq![s]
        } else {
            seq![s.subrange(0, k)].add(
                split_slash_from(s.subrange(k + 1, s.len() as int), (fuel - 1) as nat))
        }
    }
}

pub open spec fn split_slash(s: Seq<char>) -> Seq<Seq<char>> {
    split_slash_from(s, s.len() as nat)
}

/// `s.starts_with("s/")`.
pub open spec fn starts_with_s_slash(s: Seq<char>) -> bool {
    s.len() >= 2 && s[0] == 's' && s[1] == '/'
}

/// `arg.strip_prefix("s/")`, as the remainder after the two bytes (empty
/// when the prefix is absent; callers guard with `starts_with_s_slash`).
pub open spec fn rest_after_s_slash(s: Seq<char>) -> Seq<char> {
    if s.len() >= 2 {
        s.subrange(2, s.len() as int)
    } else {
        Seq::empty()
    }
}

/// A word with the `s/` prefix whose remainder splits into at least two
/// parts: the source enters the decision branch for this word.
pub open spec fn sed_arg_has_parts(arg: Seq<char>) -> bool {
    starts_with_s_slash(arg) && split_slash(rest_after_s_slash(arg)).len() >= 2
}

/// The flags tail of the chosen word: `parts[2]` when present, else empty.
pub open spec fn sed_arg_flags(arg: Seq<char>) -> Seq<char> {
    if starts_with_s_slash(arg) {
        let parts: Seq<Seq<char>> = split_slash(rest_after_s_slash(arg));
        if parts.len() >= 3 {
            parts[2]
        } else {
            Seq::empty()
        }
    } else {
        Seq::empty()
    }
}

/// A word that accepts the command: it enters the decision branch and its
/// flags are accepted.
pub open spec fn sed_arg_ok(arg: Seq<char>) -> bool {
    sed_arg_has_parts(arg) && flags_ok(sed_arg_flags(arg))
}

// ── the try_lower_sed decision ───────────────────────────────────────

/// The source's `for arg in &args_str` loop: the first qualifying `s/` word
/// decides (accept or refuse); a non-qualifying word is skipped.
pub open spec fn try_sed_in(lits: Seq<Seq<char>>, i: int) -> Option<bool>
    decreases (lits.len() - i) as nat,
{
    if i >= lits.len() {
        None
    } else if sed_arg_has_parts(lits[i]) {
        if !flags_ok(sed_arg_flags(lits[i])) {
            None
        } else {
            Some(true)
        }
    } else {
        try_sed_in(lits, i + 1)
    }
}

/// Result: `Some(true)` = accept `Substitute { text, pattern, replacement,
/// global, ignore_case }`.
pub open spec fn try_lower_sed_spec(args: Seq<Option<Seq<char>>>) -> Option<bool> {
    try_sed_in(filtered(args, 0), 0)
}

// ── general laws ─────────────────────────────────────────────────────

/// Induction over the scan: the loop only ever returns `None` or
/// `Some(true)`, never another value.
pub proof fn try_sed_in_shape(lits: Seq<Seq<char>>, i: int)
    requires
        0 <= i,
    ensures
        try_sed_in(lits, i).is_some() ==> try_sed_in(lits, i) == Some(true),
    decreases (lits.len() - i) as nat,
{
    if i < lits.len() {
        if sed_arg_has_parts(lits[i]) {
        } else {
            try_sed_in_shape(lits, i + 1);
        }
    }
}

/// Anything accepted is the one `Substitute` shape (`Some(true)`).
pub proof fn accepted_shape(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_sed_spec(args).is_some() ==> try_lower_sed_spec(args) == Some(true),
{
    try_sed_in_shape(filtered(args, 0), 0);
}

/// Induction over the scan: an accepted loop found a qualifying `s/` word
/// with accepted flags somewhere at or after `i`.
pub proof fn accepted_has_substitute_at(lits: Seq<Seq<char>>, i: int)
    requires
        0 <= i,
    ensures
        try_sed_in(lits, i).is_some()
            ==> exists |k: int| i <= k < lits.len() && sed_arg_ok(lits[k]),
    decreases (lits.len() - i) as nat,
{
    if i < lits.len() {
        if sed_arg_has_parts(lits[i]) {
            if flags_ok(sed_arg_flags(lits[i])) {
                assert(sed_arg_ok(lits[i]));
                assert(exists |k: int| i <= k < lits.len() && sed_arg_ok(lits[k])) by {
                    assert(sed_arg_ok(lits[i]));
                };
            }
        } else {
            accepted_has_substitute_at(lits, i + 1);
        }
    }
}

/// An accepted `sed` has a collected word that qualifies as `s/.../...`
/// with accepted `g`/`i` flags.
pub proof fn accepted_has_substitute(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_sed_spec(args).is_some()
            ==> exists |k: int|
                0 <= k < filtered(args, 0).len() && sed_arg_ok(filtered(args, 0)[k]),
{
    accepted_has_substitute_at(filtered(args, 0), 0);
}

/// The first qualifying `s/` word with a forbidden flag character refuses
/// the whole command immediately, even when a later word is valid.
pub proof fn bad_flag_refuses(lits: Seq<Seq<char>>, i: int)
    requires
        0 <= i < lits.len(),
        sed_arg_has_parts(lits[i]),
        !flags_ok(sed_arg_flags(lits[i])),
    ensures
        try_sed_in(lits, i).is_none(),
{
}

/// A tail with a forbidden character anywhere is refused by the flag
/// predicate. The witness index makes the negation of the universal
/// concrete.
pub proof fn refused_by_one_char(flags: Seq<char>, i: int)
    requires
        0 <= i < flags.len(),
        !ok_flag(flags[i]),
    ensures
        !flags_ok(flags),
{
    assert(!flags_ok(flags));
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(filtered, 20);
    reveal_with_fuel(try_sed_in, 20);
    reveal_with_fuel(first_char, 20);
    reveal_with_fuel(split_slash_from, 40);

    // `s/pattern/replacement/g` and `/i`.
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'g'])]) == Some(true));
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'i'])]) == Some(true));

    // Both flags, in either order.
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'g', 'i'])]) == Some(true));
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'i', 'g'])]) == Some(true));

    // No flag tail at all: `s/a/b` is accepted with both flags false.
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b'])]) == Some(true));
    // A trailing slash gives the empty flag tail.
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/'])]) == Some(true));

    // Empty pattern and empty replacement are accepted.
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', '/', 'x', '/', 'g'])]) == Some(true));
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', '/', 'g'])]) == Some(true));

    // Earlier non-`s/` words are ignored; the first qualifying word wins,
    // so a later forbidden flag does not matter.
    assert(try_lower_sed_spec(seq![
        Some(seq!['x']),
        Some(seq!['s', '/', 'a', '/', 'b', '/', 'g']),
        Some(seq!['s', '/', 'x', '/', 'y', '/', 'p'])]) == Some(true));

    // A word `s/only` has fewer than two parts, so it is skipped and the
    // scan continues to the next word.
    assert(try_lower_sed_spec(seq![
        Some(seq!['s', '/', 'o', 'n', 'l', 'y']),
        Some(seq!['s', '/', 'a', '/', 'b', '/', 'g'])]) == Some(true));

    // Quirk: parts after the third are ignored by `parts.get(2)`, so
    // `s/a/b/g/x` still has flags `g` and is accepted.
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'g', '/', 'x'])]) == Some(true));

    // Quirk: the source's `filter_map` drops non-literal arguments, so a
    // non-literal word before the substitute does not refuse.
    assert(try_lower_sed_spec(seq![
        None,
        Some(seq!['s', '/', 'a', '/', 'b', '/', 'g'])]) == Some(true));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(filtered, 20);
    reveal_with_fuel(try_sed_in, 20);
    reveal_with_fuel(first_char, 20);
    reveal_with_fuel(split_slash_from, 40);

    // No arguments, no `s/` word, or a word that does not start with `s/`.
    assert(try_lower_sed_spec(seq![]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq!['x'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        'S', '/', 'a', '/', 'b', '/', 'g'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        'a', '/', 's', '/', 'b', '/', 'g'])]).is_none());

    // Fewer than two parts after `s/` refuses (the scan ends with None).
    assert(try_lower_sed_spec(seq![Some(seq!['s', '/'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a'])]).is_none());

    // Forbidden flags: `p` (print), `w` (write), `N` (next line), a digit
    // (Nth match), a digit mixed with g/i, and `G` (case).
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'p'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'w'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'N'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', '2'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'g', '2'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'g', 'i', '3'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'g', 'i', 'p'])]).is_none());
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'G'])]).is_none());

    // The first qualifying `s/` word decides: a forbidden flag on it
    // refuses immediately, so a later valid word does not rescue it.
    assert(try_lower_sed_spec(seq![
        Some(seq!['s', '/', 'a', '/', 'b', '/', 'p']),
        Some(seq!['s', '/', 'a', '/', 'b', '/', 'g'])]).is_none());

    // A forbidden flag in the third part is refused even with extra parts.
    assert(split_slash(rest_after_s_slash(seq!['s', '/', 'a', '/', 'b', '/', 'p', '/', 'x']))
        == seq![seq!['a'], seq!['b'], seq!['p'], seq!['x']]) by (compute);
    assert(sed_arg_flags(seq!['s', '/', 'a', '/', 'b', '/', 'p', '/', 'x'])
        == seq!['p']) by (compute);
    assert(!ok_flag('p'));
    refused_by_one_char(seq!['p'], 0);
    assert(!flags_ok(seq!['p']));
    assert(try_lower_sed_spec(seq![Some(seq![
        's', '/', 'a', '/', 'b', '/', 'p', '/', 'x'])]).is_none());

    // Non-literal arguments only: nothing qualifies.
    assert(try_lower_sed_spec(seq![None]).is_none());
}

fn main() {}

} // verus!
