// PROOF OF THE REAL `try_lower_tr` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_tr` decides whether a `tr ARGS` stage lowers to the
// `CharTranslate { text, from, to, delete, squeeze }` node. The source:
//
//   - collects literal string arguments with a `filter_map` (`IrExpr::Str`
//     or an `IrExpr::Interpolate` whose single part is literal; every other
//     argument is DROPPED, not refused — the same quirk as
//     `try_lower_grep`, pinned here);
//   - scans the collected words in order:
//       `-d` sets delete, `-s` sets squeeze, otherwise the first word fills
//       the `from` set and the next word fills the `to` set; later words are
//       ignored. Because `from.is_empty()`/`to.is_empty()` are the tests, an
//       empty word is skipped over rather than stored (pinned);
//   - refuses when `from` is empty, when both `-d` and `-s` are set, or when
//     `-s` is set and either raw set contains a `-`;
//   - expands both sets with `expand_tr_set`: whole-set `[:lower:]`,
//     `[:upper:]`, `[:digit:]` classes; the `\n \t \r \a \b \f \v \\` escape
//     table; an escaped set that also contains a literal `-` refuses; ranges
//     `a-z` / `z-a` need two ASCII endpoints and expand inclusively; other
//     characters and dashes are literal;
//   - refuses a `from` set that contains a newline unless neither `-d` nor
//     `-s` is set and the newline's position in `to` is also a newline (the
//     pipeline fold drops the input's final newline, so only a newline fixed
//     point is exact).
//
// NOT MODELLED: the distinction between `IrExpr::Str` and a single-literal
// `IrExpr::Interpolate` (both arrive as `Some(s)`), the drop of non-literal
// arguments is modelled via the `filtered` spec but is a source quirk, the
// `CharTranslate` node construction, and any manifest gate: the source has
// NO `offered(...)` filter in this helper (unlike the other lowerings), so
// the spec has no offered input. `tr_class_members` and
// `decode_tr_escapes`/`expand_tr_set` are modelled here directly (they are
// also proved separately in `text_ops_decisions_spec.rs` and
// `expand_tr_set_spec.rs`).

use vstd::prelude::*;

verus! {

// ── the source's literal-argument filter ─────────────────────────────

/// The source's `filter_map(...).collect()`: literal strings in order, with
/// non-literal arguments dropped.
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

// ── string helpers over `Seq<char>` ──────────────────────────────────

pub open spec fn contains_char(s: Seq<char>, c: char, i: int) -> bool
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        false
    } else if s[i] == c {
        true
    } else {
        contains_char(s, c, i + 1)
    }
}

/// Does the string contain the two-character sequence `[:`?
pub open spec fn contains_class_marker(s: Seq<char>, i: int) -> bool
    decreases (s.len() - i) as nat,
{
    if i + 1 >= s.len() {
        false
    } else if s[i] == '[' && s[i + 1] == ':' {
        true
    } else {
        contains_class_marker(s, i + 1)
    }
}

pub open spec fn is_ascii_char(c: char) -> bool {
    (c as nat) <= 127
}

// ── decode_tr_escapes ────────────────────────────────────────────────

/// The POSIX `tr` escape table the source owns.
pub open spec fn tr_escape(c: char) -> Option<char> {
    if c == 'n' { Some('\n') }
    else if c == 't' { Some('\t') }
    else if c == 'r' { Some('\r') }
    else if c == 'a' { Some('\u{7}') }
    else if c == 'b' { Some('\u{8}') }
    else if c == 'f' { Some('\u{c}') }
    else if c == 'v' { Some('\u{b}') }
    else if c == '\\' { Some('\\') }
    else { None }
}

pub open spec fn prepend(c: char, tail: Option<Seq<char>>) -> Option<Seq<char>> {
    match tail {
        Some(r) => Some(seq![c].add(r)),
        None => None,
    }
}

pub open spec fn tr_decode(s: Seq<char>, i: int) -> Option<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(Seq::empty())
    } else if s[i] != '\\' {
        prepend(s[i], tr_decode(s, i + 1))
    } else if i + 1 >= s.len() {
        None
    } else {
        match tr_escape(s[i + 1]) {
            Some(d) => prepend(d, tr_decode(s, i + 2)),
            None => None,
        }
    }
}

// ── tr_class_members ─────────────────────────────────────────────────

pub open spec fn char_run_from(base: char, k: nat, n: nat) -> Seq<char>
    decreases (n - k) as nat,
{
    if k >= n {
        Seq::empty()
    } else {
        seq![((base as int) + (k as int)) as char]
            .add(char_run_from(base, (k + 1) as nat, n))
    }
}

pub open spec fn char_run(base: char, n: nat) -> Seq<char> {
    char_run_from(base, 0, n)
}

pub open spec fn tr_class_members(s: Seq<char>) -> Option<Seq<char>> {
    if s == seq!['[', ':', 'l', 'o', 'w', 'e', 'r', ':', ']'] {
        Some(char_run('a', 26))
    } else if s == seq!['[', ':', 'u', 'p', 'p', 'e', 'r', ':', ']'] {
        Some(char_run('A', 26))
    } else if s == seq!['[', ':', 'd', 'i', 'g', 'i', 't', ':', ']'] {
        Some(char_run('0', 10))
    } else {
        None
    }
}

// ── expand_tr_set ────────────────────────────────────────────────────

pub open spec fn inc_from(a: char, b: char, k: nat) -> Seq<char>
    decreases ((b as int) - (a as int) + 1 - (k as int)) as nat,
{
    if (a as int) + (k as int) > (b as int) {
        Seq::empty()
    } else {
        seq![((a as int) + (k as int)) as char]
            .add(inc_from(a, b, (k + 1) as nat))
    }
}

/// Ascending inclusive ASCII run `a..=b` (precondition `a <= b`).
pub open spec fn inc_run(a: char, b: char) -> Seq<char> {
    if (a as int) <= (b as int) {
        inc_from(a, b, 0)
    } else {
        Seq::empty()
    }
}

pub open spec fn dec_from(a: char, b: char, k: nat) -> Seq<char>
    decreases ((a as int) - (b as int) + 1 - (k as int)) as nat,
{
    if (a as int) - (k as int) < (b as int) {
        Seq::empty()
    } else {
        seq![((a as int) - (k as int)) as char]
            .add(dec_from(a, b, (k + 1) as nat))
    }
}

/// Descending inclusive ASCII run `a..=b` (precondition `a >= b`).
pub open spec fn dec_run(a: char, b: char) -> Seq<char> {
    if (a as int) >= (b as int) {
        dec_from(a, b, 0)
    } else {
        Seq::empty()
    }
}

/// Expand ranges and literal characters left to right.
pub open spec fn expand_tr_ranges(s: Seq<char>, i: int) -> Option<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(Seq::empty())
    } else if i + 2 < s.len() && s[i + 1] == '-' {
        let a: char = s[i];
        let b: char = s[i + 2];
        if !(is_ascii_char(a) && is_ascii_char(b)) {
            None
        } else {
            let rest: Option<Seq<char>> = expand_tr_ranges(s, i + 3);
            match rest {
                None => None,
                Some(r) => {
                    let run: Seq<char> = if (a as int) <= (b as int) {
                        inc_run(a, b)
                    } else {
                        dec_run(a, b)
                    };
                    Some(run.add(r))
                }
            }
        }
    } else {
        let rest: Option<Seq<char>> = expand_tr_ranges(s, i + 1);
        match rest {
            None => None,
            Some(r) => Some(seq![s[i]].add(r)),
        }
    }
}

pub open spec fn expand_tr_set(s: Seq<char>) -> Option<Seq<char>> {
    if contains_class_marker(s, 0) {
        tr_class_members(s)
    } else {
        match tr_decode(s, 0) {
            None => None,
            Some(decoded) => {
                if contains_char(s, '\\', 0) && contains_char(decoded, '-', 0) {
                    None
                } else {
                    expand_tr_ranges(decoded, 0)
                }
            }
        }
    }
}

// ── the argument scan ────────────────────────────────────────────────

/// (delete, squeeze, from, to) after scanning the collected words.
pub open spec fn tr_scan(
    lits: Seq<Seq<char>>,
    i: int,
    delete: bool,
    squeeze: bool,
    from: Seq<char>,
    to: Seq<char>,
) -> (bool, bool, Seq<char>, Seq<char>)
    decreases (lits.len() - i) as nat,
{
    if i >= lits.len() {
        (delete, squeeze, from, to)
    } else {
        let arg: Seq<char> = lits[i];
        if arg == seq!['-', 'd'] {
            tr_scan(lits, i + 1, true, squeeze, from, to)
        } else if arg == seq!['-', 's'] {
            tr_scan(lits, i + 1, delete, true, from, to)
        } else if from.len() == 0 {
            tr_scan(lits, i + 1, delete, squeeze, arg, to)
        } else if to.len() == 0 {
            tr_scan(lits, i + 1, delete, squeeze, from, arg)
        } else {
            tr_scan(lits, i + 1, delete, squeeze, from, to)
        }
    }
}

// ── the newline fixed-point rule ─────────────────────────────────────

pub open spec fn position_of(s: Seq<char>, c: char, i: int) -> Option<int>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        None
    } else if s[i] == c {
        Some(i)
    } else {
        position_of(s, c, i + 1)
    }
}

pub open spec fn nth_char(s: Seq<char>, k: int) -> Option<char> {
    if 0 <= k && k < s.len() {
        Some(s[k])
    } else {
        None
    }
}

/// When `from` contains a newline, the source accepts only when neither
/// `-d` nor `-s` is set and the newline's position maps to a newline.
pub open spec fn newline_fixed_point(
    from: Seq<char>,
    to: Seq<char>,
    delete: bool,
    squeeze: bool,
) -> bool {
    !delete && !squeeze && match position_of(from, '\n', 0) {
        None => false,
        Some(at) => match nth_char(to, at) {
            None => false,
            Some(c) => c == '\n',
        },
    }
}

// ── the try_lower_tr decision ────────────────────────────────────────

/// (expanded from, expanded to, delete, squeeze).
pub type TrCfg = (Seq<char>, Seq<char>, bool, bool);

pub open spec fn try_lower_tr_spec(args: Seq<Option<Seq<char>>>) -> Option<TrCfg> {
    let lits: Seq<Seq<char>> = filtered(args, 0);
    let scan = tr_scan(lits, 0, false, false, Seq::empty(), Seq::empty());
    let delete: bool = scan.0;
    let squeeze: bool = scan.1;
    let from_raw: Seq<char> = scan.2;
    let to_raw: Seq<char> = scan.3;
    if from_raw.len() == 0 {
        None
    } else if delete && squeeze {
        None
    } else if squeeze
        && (contains_char(from_raw, '-', 0) || contains_char(to_raw, '-', 0)) {
        None
    } else {
        match expand_tr_set(from_raw) {
            None => None,
            Some(from) => {
                let to_res: Option<Seq<char>> = if to_raw.len() == 0 {
                    Some(Seq::empty())
                } else {
                    expand_tr_set(to_raw)
                };
                match to_res {
                    None => None,
                    Some(to) => {
                        if contains_char(from, '\n', 0)
                            && !newline_fixed_point(from, to, delete, squeeze)
                        {
                            None
                        } else {
                            Some((from, to, delete, squeeze))
                        }
                    }
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Any accepted configuration never has both `delete` and `squeeze` set.
pub proof fn accepted_has_config(
    args: Seq<Option<Seq<char>>>,
    cfg: TrCfg,
)
    requires
        try_lower_tr_spec(args) == Some(cfg),
    ensures
        !(cfg.2 && cfg.3),
{
}

/// Any accepted configuration whose expanded from-set contains a newline
/// satisfies the fixed-point rule (neither `-d` nor `-s`, and the newline
/// position maps to a newline).
pub proof fn accepted_newline_is_fixed_point(
    args: Seq<Option<Seq<char>>>,
    cfg: TrCfg,
)
    requires
        try_lower_tr_spec(args) == Some(cfg),
        contains_char(cfg.0, '\n', 0),
    ensures
        newline_fixed_point(cfg.0, cfg.1, cfg.2, cfg.3),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

// Bind a from-set and a to-set.
pub proof fn accepted_bind_pin() {
    assert(try_lower_tr_spec(seq![Some(seq!['a']), Some(seq!['b'])])
        == Some((seq!['a'], seq!['b'], false, false))) by (compute);
}

// Multi-character literal sets are kept as written.
pub proof fn accepted_literal_words_pin() {
    assert(try_lower_tr_spec(seq![Some(seq!['a', 'b', 'c']), Some(seq!['x', 'y', 'z'])])
        == Some((seq!['a', 'b', 'c'], seq!['x', 'y', 'z'], false, false))) by (compute);
}

// `-d` sets delete; the to-set stays empty.
pub proof fn accepted_delete_pin() {
    assert(try_lower_tr_spec(seq![Some(seq!['-', 'd']), Some(seq!['a'])])
        == Some((seq!['a'], Seq::empty(), true, false))) by (compute);
}

// `-s` sets squeeze; flags may appear after the sets.
pub proof fn accepted_squeeze_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['a', 'a']), Some(seq!['b', 'b']), Some(seq!['-', 's'])])
        == Some((seq!['a', 'a'], seq!['b', 'b'], false, true))) by (compute);
}

// Squeeze with a space set (the `tr -s ' '` shape).
pub proof fn accepted_squeeze_space_pin() {
    assert(try_lower_tr_spec(seq![Some(seq!['-', 's']), Some(seq![' '])])
        == Some((seq![' '], Seq::empty(), false, true))) by (compute);
}

// Repeated flags keep their bit.
pub proof fn accepted_repeat_flag_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-', 'd']), Some(seq!['-', 'd']), Some(seq!['a'])])
        == Some((seq!['a'], Seq::empty(), true, false))) by (compute);
}

// A third word is ignored once from and to are set.
pub proof fn accepted_extra_word_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['a']), Some(seq!['b']), Some(seq!['c'])])
        == Some((seq!['a'], seq!['b'], false, false))) by (compute);
}

// Quirk: an empty word is skipped by the `from.is_empty()` test rather
// than stored as the from-set.
pub proof fn accepted_empty_word_pin() {
    assert(try_lower_tr_spec(seq![Some(seq![]), Some(seq!['a'])])
        == Some((seq!['a'], Seq::empty(), false, false))) by (compute);
}

// Quirk: non-literal arguments are dropped by `filter_map`.
pub proof fn accepted_drop_nonliteral_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['a']), None, Some(seq!['b'])])
        == Some((seq!['a'], seq!['b'], false, false))) by (compute);
}

// A lone dash is a literal from-set (only exact `-d` / `-s` are flags).
pub proof fn accepted_literal_dash_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-']), Some(seq!['x'])])
        == Some((seq!['-'], seq!['x'], false, false))) by (compute);
}

// An owned `\\` escape decodes to one backslash.
pub proof fn accepted_backslash_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\', '\\']), Some(seq!['x'])])
        == Some((seq!['\\'], seq!['x'], false, false))) by (compute);
}

// Ranges expand inclusively, ascending.
pub proof fn accepted_range_pin() {
    assert(filtered(seq![Some(seq!['a', '-', 'c']), Some(seq!['x', '-', 'z'])], 0)
        == seq![seq!['a', '-', 'c'], seq!['x', '-', 'z']]) by (compute);
    assert(tr_scan(seq![seq!['a', '-', 'c'], seq!['x', '-', 'z']], 0,
            false, false, Seq::empty(), Seq::empty())
        == (false, false, seq!['a', '-', 'c'], seq!['x', '-', 'z'])) by (compute);
    assert(tr_decode(seq!['a', '-', 'c'], 0) == Some(seq!['a', '-', 'c'])) by (compute);
    assert(tr_decode(seq!['x', '-', 'z'], 0) == Some(seq!['x', '-', 'z'])) by (compute);
    assert(!contains_class_marker(seq!['a', '-', 'c'], 0)) by (compute);
    assert(!contains_char(seq!['a', '-', 'c'], '\\', 0)) by (compute);
    assert(!contains_class_marker(seq!['x', '-', 'z'], 0)) by (compute);
    assert(!contains_char(seq!['x', '-', 'z'], '\\', 0)) by (compute);
    reveal_with_fuel(expand_tr_ranges, 8);
    reveal_with_fuel(inc_from, 8);
    assert(expand_tr_ranges(seq!['a', '-', 'c'], 0) == Some(seq!['a', 'b', 'c']));
    assert(expand_tr_ranges(seq!['x', '-', 'z'], 0) == Some(seq!['x', 'y', 'z']));
    assert(!contains_char(seq!['a', 'b', 'c'], '\n', 0)) by (compute);
    assert(try_lower_tr_spec(seq![
        Some(seq!['a', '-', 'c']), Some(seq!['x', '-', 'z'])])
        == Some((
            seq!['a', 'b', 'c'],
            seq!['x', 'y', 'z'],
            false,
            false)));
}

// Ranges expand inclusively, descending.
pub proof fn accepted_desc_pin() {
    assert(filtered(seq![Some(seq!['c', '-', 'a']), Some(seq!['x'])], 0)
        == seq![seq!['c', '-', 'a'], seq!['x']]) by (compute);
    assert(tr_scan(seq![seq!['c', '-', 'a'], seq!['x']], 0,
            false, false, Seq::empty(), Seq::empty())
        == (false, false, seq!['c', '-', 'a'], seq!['x'])) by (compute);
    assert(tr_decode(seq!['c', '-', 'a'], 0) == Some(seq!['c', '-', 'a'])) by (compute);
    assert(tr_decode(seq!['x'], 0) == Some(seq!['x'])) by (compute);
    assert(!contains_class_marker(seq!['c', '-', 'a'], 0)) by (compute);
    assert(!contains_char(seq!['c', '-', 'a'], '\\', 0)) by (compute);
    assert(!contains_class_marker(seq!['x'], 0)) by (compute);
    assert(!contains_char(seq!['x'], '\\', 0)) by (compute);
    reveal_with_fuel(expand_tr_ranges, 8);
    reveal_with_fuel(dec_from, 8);
    assert(expand_tr_ranges(seq!['c', '-', 'a'], 0) == Some(seq!['c', 'b', 'a']));
    assert(expand_tr_ranges(seq!['x'], 0) == Some(seq!['x']));
    assert(!contains_char(seq!['c', 'b', 'a'], '\n', 0)) by (compute);
    assert(try_lower_tr_spec(seq![
        Some(seq!['c', '-', 'a']), Some(seq!['x'])])
        == Some((
            seq!['c', 'b', 'a'],
            seq!['x'],
            false,
            false)));
}

// Quirk: a dash with no character on its right stays literal while the
// earlier range expands: `a-c-e` -> `abc-e`.
pub proof fn accepted_trailing_dash_range_pin() {
    assert(filtered(seq![Some(seq!['a', '-', 'c', '-', 'e']), Some(seq!['x'])], 0)
        == seq![seq!['a', '-', 'c', '-', 'e'], seq!['x']]) by (compute);
    assert(tr_scan(seq![seq!['a', '-', 'c', '-', 'e'], seq!['x']], 0,
            false, false, Seq::empty(), Seq::empty())
        == (false, false, seq!['a', '-', 'c', '-', 'e'], seq!['x'])) by (compute);
    assert(tr_decode(seq!['a', '-', 'c', '-', 'e'], 0) == Some(seq!['a', '-', 'c', '-', 'e'])) by (compute);
    assert(tr_decode(seq!['x'], 0) == Some(seq!['x'])) by (compute);
    assert(!contains_class_marker(seq!['a', '-', 'c', '-', 'e'], 0)) by (compute);
    assert(!contains_char(seq!['a', '-', 'c', '-', 'e'], '\\', 0)) by (compute);
    assert(!contains_class_marker(seq!['x'], 0)) by (compute);
    assert(!contains_char(seq!['x'], '\\', 0)) by (compute);
    reveal_with_fuel(expand_tr_ranges, 8);
    reveal_with_fuel(inc_from, 8);
    assert(expand_tr_ranges(seq!['a', '-', 'c', '-', 'e'], 0) == Some(seq!['a', 'b', 'c', '-', 'e']));
    assert(expand_tr_ranges(seq!['x'], 0) == Some(seq!['x']));
    assert(!contains_char(seq!['a', 'b', 'c', '-', 'e'], '\n', 0)) by (compute);
    assert(try_lower_tr_spec(seq![
        Some(seq!['a', '-', 'c', '-', 'e']), Some(seq!['x'])])
        == Some((
            seq!['a', 'b', 'c', '-', 'e'],
            seq!['x'],
            false,
            false)));
}

// Whole-set classes expand to their member sets.
pub proof fn accepted_class_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['[', ':', 'd', 'i', 'g', 'i', 't', ':', ']']),
        Some(seq!['[', ':', 'd', 'i', 'g', 'i', 't', ':', ']'])])
        == Some((char_run('0', 10), char_run('0', 10), false, false))) by (compute);
}

// The other two whole-set classes are carried too.
pub proof fn accepted_lower_upper_class_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['[', ':', 'l', 'o', 'w', 'e', 'r', ':', ']']),
        Some(seq!['[', ':', 'u', 'p', 'p', 'e', 'r', ':', ']'])])
        == Some((char_run('a', 26), char_run('A', 26), false, false))) by (compute);
}

// Escaped newline to newline is the one accepted newline mapping.
pub proof fn accepted_newline_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\', 'n']), Some(seq!['\\', 'n'])])
        == Some((seq!['\n'], seq!['\n'], false, false))) by (compute);
}

// Escaped tab is decoded and does not trigger the newline rule.
pub proof fn accepted_tab_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\', 't']), Some(seq!['x'])])
        == Some((seq!['\t'], seq!['x'], false, false))) by (compute);
}

// ── pins: refusals keep the original command ──────────────────────────

// No from-set: no args, a flag only, or only an empty word.
pub proof fn refused_no_args_pin() {
    assert(try_lower_tr_spec(seq![]) == None) by (compute);
}

pub proof fn refused_flag_only_pin() {
    assert(try_lower_tr_spec(seq![Some(seq!['-', 'd'])]) == None) by (compute);
}

pub proof fn refused_empty_only_pin() {
    assert(try_lower_tr_spec(seq![Some(seq![])]) == None) by (compute);
}

// Both delete and squeeze refuse.
pub proof fn refused_delete_squeeze_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-', 'd']), Some(seq!['-', 's']), Some(seq!['a'])]) == None) by (compute);
}

// Squeeze with a dash in either raw set refuses (even a valid range).
pub proof fn refused_squeeze_dash_from_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-', 's']), Some(seq!['a', '-', 'b']), Some(seq!['c'])])
        == None) by (compute);
}

pub proof fn refused_squeeze_dash_to_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-', 's']), Some(seq!['a']), Some(seq!['b', '-', 'c'])])
        == None) by (compute);
}

// Newline mapping only accepts the fixed point: mapping to another char
// refuses.
pub proof fn refused_newline_to_other_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\', 'n']), Some(seq!['x'])]) == None) by (compute);
}

// Deleting or squeezing a newline-containing set refuses.
pub proof fn refused_delete_newline_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-', 'd']), Some(seq!['\\', 'n'])]) == None) by (compute);
}

pub proof fn refused_squeeze_newline_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['-', 's']), Some(seq!['\\', 'n']), Some(seq!['\\', 'n'])])
        == None) by (compute);
}

// Unknown escapes and a trailing backslash refuse.
pub proof fn refused_unknown_escape_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\', 'q']), Some(seq!['x'])]) == None) by (compute);
}

pub proof fn refused_trailing_backslash_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\']), Some(seq!['x'])]) == None) by (compute);
}

// An escaped set that also contains a dash refuses.
pub proof fn refused_escape_dash_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['\\', 'n', '-', 'a']), Some(seq!['x'])]) == None) by (compute);
}

// Non-ASCII range endpoints refuse.
pub proof fn refused_nonascii_range_pin() {
    assert(filtered(seq![Some(seq!['a', '-', '\u{e9}']), Some(seq!['x'])], 0)
        == seq![seq!['a', '-', '\u{e9}'], seq!['x']]) by (compute);
    assert(tr_scan(seq![seq!['a', '-', '\u{e9}'], seq!['x']], 0,
            false, false, Seq::empty(), Seq::empty())
        == (false, false, seq!['a', '-', '\u{e9}'], seq!['x'])) by (compute);
    assert(tr_decode(seq!['a', '-', '\u{e9}'], 0) == Some(seq!['a', '-', '\u{e9}'])) by (compute);
    assert(tr_decode(seq!['x'], 0) == Some(seq!['x'])) by (compute);
    assert(!contains_class_marker(seq!['a', '-', '\u{e9}'], 0)) by (compute);
    assert(!contains_char(seq!['a', '-', '\u{e9}'], '\\', 0)) by (compute);
    assert(!contains_class_marker(seq!['x'], 0)) by (compute);
    assert(!contains_char(seq!['x'], '\\', 0)) by (compute);
    reveal_with_fuel(expand_tr_ranges, 8);
    assert(expand_tr_ranges(seq!['a', '-', '\u{e9}'], 0) == None);
    assert(try_lower_tr_spec(seq![
        Some(seq!['a', '-', '\u{e9}']), Some(seq!['x'])]) == None);
}

// A mixed class is not a whole-set class and refuses.
pub proof fn refused_mixed_class_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['a', 'a', '[', ':', 'd', 'i', 'g', 'i', 't', ':', ']']),
        Some(seq!['x'])]) == None) by (compute);
}

// An unknown whole-set class refuses.
pub proof fn refused_unknown_class_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['[', ':', 's', 'p', 'a', 'c', 'e', ':', ']']),
        Some(seq!['x'])]) == None) by (compute);
}

pub proof fn refused_unknown_alpha_class_pin() {
    assert(try_lower_tr_spec(seq![
        Some(seq!['[', ':', 'a', 'l', 'p', 'h', 'a', ':', ']']),
        Some(seq!['x'])]) == None) by (compute);
}

fn main() {}

} // verus!
