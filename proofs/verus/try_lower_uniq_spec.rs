// PROOF OF THE REAL `try_lower_uniq` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_uniq` decides whether a `uniq ARGS` stage can lower to the
// `UniqLines` node (`sh2perl/src/transforms/text_ops.rs::try_lower_uniq`).
//
// The source scans a literal string list left to right:
//
//   - every argument it reads must be a literal string (`IrExpr::Str`);
//     any other expression refuses at once.
//   - `-c` sets count.
//   - `-s N`: the next argument must exist and be a literal string; an
//     operand that starts with `-` refuses (GNU getopt rejects it:
//     `if n.starts_with('-') { return None }`); `N.parse::<i64>()` must
//     succeed, and the parsed value must not be negative
//     (`skip = N.parse::<i64>().ok()?; if skip < 0 { return None }`).
//     The parsed value replaces `skip`. `i` advances over the operand.
//   - a combined form starting with `-` and longer than 2 characters
//     (`-cs3`, `-d`, ...) refuses; `-d` and `-u` are filters, not flags.
//   - anything else is a file operand and refuses.
//
// `parse::<i64>` is unfolded over `Seq<char>` (`parse_signed_i64`): an
// optional leading `+` or `-`, then one or more ASCII digits, with the
// exact i64 magnitude bounds (9223372036854775807 positive,
// 9223372036854775808 negative). Rust's parser accepts a leading `+`,
// which is pinned as accepted (`+3` parses as 3). An operand starting
// with `-` is refused before parsing, so `-0` and negative values refuse.
//
// NOT MODELLED: the IR extraction itself beyond "literal string or None"
// (the `IrExpr::Str` match is stated as the `Option<Seq<char>>` input)
// and the `UniqLines` node construction. The parser's decision is what
// this spec owns.

use vstd::prelude::*;

verus! {

// ── shared ASCII / integer primitives ────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Rust `i64::parse` magnitude after the first digit, starting at `i`.
/// `neg` selects the i64 range bound; the value is returned as
/// `(neg, magnitude)` so no `i64` arithmetic is needed in the spec.
pub open spec fn parse_mag_from(s: Seq<char>, i: int, neg: bool, acc: nat) -> Option<(bool, nat)>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some((neg, acc))
    } else if !digit(s[i]) {
        None
    } else {
        let a: nat = (acc * 10 + digit_val(s[i])) as nat;
        let lim: nat = if neg { 9223372036854775808 } else { 9223372036854775807 };
        if a > lim {
            None
        } else {
            parse_mag_from(s, i + 1, neg, a)
        }
    }
}

/// Rust `i64::from_str` over a `Seq<char>`: optional sign, one or more
/// ASCII digits, exact range. Returns `(is_negative, magnitude)`.
pub open spec fn parse_signed_i64(s: Seq<char>) -> Option<(bool, nat)> {
    if s.len() == 0 {
        None
    } else if s[0] == '+' || s[0] == '-' {
        if s.len() > 1 && digit(s[1]) {
            parse_mag_from(s, 2, s[0] == '-', digit_val(s[1]))
        } else {
            None
        }
    } else if digit(s[0]) {
        parse_mag_from(s, 1, false, digit_val(s[0]))
    } else {
        None
    }
}

// ── the try_lower_uniq decision ──────────────────────────────────────

/// Result pair: (count, skip).
pub type UniqCfg = (bool, nat);

/// The source's `while i < args.len()` loop, with the accumulators as
/// parameters. Each literal argument is `Some(s)`; a non-literal IR
/// expression is `None` and refuses.
pub open spec fn uniq_scan(
    args: Seq<Option<Seq<char>>>,
    i: int,
    count: bool,
    skip: nat,
) -> Option<UniqCfg>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        Some((count, skip))
    } else {
        match args[i] {
            None => None,
            Some(s) => {
                if s == seq!['-', 'c'] {
                    uniq_scan(args, i + 1, true, skip)
                } else if s == seq!['-', 's'] {
                    if i + 1 >= args.len() {
                        None
                    } else {
                        match args[i + 1] {
                            None => None,
                            Some(n) => if n.len() > 0 && n[0] == '-' {
                                None // `if n.starts_with('-') { return None }`
                            } else {
                                match parse_signed_i64(n) {
                                    None => None,
                                    Some(p) => {
                                        let neg: bool = p.0;
                                        let mag: nat = p.1;
                                        // `if skip < 0 { return None }`
                                        if neg && mag != 0 {
                                            None
                                        } else {
                                            uniq_scan(args, i + 2, count, mag)
                                        }
                                    }
                                }
                            },
                        }
                    }
                } else if s.len() > 2 && s[0] == '-' {
                    None // a combined form such as `-cs3`: not accepted
                } else {
                    None // a file operand or any other flag
                }
            }
        }
    }
}

pub open spec fn try_lower_uniq_spec(args: Seq<Option<Seq<char>>>) -> Option<UniqCfg> {
    uniq_scan(args, 0, false, 0)
}


// ── general law ──────────────────────────────────────────────────────

/// Every argument of the list is a literal string.
pub open spec fn args_are_literal(args: Seq<Option<Seq<char>>>) -> bool {
    forall |k: int| 0 <= k < args.len() ==> args[k].is_some()
}

/// Every argument before position `i` is a literal string.
pub open spec fn literal_prefix(args: Seq<Option<Seq<char>>>, i: int) -> bool {
    forall |k: int| 0 <= k < i && k < args.len() ==> args[k].is_some()
}

/// Induction over the scan: if the incoming arguments are literal, then
/// any accepted result means the whole list is literal.
pub proof fn scan_laws(
    args: Seq<Option<Seq<char>>>,
    i: int,
    count: bool,
    skip: nat,
)
    requires
        0 <= i,
        literal_prefix(args, i),
    ensures
        uniq_scan(args, i, count, skip).is_some() ==> args_are_literal(args),
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        assert forall |k: int| 0 <= k < args.len() implies args[k].is_some() by {
            assert(k < i);
        };
    } else {
        match args[i] {
            None => {
                assert(uniq_scan(args, i, count, skip) == None);
            }
            Some(s) => {
                if s == seq!['-', 'c'] {
                    assert(literal_prefix(args, i + 1));
                    scan_laws(args, i + 1, true, skip);
                } else if s == seq!['-', 's'] {
                    if i + 1 < args.len() {
                        match args[i + 1] {
                            None => {
                                assert(uniq_scan(args, i, count, skip) == None);
                            }
                            Some(n) => {
                                if n.len() > 0 && n[0] == '-' {
                                    assert(uniq_scan(args, i, count, skip) == None);
                                } else {
                                    match parse_signed_i64(n) {
                                        None => {
                                            assert(uniq_scan(args, i, count, skip) == None);
                                        }
                                        Some(p) => {
                                            if p.0 && p.1 != 0 {
                                                assert(uniq_scan(args, i, count, skip) == None);
                                            } else {
                                                assert(literal_prefix(args, i + 2));
                                                scan_laws(args, i + 2, count, p.1);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        assert(uniq_scan(args, i, count, skip) == None);
                    }
                } else if s.len() > 2 && s[0] == '-' {
                    assert(uniq_scan(args, i, count, skip) == None);
                } else {
                    assert(uniq_scan(args, i, count, skip) == None);
                }
            }
        }
    }
}

/// An accepted uniq has literal arguments only: the source's first loop
/// refuses any non-`IrExpr::Str` argument before reading the flags.
pub proof fn accepted_args_are_literal(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_uniq_spec(args).is_some() ==> args_are_literal(args),
{
    scan_laws(args, 0, false, 0);
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    // No flags: pass every line through unchanged.
    assert(try_lower_uniq_spec(seq![]) == Some((false, 0))) by (compute);

    // `-c`: prefix the run length.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 'c'])])
        == Some((true, 0))) by (compute);

    // `-s N`: skip N characters when comparing.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 's']), Some(seq!['3'])])
        == Some((false, 3))) by (compute);
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 's']), Some(seq!['0'])])
        == Some((false, 0))) by (compute);
    // Leading zeros parse as the same value.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 's']), Some(seq!['0', '0', '7'])])
        == Some((false, 7))) by (compute);
    // Rust's i64 parser accepts a leading `+`.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 's']), Some(seq!['+', '3'])])
        == Some((false, 3))) by (compute);
    // The i64 upper bound itself is accepted.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 's']), Some(seq![
        '9', '2', '2', '3', '3', '7', '2', '0', '3', '6', '8', '5', '4', '7', '7', '5', '8', '0', '7'])])
        == Some((false, 9223372036854775807))) by (compute);

    // `-c` and `-s` together, in either order.
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 'c']), Some(seq!['-', 's']), Some(seq!['5'])])
        == Some((true, 5))) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq!['5']), Some(seq!['-', 'c'])])
        == Some((true, 5))) by (compute);

    // A later `-s` overwrites the earlier skip.
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq!['1']),
        Some(seq!['-', 's']), Some(seq!['4'])])
        == Some((false, 4))) by (compute);
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    // A non-literal argument refuses wherever it appears.
    assert(try_lower_uniq_spec(seq![None]).is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 'c']), None]).is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), None]).is_none()) by (compute);

    // A file operand or any non-flag refuses.
    assert(try_lower_uniq_spec(seq![Some(seq!['f'])]).is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 'c']), Some(seq!['f'])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![Some(seq![])]).is_none()) by (compute);

    // Filters and combined forms refuse: `-d`, `-u`, `-cs3`, `-s5`, `-`.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 'd'])]).is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 'u'])]).is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 'c', 's', '3'])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's', '5'])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![Some(seq!['-'])]).is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 'x'])]).is_none()) by (compute);

    // `-s` refuses a missing operand.
    assert(try_lower_uniq_spec(seq![Some(seq!['-', 's'])]).is_none()) by (compute);

    // `-s N` refuses a negative value, a non-number, an empty string, a
    // lone sign, whitespace, and a value above i64::MAX.
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq!['-', '3'])])
        .is_none()) by (compute);
    // A leading-dash operand refuses even when it parses as zero.
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq!['-', '0'])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq!['a', 'b', 'c'])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq![])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq!['+'])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq![' '])])
        .is_none()) by (compute);
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq![
            '9', '2', '2', '3', '3', '7', '2', '0', '3', '6', '8', '5', '4', '7', '7', '5', '8', '0', '8'])])
        .is_none()) by (compute);
    // The negative i64 minimum is negative, so `skip < 0` refuses it.
    assert(try_lower_uniq_spec(seq![
        Some(seq!['-', 's']), Some(seq![
            '-', '9', '2', '2', '3', '3', '7', '2', '0', '3', '6', '8', '5', '4', '7', '7', '5', '8', '0', '8'])])
        .is_none()) by (compute);
}

fn main() {}

} // verus!
