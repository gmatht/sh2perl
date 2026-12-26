// PROOF OF THE REAL `try_lower_find_stmt` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_find_stmt` lowers a statement-level `find ARGS` (no pipeline)
// into a `WalkDir` node that prints each entry path. The source is a thin
// wrapper: it calls `parse_find_args(cmd_args)?` and maps the accepted
// `(path, type_filter, maxdepth, name_filter)` tuple into the node's fields
// (`source`, `type_filter`, `name_filter`, and `maxdepth` wrapped in an
// `IrExpr::Int`). It returns `None` whenever `parse_find_args` returns
// `None`.
//
// The parser `parse_find_args` is modelled here exactly as in
// `parse_find_args_spec.rs`: literal arguments are `Some`, non-literals
// `None`; `-maxdepth N` parses an i64; `-type f|d`; one `-name GLOB`; one
// path; any unknown flag, second path, second `-name`, bad operand or
// missing path refuses.
//
// NOT MODELLED: the IR extraction beyond the literal-or-None argument list,
// `to_string()` allocations, `WalkDir` node construction and runtime
// matching, and the loop variable/output body beyond the guarded shape.
//
// Negative control (measured on a /tmp copy): making the wrapper accept a
// parser refusal (`None => Some((Seq::empty(), None, None, None))`) makes
// `refused_empty_pin` fail with a verification error; restoring the file
// returns 31 verified, 0 errors.

use vstd::prelude::*;

verus! {

// ── shared ASCII / integer primitives ────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Rust `i64::parse` magnitude: digits that fit the bound.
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

/// `s.parse::<i64>().ok()` over the slice starting at `start`.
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

/// The source's `while i < strs.len()` scan, with accumulators as parameters.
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

// ── the try_lower_find_stmt decision ─────────────────────────────────

/// The wrapper's decision: `parse_find_args(cmd_args)?` followed by the
/// four-field projection into `WalkDir`. A refusal from the parser is a
/// refusal from the wrapper.
pub open spec fn try_lower_find_stmt_spec(args: Seq<Option<Seq<char>>>) -> Option<FindArgs> {
    match parse_find_args_spec(args) {
        None => None,
        Some((path, tf, md, nf)) => Some((path, tf, md, nf)),
    }
}

// ── general laws ─────────────────────────────────────────────────────

pub proof fn accepted_iff_parse_ok(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_find_stmt_spec(args).is_some()
            <==> parse_find_args_spec(args).is_some(),
{
}

pub proof fn accepted_result_is_parse(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_find_stmt_spec(args) == parse_find_args_spec(args),
{
}

pub proof fn refusal_is_none(args: Seq<Option<Seq<char>>>)
    ensures
        parse_find_args_spec(args).is_none() ==> try_lower_find_stmt_spec(args).is_none(),
{
}

/// Every accepted path really came from one of the arguments.
pub open spec fn path_from_args(
    args: Seq<Option<Seq<char>>>,
    i: int,
    path: Option<Seq<char>>,
) -> bool {
    match path {
        Some(p) => exists |k: int| 0 <= k < i && k < args.len() && args[k] == Some(p),
        None => true,
    }
}

pub proof fn path_from_args_mono(
    args: Seq<Option<Seq<char>>>,
    i: int,
    j: int,
    path: Option<Seq<char>>,
)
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

pub proof fn accepted_path_is_arg(args: Seq<Option<Seq<char>>>)
    ensures
        forall |r: FindArgs|
            try_lower_find_stmt_spec(args) == Some(r) ==>
                exists |k: int| 0 <= k < args.len() && args[k] == Some(r.0),
{
    scan_path_is_an_arg(args, 0, None, None, None, None);
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn accepted_lone_path_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(seq!['.'])])
        == Some((seq!['.'], None, None, None))) by (compute);
}

pub proof fn accepted_full_shape_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']),
        Some(maxdepth_kw()), Some(seq!['2']),
        Some(type_kw()), Some(seq!['f']),
        Some(name_kw()), Some(seq!['*','.','r','s'])])
        == Some((seq!['.'], Some(seq!['f']), Some(2int), Some(seq!['*','.','r','s'])))) by (compute);
}

pub proof fn accepted_flags_before_path_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(type_kw()), Some(seq!['d']), Some(seq!['.'])])
        == Some((seq!['.'], Some(seq!['d']), None, None))) by (compute);
}

pub proof fn accepted_type_f_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(seq!['.']), Some(type_kw()), Some(seq!['f'])])
        == Some((seq!['.'], Some(seq!['f']), None, None))) by (compute);
}

pub proof fn accepted_type_d_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(seq!['.']), Some(type_kw()), Some(seq!['d'])])
        == Some((seq!['.'], Some(seq!['d']), None, None))) by (compute);
}

pub proof fn accepted_maxdepth_overwrite_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['1']),
        Some(maxdepth_kw()), Some(seq!['2'])])
        == Some((seq!['.'], None, Some(2int), None))) by (compute);
}

pub proof fn accepted_type_overwrite_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['f']),
        Some(type_kw()), Some(seq!['d'])])
        == Some((seq!['.'], Some(seq!['d']), None, None))) by (compute);
}

pub proof fn accepted_negative_maxdepth_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['-','1'])])
        == Some((seq!['.'], None, Some(-1int), None))) by (compute);
}

pub proof fn accepted_plus_maxdepth_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['+','5'])])
        == Some((seq!['.'], None, Some(5int), None))) by (compute);
}

pub proof fn accepted_zero_maxdepth_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['0'])])
        == Some((seq!['.'], None, Some(0int), None))) by (compute);
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn refused_empty_pin() {
    assert(try_lower_find_stmt_spec(seq![]).is_none()) by (compute);
}

pub proof fn refused_flags_only_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(type_kw()), Some(seq!['f'])]).is_none()) by (compute);
}

pub proof fn refused_missing_maxdepth_operand_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(seq!['.']), Some(maxdepth_kw())]).is_none()) by (compute);
}

pub proof fn refused_missing_type_operand_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(seq!['.']), Some(type_kw())]).is_none()) by (compute);
}

pub proof fn refused_missing_name_operand_pin() {
    assert(try_lower_find_stmt_spec(seq![Some(seq!['.']), Some(name_kw())]).is_none()) by (compute);
}

pub proof fn refused_nonnumber_maxdepth_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['x'])]).is_none()) by (compute);
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(maxdepth_kw()), Some(seq!['2','x'])]).is_none()) by (compute);
}

pub proof fn refused_bad_type_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['l'])]).is_none()) by (compute);
}

pub proof fn refused_second_name_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(name_kw()), Some(seq!['a']),
        Some(name_kw()), Some(seq!['b'])]).is_none()) by (compute);
}

pub proof fn refused_unknown_flag_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(seq!['-','p','r','i','n','t'])]).is_none()) by (compute);
}

pub proof fn refused_second_path_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['a']), Some(seq!['b'])]).is_none()) by (compute);
}

pub proof fn refused_nonliteral_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(seq!['.']), Some(type_kw()), Some(seq!['f']), None]).is_none()) by (compute);
}

pub proof fn refused_missing_path_after_filters_pin() {
    assert(try_lower_find_stmt_spec(seq![
        Some(maxdepth_kw()), Some(seq!['2'])]).is_none()) by (compute);
}

fn main() {}

} // verus!
