// PROOF OF THE REAL `try_lower_yes_head` AND `head_count` —
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_yes_head(stage1, head_args)` lowers `yes X | head ARGS` to
// `RepeatStr { text: "X\n", count: K }`:
//
//   1. stage1 must be exactly one `IrStmt::Expr(IrCall { func, args })`
//      with `func` equal to `"exec"` or `"builtin"`, and
//      `args == [IrExpr::Str("yes"), IrExpr::Array(yes_args)]`.
//   2. `yes_args.first()` must be a literal `IrExpr::Str` or a
//      single-part `IrExpr::Interpolate` whose part is `InterpPart::Lit`.
//      No argument (bare `yes`) refuses; extra `yes` args beyond the first
//      are ignored (pinned below).
//   3. `head_count(head_args)` must return `Some(k)`. `head_count` first
//      drops non-literal arguments (`filter_map`), then scans:
//        - exact `-n` / `-c` takes the next word and parses it with
//          `parse::<i64>`; a parse failure returns `None` immediately,
//          and a trailing bare `-n` / `-c` has no next word so the loop
//          advances and eventually returns `None`;
//        - any other word starting with `-` is stripped and parsed only
//          when `rest.len() >= 1` and `rest` has at least one ASCII digit;
//          a failed parse is ignored and the scan continues.
//   4. The result is filtered by `offered("RepeatStr")`.
//
// PINNED QUIRKS (real source behaviour, not fixed here):
//   * `-c` is treated as a line count, like `-n`.
//   * Negative counts are accepted (`head -n -5`, and the attached form
//     `--3` parses as `-3`).
//   * Tokens such as `-1x` fail the attached parse and are skipped rather
//     than refused.
//   * Non-literal `head` arguments are silently dropped by `filter_map`.
//   * The single-literal `Interpolate` accepted in `yes_args` maps to the
//     same model value as a plain `Str`.
//
// NOT MODELLED: the exact IR variant distinction for the accepted `yes`
// argument (`Str` vs single-part `Interpolate`), the `RepeatStr` node
// construction, and rendering or execution of `RepeatStr`.

use vstd::prelude::*;

verus! {

// ── `parse::<i64>` model over `Seq<char>` ────────────────────────────

pub open spec fn is_digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn all_digits(s: Seq<char>) -> bool {
    forall|i: int| 0 <= i < s.len() ==> is_digit(s[i])
}

/// Decimal value of `s[i..]` with the supplied accumulator.
pub open spec fn digits_value(s: Seq<char>, i: int, acc: int) -> int
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        acc
    } else {
        digits_value(s, i + 1, acc * 10 + (s[i] as int - '0' as int))
    }
}

pub open spec fn has_digit(s: Seq<char>) -> bool {
    exists|i: int| 0 <= i < s.len() && is_digit(s[i])
}

/// Rust `s.parse::<i64>()` for the decimal forms the source can see:
/// optional sign, at least one digit, value in the i64 range. The result
/// is modeled as `int`, which holds the same values as `i64` here.
pub open spec fn parse_i64(s: Seq<char>) -> Option<int> {
    if s.len() == 0 {
        None
    } else if s[0] == '-' {
        if s.len() == 1 {
            None
        } else {
            let d = s.subrange(1, s.len() as int);
            if all_digits(d) {
                let v = digits_value(d, 0, 0);
                if v <= 9223372036854775808 {
                    Some(-v)
                } else {
                    None
                }
            } else {
                None
            }
        }
    } else if s[0] == '+' {
        if s.len() == 1 {
            None
        } else {
            let d = s.subrange(1, s.len() as int);
            if all_digits(d) {
                let v = digits_value(d, 0, 0);
                if v <= 9223372036854775807 {
                    Some(v)
                } else {
                    None
                }
            } else {
                None
            }
        }
    } else if all_digits(s) {
        let v = digits_value(s, 0, 0);
        if v <= 9223372036854775807 {
            Some(v)
        } else {
            None
        }
    } else {
        None
    }
}

// ── `head_count` model ───────────────────────────────────────────────

/// The literal words of `args`, dropping non-literal arguments (the
/// source's `filter_map`).
pub open spec fn lits_of(args: Seq<Option<Seq<char>>>) -> Seq<Seq<char>>
    decreases args.len(),
{
    if args.len() == 0 {
        Seq::empty()
    } else {
        match args[0] {
            Some(s) => seq![s].add(lits_of(args.subrange(1, args.len() as int))),
            None => lits_of(args.subrange(1, args.len() as int)),
        }
    }
}

pub open spec fn strip_minus(s: Seq<char>) -> Option<Seq<char>> {
    if s.len() >= 1 && s[0] == '-' {
        Some(s.subrange(1, s.len() as int))
    } else {
        None
    }
}

pub open spec fn head_count_scan(strs: Seq<Seq<char>>, i: int) -> Option<int>
    decreases (strs.len() - i) as nat,
{
    if i >= strs.len() {
        None
    } else if strs[i] == seq!['-', 'n'] || strs[i] == seq!['-', 'c'] {
        if i + 1 < strs.len() {
            parse_i64(strs[i + 1])
        } else {
            head_count_scan(strs, i + 1)
        }
    } else {
        match strip_minus(strs[i]) {
            Some(rest) => {
                if rest.len() >= 1 && has_digit(rest) {
                    match parse_i64(rest) {
                        Some(n) => Some(n),
                        None => head_count_scan(strs, i + 1),
                    }
                } else {
                    head_count_scan(strs, i + 1)
                }
            }
            None => head_count_scan(strs, i + 1),
        }
    }
}

pub open spec fn head_count_spec(head_args: Seq<Option<Seq<char>>>) -> Option<int> {
    head_count_scan(lits_of(head_args), 0)
}

// ── `try_lower_yes_head` model ───────────────────────────────────────

/// (text, count) of the `RepeatStr` the source builds.
pub type YesHeadCfg = (Seq<char>, int);

/// The full decision. `stage_shape`, `func_ok`, `cmd_ok` model the three
/// source destructure/equality guards; `yes_args` is the `yes` argument
/// array with `Some` for the accepted literal/single-literal-interpolate
/// form and `None` for anything else. `offered_repeat` models
/// `offered("RepeatStr")`.
pub open spec fn try_lower_yes_head_spec(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    yes_args: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
) -> Option<YesHeadCfg> {
    if !stage_shape || !func_ok || !cmd_ok {
        None
    } else if yes_args.len() == 0 {
        None
    } else {
        match yes_args[0] {
            None => None,
            Some(s) => {
                match head_count_spec(head_args) {
                    None => None,
                    Some(k) => {
                        if offered_repeat {
                            Some((s.add(seq!['\n']), k))
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

pub proof fn accepted_requires_guards(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    yes_args: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, yes_args, head_args, offered_repeat)
            .is_some()
            ==> stage_shape && func_ok && cmd_ok && offered_repeat,
{
}

pub proof fn accepted_requires_yes_arg(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    yes_args: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, yes_args, head_args, offered_repeat)
            .is_some()
            ==> yes_args.len() > 0 && yes_args[0].is_some(),
{
}

pub proof fn accepted_requires_head_count(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    yes_args: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, yes_args, head_args, offered_repeat)
            .is_some()
            ==> head_count_spec(head_args).is_some(),
{
}

/// Anything accepted has the exact `RepeatStr` shape: the first `yes` arg
/// plus `\n`, and the count from `head_count`.
pub proof fn accepted_shape(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    yes_args: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, yes_args, head_args, offered_repeat)
            .is_some()
            ==> try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, yes_args, head_args, offered_repeat)
                == Some((
                    yes_args[0].unwrap().add(seq!['\n']),
                    head_count_spec(head_args).unwrap(),
                )),
{
}

pub proof fn unoffered_refuses(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    yes_args: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, yes_args, head_args, false)
            .is_none(),
{
}

pub proof fn bare_yes_refuses(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok, Seq::empty(), head_args, offered_repeat)
            .is_none(),
{
}

/// Extra arguments after the first accepted `yes` argument are ignored.
pub proof fn extra_yes_args_ignored(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    s: Seq<char>,
    extra: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    requires
        extra.len() > 0,
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok,
            seq![Some(s)].add(extra), head_args, offered_repeat)
            == try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok,
                seq![Some(s)], head_args, offered_repeat),
{
}

pub proof fn non_literal_yes_arg_refuses(
    stage_shape: bool,
    func_ok: bool,
    cmd_ok: bool,
    extra: Seq<Option<Seq<char>>>,
    head_args: Seq<Option<Seq<char>>>,
    offered_repeat: bool,
)
    ensures
        try_lower_yes_head_spec(stage_shape, func_ok, cmd_ok,
            seq![None].add(extra), head_args, offered_repeat)
            .is_none(),
{
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(digits_value, 8);
    reveal_with_fuel(lits_of, 8);
    reveal_with_fuel(head_count_scan, 8);

    // yes "a" | head -n 3
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a', 'b'])],
        seq![Some(seq!['-', 'n']), Some(seq!['3'])],
        true)
        == Some((seq!['a', 'b', '\n'], 3)));

    // yes "a" | head -5 (attached form)
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![Some(seq!['-', '5'])],
        true)
        == Some((seq!['a', '\n'], 5)));

    // Extra yes args are ignored.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a']), Some(seq!['b']), None],
        seq![Some(seq!['-', 'n']), Some(seq!['2'])],
        true)
        == Some((seq!['a', '\n'], 2)));

    // Non-literal head args are dropped by filter_map.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![None, Some(seq!['-', 'n']), None, Some(seq!['4'])],
        true)
        == Some((seq!['a', '\n'], 4)));
}

// ── pins: pinned quirks ──────────────────────────────────────────────

pub proof fn quirk_pins() {
    reveal_with_fuel(digits_value, 8);
    reveal_with_fuel(lits_of, 8);
    reveal_with_fuel(head_count_scan, 8);

    // `-c` is treated as a line count.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![Some(seq!['-', 'c']), Some(seq!['2'])],
        true)
        == Some((seq!['a', '\n'], 2)));

    // Negative count is accepted through `-n`.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![Some(seq!['-', 'n']), Some(seq!['-', '5'])],
        true)
        == Some((seq!['a', '\n'], -5)));

    // Attached `--3` parses as -3.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![Some(seq!['-', '-', '3'])],
        true)
        == Some((seq!['a', '\n'], -3)));

    // `-1x` has a digit, fails to parse, is skipped, and no count remains.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![Some(seq!['-', '1', 'x'])],
        true)
        .is_none());
    assert(head_count_spec(seq![Some(seq!['-', '1', 'x'])]) == None);

    // `-1x` is skipped and a later `-n 2` still wins.
    assert(head_count_spec(seq![
        Some(seq!['-', '1', 'x']),
        Some(seq!['-', 'n']),
        Some(seq!['2']),
    ]) == Some(2));

    // A failed parse after `-n` returns None immediately, so a later count
    // is ignored.
    assert(head_count_spec(seq![
        Some(seq!['-', 'n']),
        Some(seq!['x']),
        Some(seq!['-', 'n']),
        Some(seq!['2']),
    ]) == None);

    // Trailing bare `-n` returns None.
    assert(head_count_spec(seq![Some(seq!['-', 'n'])]) == None);
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(digits_value, 8);
    reveal_with_fuel(lits_of, 8);
    reveal_with_fuel(head_count_scan, 8);

    // Failed shape / func / command guards.
    assert(try_lower_yes_head_spec(false, true, true,
        seq![Some(seq!['a'])], seq![Some(seq!['3'])], true).is_none());
    assert(try_lower_yes_head_spec(true, false, true,
        seq![Some(seq!['a'])], seq![Some(seq!['3'])], true).is_none());
    assert(try_lower_yes_head_spec(true, true, false,
        seq![Some(seq!['a'])], seq![Some(seq!['3'])], true).is_none());

    // Bare yes.
    assert(try_lower_yes_head_spec(true, true, true,
        Seq::empty(), seq![Some(seq!['3'])], true).is_none());

    // Non-literal first yes arg.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![None], seq![Some(seq!['3'])], true).is_none());

    // No head count.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])], Seq::empty(), true).is_none());
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])], seq![Some(seq!['-', 'x'])], true).is_none());

    // Unoffered RepeatStr.
    assert(try_lower_yes_head_spec(true, true, true,
        seq![Some(seq!['a'])],
        seq![Some(seq!['-', 'n']), Some(seq!['2'])],
        false).is_none());

    // Non-numeric and empty head arguments refuse.
    assert(head_count_spec(seq![Some(seq!['-', 'n']), Some(seq!['a', 'b'])]) == None);
    assert(head_count_spec(seq![Some(seq!['-'])]) == None);
    assert(head_count_spec(seq![Some(seq!['x'])]) == None);
}

fn main() {}

} // verus!
