// PROOF OF THE REAL `parse_find_args` — sh2perl/src/transforms/text_ops.rs
//
// `parse_find_args` reads the argument list of the `find ARGS | wc -l`
// lowering (and of `$(find ARGS | wc -l)`) into the four fields the
// `WalkDir` node carries: one path, an optional `-type f|d`, an optional
// `-maxdepth N`, and an optional single `-name GLOB`.
//
// The source scans a literal string list left to right:
//
//   - every argument must be a literal string (`IrExpr::Str` or a
//     one-part literal `Interpolate`); any other expression refuses.
//   - `-maxdepth N`: the next argument must exist and parse as `i64`
//     (Rust `parse::<i64>`: optional sign, ASCII digits, exact range);
//     a later `-maxdepth` overwrites the earlier value.
//   - `-type T`: the next argument must exist and be exactly `f` or `d`;
//     anything else refuses; a later `-type` overwrites the earlier value.
//   - `-name G`: the next argument must exist. A second `-name` refuses
//     (GNU `find` gives implicit `-o`, which the node does not model).
//   - any other argument that starts with `-` refuses (unknown flag).
//   - any other argument is the path; a second one refuses (multi-path
//     falls back to the original command).
//   - the scan ends with `path?`: no path at all refuses.
//
// `parse::<i64>` is unfolded over `Seq<char>` (`parse_i64`, the same
// spelling as `text_ops_decisions_spec.rs`), so the model makes no
// unstated parser assumption.
//
// NOT MODELLED: the IR extraction itself beyond "literal string or None"
// (the `IrExpr::Str` / one-part `Interpolate` match is stated as the
// `Option<Seq<char>>` input), `to_string()` allocation, and the
// `WalkDir` node's runtime matching semantics (glob/fnmatch behaviour).
// The parser's decision is what this spec owns.

use vstd::prelude::*;

verus! {

// ── shared ASCII / integer primitives (mirroring text_ops_decisions_spec) ─

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Rust `i64::parse` magnitude: one or more decimal digits that fit the
/// requested bound. `parse_i64` checks the sign and the bound.
pub open spec fn parse_mag(s: Seq<char>, i: int, acc: nat) -> Option<nat>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(acc)
    } else if !digit(s[i]) {
        None
    } else {
        let a: nat = (acc * 10 + digit_val(s[i])) as nat;
        if a > 9223372036854775808 {
            None
        } else {
            parse_mag(s, i + 1, a)
        }
    }
}

/// `s.parse::<i64>().ok()` over the slice starting at `start`: optional
/// '+'/'-', at least one ASCII digit, and the value in i64 range.
pub open spec fn parse_i64_from(s: Seq<char>, start: int) -> Option<int> {
    if start >= s.len() {
        None
    } else if s[start] == '+' {
        if start + 1 >= s.len() {
            None
        } else {
            match parse_mag(s, start + 1, 0) {
                Some(m) => if m <= 9223372036854775807 { Some(m as int) } else { None },
                None => None,
            }
        }
    } else if s[start] == '-' {
        if start + 1 >= s.len() {
            None
        } else {
            match parse_mag(s, start + 1, 0) {
                Some(m) => if m <= 9223372036854775808 { Some(-(m as int)) } else { None },
                None => None,
            }
        }
    } else {
        match parse_mag(s, start, 0) {
            Some(m) => if m <= 9223372036854775807 { Some(m as int) } else { None },
            None => None,
        }
    }
}

pub open spec fn parse_i64(s: Seq<char>) -> Option<int> {
    parse_i64_from(s, 0)
}

// ── the parse_find_args decision ─────────────────────────────────────

pub open spec fn is_dash_flag(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '-'
}

pub open spec fn maxdepth_kw() -> Seq<char> { seq!['-','m','a','x','d','e','p','t','h'] }
pub open spec fn type_kw() -> Seq<char> { seq!['-','t','y','p','e'] }
pub open spec fn name_kw() -> Seq<char> { seq!['-','n','a','m','e'] }
pub open spec fn type_f() -> Seq<char> { seq!['f'] }
pub open spec fn type_d() -> Seq<char> { seq!['d'] }

/// Result tuple: (path, -type, -maxdepth, -name).
pub type FindArgs = (Seq<char>, Option<Seq<char>>, Option<int>, Option<Seq<char>>);

/// The source's `while i < strs.len()` loop, with the accumulators as
/// parameters. A literal argument is `Some(s)`; a non-literal IR
/// expression is `None` and refuses at once.
pub open spec fn find_scan(
    args: Seq<Option<Seq<char>>>,
    i: int,
    path: Option<Seq<char>>,
    tf: Option<Seq<char>>,
    md: Option<int>,
    nf: Option<Seq<char>>,
) -> Option<FindArgs>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        match path {
            Some(p) => Some((p, tf, md, nf)),
            None => None,
        }
    } else {
        match args[i] {
            None => None,
            Some(s) => {
                if s == maxdepth_kw() {
                    if i + 1 >= args.len() {
                        None
                    } else {
                        match args[i + 1] {
                            None => None,
                            Some(v) => match parse_i64(v) {
                                Some(n) => find_scan(args, i + 2, path, tf, Some(n), nf),
                                None => None,
                            },
                        }
                    }
                } else if s == type_kw() {
                    if i + 1 >= args.len() {
                        None
                    } else {
                        match args[i + 1] {
                            Some(v) => if v == type_f() || v == type_d() {
                                find_scan(args, i + 2, path, Some(v), md, nf)
                            } else {
                                None
                            },
                            None => None,
                        }
                    }
                } else if s == name_kw() {
                    match nf {
                        Some(_) => None,
                        None => if i + 1 >= args.len() {
                            None
                        } else {
                            match args[i + 1] {
                                Some(v) => find_scan(args, i + 2, path, tf, md, Some(v)),
                                None => None,
                            }
                        },
                    }
                } else if is_dash_flag(s) {
                    None
                } else {
                    match path {
                        Some(_) => None,
                        None => find_scan(args, i + 1, Some(s), tf, md, nf),
                    }
                }
            }
        }
    }
}

pub open spec fn parse_find_args_spec(args: Seq<Option<Seq<char>>>) -> Option<FindArgs> {
    find_scan(args, 0, None, None, None, None)
}

// ── general law: an accepted path really is one of the arguments ─────

/// The incoming accumulator `path` came from an earlier argument
/// (position < i), whenever it is set.
pub open spec fn path_from_args(args: Seq<Option<Seq<char>>>, i: int, path: Option<Seq<char>>) -> bool {
    match path {
        Some(p) => exists |k: int| 0 <= k < i && k < args.len() && args[k] == Some(p),
        None => true,
    }
}

/// Weakening of the invariant as the scan moves forward.
pub proof fn path_from_args_mono(args: Seq<Option<Seq<char>>>, i: int, j: int, path: Option<Seq<char>>)
    requires
        i <= j,
        path_from_args(args, i, path),
    ensures
        path_from_args(args, j, path),
{
    match path {
        Some(p) => {
            assert(exists |k: int| 0 <= k < i && k < args.len() && args[k] == Some(p));
            let k = choose |k: int| 0 <= k < i && k < args.len() && args[k] == Some(p);
            assert(0 <= k < j && k < args.len() && args[k] == Some(p));
        }
        None => {}
    }
}

/// Induction invariant for the scan: if the incoming `path` came from an
/// earlier argument, then any accepted result's path comes from some
/// argument of the list.
pub proof fn scan_path_is_an_arg(
    args: Seq<Option<Seq<char>>>,
    i: int,
    path: Option<Seq<char>>,
    tf: Option<Seq<char>>,
    md: Option<int>,
    nf: Option<Seq<char>>,
)
    requires
        0 <= i,
        path_from_args(args, i, path),
    ensures
        forall |r: FindArgs|
            find_scan(args, i, path, tf, md, nf) == Some(r) ==>
                exists |k: int| 0 <= k < args.len() && args[k] == Some(r.0),
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        // The base case returns Some only when `path` is Some; the invariant
        // then places its value in an earlier argument.
        match path {
            Some(p) => {
                assert(path == Some(p));
                assert(path_from_args(args, i, path));
                assert(exists |k: int| 0 <= k < i && k < args.len() && args[k] == Some(p));
                let k = choose |k: int| 0 <= k < i && k < args.len() && args[k] == Some(p);
                assert(0 <= k < args.len() && args[k] == Some(p));
                assert forall |r: FindArgs|
                    find_scan(args, i, path, tf, md, nf) == Some(r) implies
                        exists |m: int| 0 <= m < args.len() && args[m] == Some(r.0)
                by {
                    assert(find_scan(args, i, path, tf, md, nf)
                        == Some((p, tf, md, nf)));
                    assert(r == (p, tf, md, nf));
                    assert(args[k] == Some(r.0));
                };
            }
            None => {}
        }
    } else {
        match args[i] {
            None => {}
            Some(s) => {
                if s == maxdepth_kw() {
                    if i + 1 < args.len() {
                        match args[i + 1] {
                            None => {}
                            Some(v) => match parse_i64(v) {
                                Some(n) => {
                                    path_from_args_mono(args, i, i + 2, path);
                                    scan_path_is_an_arg(args, i + 2, path, tf, Some(n), nf);
                                }
                                None => {}
                            },
                        }
                    }
                } else if s == type_kw() {
                    if i + 1 < args.len() {
                        match args[i + 1] {
                            Some(v) => if v == type_f() || v == type_d() {
                                path_from_args_mono(args, i, i + 2, path);
                                scan_path_is_an_arg(args, i + 2, path, Some(v), md, nf);
                            }
                            None => {}
                        }
                    }
                } else if s == name_kw() {
                    match nf {
                        Some(_) => {}
                        None => if i + 1 < args.len() {
                            match args[i + 1] {
                                Some(v) => {
                                    path_from_args_mono(args, i, i + 2, path);
                                    scan_path_is_an_arg(args, i + 2, path, tf, md, Some(v));
                                }
                                None => {}
                            }
                        },
                    }
                } else if is_dash_flag(s) {
                } else {
                    match path {
                        Some(_) => {}
                        None => {
                            assert(path_from_args(args, i + 1, Some(s))) by {
                                assert(0 <= i < i + 1 && i < args.len() && args[i] == Some(s));
                            };
                            scan_path_is_an_arg(args, i + 1, Some(s), tf, md, nf);
                        }
                    }
                }
            }
        }
    }
}

pub proof fn accepted_path_is_an_arg(args: Seq<Option<Seq<char>>>)
    ensures
        forall |r: FindArgs|
            parse_find_args_spec(args) == Some(r) ==>
                exists |k: int| 0 <= k < args.len() && args[k] == Some(r.0),
{
    scan_path_is_an_arg(args, 0, None, None, None, None);
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn find_pins() {
    // A lone path: the minimum accepted command.
    assert(parse_find_args_spec(seq![Some(seq!['.'])])
        == Some((seq!['.'], None, None, None))) by (compute);

    // The full shape in the source's own order.
    assert(parse_find_args_spec(seq![
        Some(seq!['.']),
        Some(maxdepth_kw()), Some(seq!['2']),
        Some(type_kw()), Some(seq!['f']),
        Some(name_kw()), Some(seq!['*','.','r','s'])])
        == Some((seq!['.'], Some(seq!['f']), Some(2int), Some(seq!['*','.','r','s'])))) by (compute);

    // Flags before the path are accepted: path is just the first non-flag.
    assert(parse_find_args_spec(seq![
        Some(type_kw()), Some(seq!['d']), Some(seq!['.'])])
        == Some((seq!['.'], Some(seq!['d']), None, None))) by (compute);

    // `-type` accepts the two forms the node carries.
    assert(parse_find_args_spec(seq![Some(seq!['.']), Some(type_kw()), Some(seq!['f'])])
        == Some((seq!['.'], Some(seq!['f']), None, None))) by (compute);
    assert(parse_find_args_spec(seq![Some(seq!['.']), Some(type_kw()), Some(seq!['d'])])
        == Some((seq!['.'], Some(seq!['d']), None, None))) by (compute);

    // A later `-maxdepth` overwrites the earlier one (source: `md = Some(v)`).
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['1']),
        Some(maxdepth_kw()), Some(seq!['2'])])
        == Some((seq!['.'], None, Some(2int), None))) by (compute);

    // A later `-type` overwrites the earlier one.
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['f']),
        Some(type_kw()), Some(seq!['d'])])
        == Some((seq!['.'], Some(seq!['d']), None, None))) by (compute);

    // `i64::parse` accepts a sign and the exact range: `-1` and `+5` are
    // numbers (the parser itself does not clamp the depth).
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['-','1'])])
        == Some((seq!['.'], None, Some(-1int), None))) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['+','5'])])
        == Some((seq!['.'], None, Some(5int), None))) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['0'])])
        == Some((seq!['.'], None, Some(0int), None))) by (compute);
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    // No path at all.
    assert(parse_find_args_spec(seq![]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![Some(type_kw()), Some(seq!['f'])]).is_none()) by (compute);

    // Missing operands.
    assert(parse_find_args_spec(seq![Some(seq!['.']), Some(maxdepth_kw())]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![Some(seq!['.']), Some(type_kw())]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![Some(seq!['.']), Some(name_kw())]).is_none()) by (compute);

    // Non-numeric or malformed `-maxdepth`.
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['x'])]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['2','x'])]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq![])]).is_none()) by (compute);

    // `-type` accepts only `f` and `d`.
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['l'])]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['f','d'])]).is_none()) by (compute);

    // A second `-name` refuses (implicit -o semantics are not lowered).
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(name_kw()), Some(seq!['a']),
        Some(name_kw()), Some(seq!['b'])]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(name_kw()), Some(seq!['a']),
        Some(name_kw())]).is_none()) by (compute);

    // An unknown flag, a lone dash, or a dash-leading first argument.
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(seq!['-','p','r','i','n','t'])]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![Some(seq!['-'])]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![Some(seq!['-','f','o','o'])]).is_none()) by (compute);

    // A second path refuses (multi-path falls back).
    assert(parse_find_args_spec(seq![
        Some(seq!['a']), Some(seq!['b'])]).is_none()) by (compute);

    // A non-literal argument refuses wherever it appears.
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['f']), None]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(type_kw()), None]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), None]).is_none()) by (compute);
    assert(parse_find_args_spec(seq![]).is_none()) by (compute);
}

fn main() {}

} // verus!
