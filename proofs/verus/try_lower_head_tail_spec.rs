// PROOF OF THE REAL `try_lower_head_tail` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_head_tail` decides whether a `head ARGS` / `tail ARGS` stage
// with a known text source can lower to the `TakeLines` node (or, for a
// literal text with `-c`, to a constant string).  It is the helper that
// lowers both `head` and `tail` (`from_end` selects which).
//
// The source scans the argument list left to right:
//
//   - every argument must be a literal string (`IrExpr::Str`); a dynamic
//     word used to vanish and leave the default 10 in place, so any
//     non-literal refuses at once (`args_str.len() != args.len()`).
//   - `count_str` starts as "10"; `bytes` starts false.
//   - `-n` / `-c` at position `i`: `-c` sets `bytes`; if a next argument
//     exists it becomes `count_str` and `i` advances by 2 (`continue`).
//   - otherwise any word that starts with '-' and is longer than one
//     character: strip the leading '-'; a rest starting with 'c' sets
//     `bytes` and makes the rest after the 'c' the count (`-c5`), else
//     the rest is the count (`-5`). `i` advances by 1.
//   - a bare word (an operand, or a lone "-") refuses.
//   - after the loop the count must be non-empty ASCII digits only. The
//     check is plain digits on purpose: `str::parse::<i64>` accepts a
//     sign, so `+2` used to fold `tail -n +2` to "last 2 lines".
//   - for `bytes`: the count must parse as a positive `i64` (`0` refuses),
//     the text must be a literal, the slice must be UTF-8 and end in '\n'.
//     That byte-slice half is NOT modelled here (see the note at the end).
//
// Two source quirks follow from the loop shape and are pinned:
//   - a trailing `-n` or `-c` with no operand does NOT refuse: the
//     `if let Some(c)` is skipped and the loop ends, so the previous (or
//     default) count stays. `head -n` is accepted as 10 lines and
//     `head -c` as 10 bytes.
//   - a count above `i64::MAX` is accepted in line mode with the count
//     kept as a string (`count` = None), but refuses in byte mode.
//
// NOT MODELLED: the IR extraction beyond literal-or-None, the literal
// byte slice / UTF-8 / trailing-newline checks, the `TakeLines` node
// construction and the `offered("TakeLines")` manifest gate.  The
// argument-scan decision is what this spec owns.

use vstd::prelude::*;

verus! {

// ── ASCII digit / i64 primitives ─────────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Every character of `s` is an ASCII digit (`bytes().all(is_ascii_digit)`).
pub open spec fn all_digits_from(s: Seq<char>, i: int) -> bool
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        true
    } else {
        digit(s[i]) && all_digits_from(s, i + 1)
    }
}

pub open spec fn all_digits(s: Seq<char>) -> bool {
    all_digits_from(s, 0)
}

/// Rust `i64::parse` over a digit-only `Seq<char>`, with the exact
/// `i64::MAX` bound (a digit string never has a sign here).  `None` is
/// the overflow case.
pub open spec fn parse_digits_from(s: Seq<char>, i: int, acc: nat) -> Option<nat>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(acc)
    } else if !digit(s[i]) {
        None
    } else {
        let a: nat = (acc * 10 + digit_val(s[i])) as nat;
        if a > 9223372036854775807 {
            None
        } else {
            parse_digits_from(s, i + 1, a)
        }
    }
}

pub open spec fn parse_digits(s: Seq<char>) -> Option<nat> {
    if s.len() == 0 {
        None
    } else {
        parse_digits_from(s, 0, 0)
    }
}

// ── the try_lower_head_tail decision ─────────────────────────────────

/// Result pair: (bytes, count).  `count` is `Some(n)` for an in-range
/// digit string; `None` is the line-mode overflow case where the source
/// keeps the count as a string.  In byte mode `count` is always `Some`.
pub type HeadTailCfg = (bool, Option<nat>);

/// The source's `while i < args.len()` loop.  Each argument is `Some(s)`
/// for a literal string and `None` for any other IR expression.
pub open spec fn headtail_scan(
    args: Seq<Option<Seq<char>>>,
    i: int,
    count_str: Seq<char>,
    bytes: bool,
) -> Option<HeadTailCfg>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        headtail_finish(count_str, bytes)
    } else {
        match args[i] {
            None => None,
            Some(s) => {
                if s == seq!['-', 'n'] || s == seq!['-', 'c'] {
                    let b: bool = bytes || s == seq!['-', 'c'];
                    if i + 1 < args.len() {
                        // the next argument becomes the count string
                        match args[i + 1] {
                            Some(c) => headtail_scan(args, i + 2, c, b),
                            None => None,
                        }
                    } else {
                        // quirk: a trailing `-n` / `-c` keeps the old count
                        headtail_scan(args, i + 1, count_str, b)
                    }
                } else if s.len() > 1 && s[0] == '-' {
                    let rest: Seq<char> = s.subrange(1, s.len() as int);
                    if rest[0] == 'c' {
                        headtail_scan(args, i + 1, rest.subrange(1, rest.len() as int), true)
                    } else {
                        headtail_scan(args, i + 1, rest, bytes)
                    }
                } else {
                    None // a bare word operand, or a lone "-"
                }
            }
        }
    }
}

/// The post-loop digit check and the byte-mode count rule.
pub open spec fn headtail_finish(count_str: Seq<char>, bytes: bool) -> Option<HeadTailCfg> {
    if count_str.len() == 0 || !all_digits(count_str) {
        None
    } else if bytes {
        // `let n: i64 = count_str.parse().ok()?; if n <= 0 { return None }`
        match parse_digits(count_str) {
            None => None,
            Some(n) => if n == 0 { None } else { Some((true, Some(n))) },
        }
    } else {
        Some((false, parse_digits(count_str)))
    }
}

pub open spec fn try_lower_head_tail_spec(args: Seq<Option<Seq<char>>>) -> Option<HeadTailCfg> {
    headtail_scan(args, 0, seq!['1', '0'], false)
}

// ── general laws ─────────────────────────────────────────────────────

/// Every argument of the list is a literal string.
pub open spec fn args_are_literal(args: Seq<Option<Seq<char>>>) -> bool {
    forall |k: int| 0 <= k < args.len() ==> args[k].is_some()
}

/// Every argument before position `i` is a literal string.
pub open spec fn literal_prefix(args: Seq<Option<Seq<char>>>, i: int) -> bool {
    forall |k: int| 0 <= k < i && k < args.len() ==> args[k].is_some()
}

/// Induction over the scan: literal prefix in, accepted result out means
/// the whole argument list is literal.
pub proof fn scan_laws(
    args: Seq<Option<Seq<char>>>,
    i: int,
    count_str: Seq<char>,
    bytes: bool,
)
    requires
        0 <= i,
        literal_prefix(args, i),
    ensures
        headtail_scan(args, i, count_str, bytes).is_some() ==> args_are_literal(args),
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        assert forall |k: int| 0 <= k < args.len() implies args[k].is_some() by {
            assert(k < i);
        };
    } else {
        match args[i] {
            None => {
                assert(headtail_scan(args, i, count_str, bytes) == None);
            }
            Some(s) => {
                if s == seq!['-', 'n'] || s == seq!['-', 'c'] {
                    if i + 1 < args.len() {
                        match args[i + 1] {
                            None => {
                                assert(headtail_scan(args, i, count_str, bytes) == None);
                            }
                            Some(c) => {
                                assert(literal_prefix(args, i + 2));
                                scan_laws(args, i + 2, c, bytes || s == seq!['-', 'c']);
                            }
                        }
                    } else {
                        assert(literal_prefix(args, i + 1));
                        scan_laws(args, i + 1, count_str, bytes || s == seq!['-', 'c']);
                    }
                } else if s.len() > 1 && s[0] == '-' {
                    assert(literal_prefix(args, i + 1));
                    let rest: Seq<char> = s.subrange(1, s.len() as int);
                    if rest[0] == 'c' {
                        scan_laws(args, i + 1, rest.subrange(1, rest.len() as int), true);
                    } else {
                        scan_laws(args, i + 1, rest, bytes);
                    }
                } else {
                    assert(headtail_scan(args, i, count_str, bytes) == None);
                }
            }
        }
    }
}

/// An accepted head/tail has literal arguments only: the source's first
/// loop refuses any non-`IrExpr::Str` argument before reading the flags.
pub proof fn accepted_args_are_literal(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_head_tail_spec(args).is_some() ==> args_are_literal(args),
{
    scan_laws(args, 0, seq!['1', '0'], false);
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn accepted_pins() {
    // No flags: default 10 lines (`count_str` starts as "10").
    assert(try_lower_head_tail_spec(seq![]) == Some((false, Some(10)))) by (compute);

    // `-n N` and `-c N`.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq!['3'])])
        == Some((false, Some(3)))) by (compute);
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'c']), Some(seq!['5'])])
        == Some((true, Some(5)))) by (compute);

    // Attached forms: `-5` (lines) and `-c5` (bytes).
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', '5'])])
        == Some((false, Some(5)))) by (compute);
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'c', '5'])])
        == Some((true, Some(5)))) by (compute);

    // Leading zeros parse as the same value.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq!['0', '0', '7'])])
        == Some((false, Some(7)))) by (compute);

    // Flag order: bytes seen first is kept by a later `-n`.
    assert(try_lower_head_tail_spec(seq![
        Some(seq!['-', 'c', '5']), Some(seq!['-', 'n']), Some(seq!['2'])])
        == Some((true, Some(2)))) by (compute);

    // The i64 upper bound is accepted.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq![
        '9', '2', '2', '3', '3', '7', '2', '0', '3', '6', '8', '5', '4', '7', '7', '5', '8', '0', '7'])])
        == Some((false, Some(9223372036854775807)))) by (compute);

    // Quirk: a trailing `-n` / `-c` with no operand keeps the count.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n'])])
        == Some((false, Some(10)))) by (compute);
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'c'])])
        == Some((true, Some(10)))) by (compute);

    // Quirk: line-mode overflow is accepted with no integer count, so the
    // source keeps the count string in `TakeLines`.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq![
        '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9'])])
        == Some((false, None))) by (compute);
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn refusal_pins() {
    // A sign is not a plain digit (`tail -n +2`).
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq!['+', '2'])]) == None)
        by (compute);
    // Non-numeric and empty counts.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq!['x'])]) == None)
        by (compute);
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), Some(seq![])]) == None)
        by (compute);
    // A bare word operand keeps the command (`head -1 a b`).
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', '1']), Some(seq!['a'])]) == None)
        by (compute);
    // A lone "-" and unknown flags refuse.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-'])]) == None) by (compute);
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', '-'])]) == None) by (compute);
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n', 'c'])]) == None) by (compute);
    // Zero bytes is refused; zero lines falls through to the string fallback
    // in line mode (source: only `bytes` parses eagerly).
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'c']), Some(seq!['0'])]) == None)
        by (compute);
    // Byte-mode overflow refuses.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'c']), Some(seq![
        '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9', '9'])]) == None)
        by (compute);
    // Any non-literal argument refuses.
    assert(try_lower_head_tail_spec(seq![Some(seq!['-', 'n']), None]) == None) by (compute);
    assert(try_lower_head_tail_spec(seq![None]) == None) by (compute);
}

fn main() {}

} // verus!
