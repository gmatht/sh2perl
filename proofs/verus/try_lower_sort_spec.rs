// PROOF OF THE REAL `try_lower_sort` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_sort` decides whether a `sort ARGS` stage can lower to the
// `SortLines` node (`sh2perl/src/transforms/text_ops.rs::try_lower_sort`).
//
// The source scans a literal string list left to right:
//
//   - every argument must be a literal string (`IrExpr::Str`); any other
//     expression refuses at once.
//   - `-n` numeric, `-r` reverse, `-u` unique, `-f` case-insensitive.
//   - `-t X`: the next argument must exist and be exactly one character
//     (`chars().count() == 1`); anything else refuses; `sep = X`.
//   - `-kREST` (length > 2): REST must be all ASCII digits and parse as
//     `u32`; zero refuses; a value that overflows `u32` also refuses
//     (`let Some(n) = s[2..].parse::<u32>().ok() else { return None }`);
//     any non-digit REFUSES.
//   - a combined short flag (`-nr`, `-fu`, ...): every char after `-`
//     must be one of `n r u f`; anything else refuses.
//   - any other argument (a file operand, `-`, `-x`, `--long`, `-k` with
//     no digits) refuses.
//   - the scan ends with `field` requiring `sep`: a field key without a
//     separator refuses (the node sorts by the default blank-run rule,
//     which is a different transform); with no field the key is the
//     whole line.
//
// `parse::<u32>` is unfolded over `Seq<char>` (`parse_u32`), so the model
// makes no unstated parser assumption.
//
// NOT MODELLED: the IR extraction itself beyond "literal string or None"
// (the `IrExpr::Str` match is stated as the `Option<Seq<char>>` input),
// `to_string()` allocation, and the final key string formatting
// (`format!("{sep}{n}")`, decimal rendering of the u32). The parser's
// decision is what this spec owns.

use vstd::prelude::*;

verus! {

// ── shared ASCII / integer primitives ────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Rust `u32::parse` over an all-digit string starting at `i`.
pub open spec fn parse_u32_from(s: Seq<char>, i: int, acc: nat) -> Option<nat>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(acc)
    } else if !digit(s[i]) {
        None
    } else {
        let a: nat = (acc * 10 + digit_val(s[i])) as nat;
        if a > 4294967295 {
            None
        } else {
            parse_u32_from(s, i + 1, a)
        }
    }
}

pub open spec fn parse_u32(s: Seq<char>) -> Option<nat> {
    parse_u32_from(s, 0, 0)
}

/// Every character of `s` at or after `i` is an ASCII digit.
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

// ── the try_lower_sort decision ──────────────────────────────────────

/// Result tuple: (numeric, reverse, unique, ignore_case, sep, field).
pub type SortCfg = (bool, bool, bool, bool, Option<char>, Option<nat>);

/// Apply one combined short-flag string starting at index `i` (the chars
/// after the leading `-`). Returns the updated flags, or `None` on an
/// unknown character.
pub open spec fn apply_short_flags(
    s: Seq<char>,
    i: int,
    numeric: bool,
    reverse: bool,
    unique: bool,
    ignore_case: bool,
) -> Option<(bool, bool, bool, bool)>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some((numeric, reverse, unique, ignore_case))
    } else if s[i] == 'n' {
        apply_short_flags(s, i + 1, true, reverse, unique, ignore_case)
    } else if s[i] == 'r' {
        apply_short_flags(s, i + 1, numeric, true, unique, ignore_case)
    } else if s[i] == 'u' {
        apply_short_flags(s, i + 1, numeric, reverse, true, ignore_case)
    } else if s[i] == 'f' {
        apply_short_flags(s, i + 1, numeric, reverse, unique, true)
    } else {
        None
    }
}

/// The source's `while i < strs.len()` loop, with the accumulators as
/// parameters. Each literal argument is `Some(s)`; a non-literal IR
/// expression is `None` and refuses.
pub open spec fn sort_scan(
    args: Seq<Option<Seq<char>>>,
    i: int,
    numeric: bool,
    reverse: bool,
    unique: bool,
    ignore_case: bool,
    sep: Option<char>,
    field: Option<nat>,
) -> Option<SortCfg>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        match (field, sep) {
            (None, _) => Some((numeric, reverse, unique, ignore_case, sep, field)),
            (Some(n), Some(c)) => Some((numeric, reverse, unique, ignore_case, Some(c), Some(n))),
            (Some(_), None) => None,
        }
    } else {
        match args[i] {
            None => None,
            Some(s) => {
                if s == seq!['-', 'n'] {
                    sort_scan(args, i + 1, true, reverse, unique, ignore_case, sep, field)
                } else if s == seq!['-', 'r'] {
                    sort_scan(args, i + 1, numeric, true, unique, ignore_case, sep, field)
                } else if s == seq!['-', 'u'] {
                    sort_scan(args, i + 1, numeric, reverse, true, ignore_case, sep, field)
                } else if s == seq!['-', 'f'] {
                    sort_scan(args, i + 1, numeric, reverse, unique, true, sep, field)
                } else if s == seq!['-', 't'] && i + 1 < args.len() {
                    match args[i + 1] {
                        None => None,
                        Some(v) => if v.len() == 1 {
                            sort_scan(args, i + 2, numeric, reverse, unique, ignore_case,
                                Some(v[0]), field)
                        } else {
                            None
                        },
                    }
                } else if s.len() > 2 && s[0] == '-' && s[1] == 'k' {
                    if !all_digits_from(s, 2) {
                        None
                    } else {
                        match parse_u32_from(s, 2, 0) {
                            Some(n) => if n == 0 {
                                None
                            } else {
                                sort_scan(args, i + 1, numeric, reverse, unique,
                                    ignore_case, sep, Some(n))
                            },
                            // `parse().ok()` on overflow is None: refused.
                            None => None,
                        }
                    }
                } else if s.len() > 1 && s[0] == '-' {
                    match apply_short_flags(s, 1, numeric, reverse, unique, ignore_case) {
                        Some(f) => sort_scan(args, i + 1, f.0, f.1, f.2, f.3, sep, field),
                        None => None,
                    }
                } else {
                    None // a file operand: not a pure text transform
                }
            }
        }
    }
}

pub open spec fn try_lower_sort_spec(args: Seq<Option<Seq<char>>>) -> Option<SortCfg> {
    sort_scan(args, 0, false, false, false, false, None, None)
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
    numeric: bool,
    reverse: bool,
    unique: bool,
    ignore_case: bool,
    sep: Option<char>,
    field: Option<nat>,
)
    requires
        0 <= i,
        literal_prefix(args, i),
    ensures
        sort_scan(args, i, numeric, reverse, unique, ignore_case, sep, field).is_some()
            ==> args_are_literal(args),
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        assert forall |k: int| 0 <= k < args.len() implies args[k].is_some() by {
            assert(k < i);
        };
    } else {
        match args[i] {
            None => {
                assert(sort_scan(args, i, numeric, reverse, unique, ignore_case, sep, field)
                    == None);
            }
            Some(s) => {
                if s == seq!['-', 'n'] {
                    assert(literal_prefix(args, i + 1));
                    scan_laws(args, i + 1, true, reverse, unique, ignore_case, sep, field);
                } else if s == seq!['-', 'r'] {
                    assert(literal_prefix(args, i + 1));
                    scan_laws(args, i + 1, numeric, true, unique, ignore_case, sep, field);
                } else if s == seq!['-', 'u'] {
                    assert(literal_prefix(args, i + 1));
                    scan_laws(args, i + 1, numeric, reverse, true, ignore_case, sep, field);
                } else if s == seq!['-', 'f'] {
                    assert(literal_prefix(args, i + 1));
                    scan_laws(args, i + 1, numeric, reverse, unique, true, sep, field);
                } else if s == seq!['-', 't'] && i + 1 < args.len() {
                    match args[i + 1] {
                        None => {
                            assert(sort_scan(args, i, numeric, reverse, unique, ignore_case,
                                sep, field) == None);
                        }
                        Some(v) => {
                            if v.len() == 1 {
                                assert(literal_prefix(args, i + 2));
                                scan_laws(args, i + 2, numeric, reverse, unique, ignore_case,
                                    Some(v[0]), field);
                            } else {
                                assert(sort_scan(args, i, numeric, reverse, unique, ignore_case,
                                    sep, field) == None);
                            }
                        }
                    }
                } else if s.len() > 2 && s[0] == '-' && s[1] == 'k' {
                    assert(literal_prefix(args, i + 1));
                    if all_digits_from(s, 2) {
                        match parse_u32_from(s, 2, 0) {
                            Some(n) => if n == 0 {
                                assert(sort_scan(args, i, numeric, reverse, unique, ignore_case,
                                    sep, field) == None);
                            } else {
                                scan_laws(args, i + 1, numeric, reverse, unique, ignore_case,
                                    sep, Some(n));
                            },
                            None => {
                                assert(sort_scan(args, i, numeric, reverse, unique, ignore_case,
                                    sep, field) == None);
                            }
                        }
                    } else {
                        assert(sort_scan(args, i, numeric, reverse, unique, ignore_case,
                            sep, field) == None);
                    }
                } else if s.len() > 1 && s[0] == '-' {
                    match apply_short_flags(s, 1, numeric, reverse, unique, ignore_case) {
                        Some(f) => {
                            assert(literal_prefix(args, i + 1));
                            scan_laws(args, i + 1, f.0, f.1, f.2, f.3, sep, field);
                        }
                        None => {
                            assert(sort_scan(args, i, numeric, reverse, unique, ignore_case,
                                sep, field) == None);
                        }
                    }
                } else {
                    assert(sort_scan(args, i, numeric, reverse, unique, ignore_case, sep, field)
                        == None);
                }
            }
        }
    }
}

/// An accepted sort has literal arguments only: the source's first loop
/// refuses any non-`IrExpr::Str` argument before reading the flags.
pub proof fn accepted_args_are_literal(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_sort_spec(args).is_some() ==> args_are_literal(args),
{
    scan_laws(args, 0, false, false, false, false, None, None);
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    // No flags: whole-line sort.
    assert(try_lower_sort_spec(seq![])
        == Some((false, false, false, false, None, None))) by (compute);

    // Each single long-ish exact flag.
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'n'])])
        == Some((true, false, false, false, None, None))) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'r'])])
        == Some((false, true, false, false, None, None))) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'u'])])
        == Some((false, false, true, false, None, None))) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'f'])])
        == Some((false, false, false, true, None, None))) by (compute);

    // Combined short flags: every char accepted, order independent.
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'n', 'r', 'u', 'f'])])
        == Some((true, true, true, true, None, None))) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'f', 'r'])])
        == Some((false, true, false, true, None, None))) by (compute);

    // `-t X`: one-character separator, then more flags.
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![','])])
        == Some((false, false, false, false, Some(','), None))) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'n']), Some(seq!['-', 't']), Some(seq![':'])])
        == Some((true, false, false, false, Some(':'), None))) by (compute);

    // `-k N` with a separator: the field value is kept.
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'k', '2']), Some(seq!['-', 't']), Some(seq![','])])
        == Some((false, false, false, false, Some(','), Some(2)))) by (compute);
    // Leading zeros parse as the same u32.
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',']), Some(seq!['-', 'k', '0', '7'])])
        == Some((false, false, false, false, Some(','), Some(7)))) by (compute);
    // A later `-k` overwrites the earlier field.
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'k', '1']), Some(seq!['-', 'k', '3']),
        Some(seq!['-', 't']), Some(seq![','])])
        == Some((false, false, false, false, Some(','), Some(3)))) by (compute);

    // The u32 upper bound itself is accepted.
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'k', '4', '2', '9', '4', '9', '6', '7', '2', '9', '5']),
        Some(seq!['-', 't']), Some(seq![','])])
        == Some((false, false, false, false, Some(','), Some(4294967295)))) by (compute);
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    // A non-literal argument refuses wherever it appears.
    assert(try_lower_sort_spec(seq![None]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'n']), None]).is_none()) by (compute);

    // A file operand or an empty argument refuses.
    assert(try_lower_sort_spec(seq![Some(seq!['f'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'n']), Some(seq!['f'])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq![])]).is_none()) by (compute);

    // `-t` refuses a missing operand, an empty separator, or 2+ chars.
    assert(try_lower_sort_spec(seq![Some(seq!['-', 't'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',', ','])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), None]).is_none()) by (compute);

    // `-k` needs at least one digit; zero is refused; a field key with
    // no separator is refused.
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'k'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',']), Some(seq!['-', 'k'])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',']), Some(seq!['-', 'k', '0'])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',']), Some(seq!['-', 'k', '0', '0'])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'k', '2'])]).is_none()) by (compute);
    // A non-digit after `-k` refuses (it is not the overflow path).
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',']), Some(seq!['-', 'k', '1', ',', '2'])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 't']), Some(seq![',']), Some(seq!['-', 'k', '-', '1'])])
        .is_none()) by (compute);
    // `-k` numeric overflow refuses, with or without a separator and
    // even after an earlier valid field.
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'k', '4', '2', '9', '4', '9', '6', '7', '2', '9', '6']),
        Some(seq!['-', 't']), Some(seq![','])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', 'k', '1']),
        Some(seq!['-', 'k', '4', '2', '9', '4', '9', '6', '7', '2', '9', '6'])])
        .is_none()) by (compute);

    // Unknown flags: lone dash, unknown short, unknown combined, long
    // option, and `-k`/`-t` inside a combined cluster.
    assert(try_lower_sort_spec(seq![Some(seq!['-'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'x'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'n', 'x'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![
        Some(seq!['-', '-', 'l', 'o', 'n', 'g'])])
        .is_none()) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'n', 't'])]).is_none()) by (compute);
    assert(try_lower_sort_spec(seq![Some(seq!['-', 'n', 'k', '2'])]).is_none()) by (compute);
}

fn main() {}

} // verus!
