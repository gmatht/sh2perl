// PROOF OF THE REAL `text_ops` HELPER DECISIONS — sh2perl/src/transforms/text_ops.rs
//
// Covers the five remaining real-function text_ops decisions:
//
//   decode_tr_escapes   `\n \t \r \a \b \f \v \\` decode; any other escape or
//                       a trailing backslash refuses (None).
//   tr_class_members    only the whole-set classes [:lower:] / [:upper:] /
//                       [:digit:]; every other class refuses.
//   decode_echo_escapes bash `echo -e`: fixed escapes, up to three octal digits
//                       (bare NUL refuses), `\x` with up to two hex digits (no
//                       hex digit stays literal `\x`), unknown escapes stay as
//                       backslash + char, `\c`/`\u`/`\U` refuse.
//   seq_text            `seq LAST`, `seq FIRST LAST`, `seq FIRST STEP LAST`
//                       over parsed integer operands: refuse step 0 / wrong
//                       arity / checked-add overflow / more than 4096 lines;
//                       a reversed range writes no lines (no trailing newline).
//   head_count          scan the string args for `-n K` / `-c K`, or `-K`
//                       whose digits parse; `-n` with a non-number refuses at
//                       once, a malformed `-K` is skipped.
//
// The spec unfolds Rust's `parse::<i64>` into ASCII sign + digits with the
// exact i64 range, and expresses the escape/octal/hex/range decisions over
// `Seq<char>` / `Seq<int>`. Each real source function has a matching anchor
// check in `gen_text_ops_decisions_spec.py`.
//
// NOT MODELLED: IR shape extraction (`IrExpr::Str`, `literal_text`, the
// head-arg `filter_map` is modelled as a sequence of options), `str::trim`
// before seq_text's i64 parse, and rendering (`to_string` / `join("\n")`
// text bytes). `seq_text_spec` returns the generated line values; the
// trailing newline is `!lines.is_empty()` as in the source.

use vstd::prelude::*;

verus! {

// ── shared ASCII / integer primitives ────────────────────────────────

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

pub open spec fn prepend(c: char, tail: Option<Seq<char>>) -> Option<Seq<char>> {
    match tail {
        Some(r) => Some(seq![c].add(r)),
        None => None,
    }
}

pub open spec fn prepend2(a: char, b: char, tail: Option<Seq<char>>) -> Option<Seq<char>> {
    match tail {
        Some(r) => Some(seq![a, b].add(r)),
        None => None,
    }
}

// ── decode_tr_escapes ────────────────────────────────────────────────

/// The escape table POSIX `tr` owns: `\n \t \r \a \b \f \v \\`.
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

pub open spec fn decode_tr_escapes_spec(s: Seq<char>) -> Option<Seq<char>> {
    tr_decode(s, 0)
}

// ── tr_class_members ─────────────────────────────────────────────────

pub open spec fn lower_class() -> Seq<char> { seq!['[',':','l','o','w','e','r',':',']'] }
pub open spec fn upper_class() -> Seq<char> { seq!['[',':','u','p','p','e','r',':',']'] }
pub open spec fn digit_class() -> Seq<char> { seq!['[',':','d','i','g','i','t',':',']'] }

/// A run of consecutive ASCII characters starting at `base`.
pub open spec fn alpha_run(base: char, n: nat) -> Seq<char> {
    Seq::new(n, |k: int| (base as int + k) as char)
}

/// The source's match: only the three whole-set classes are carried.
pub open spec fn tr_class_members_spec(s: Seq<char>) -> Option<Seq<char>> {
    if s == lower_class() {
        Some(alpha_run('a', 26))
    } else if s == upper_class() {
        Some(alpha_run('A', 26))
    } else if s == digit_class() {
        Some(alpha_run('0', 10))
    } else {
        None
    }
}

// ── decode_echo_escapes ──────────────────────────────────────────────

pub open spec fn is_oct(c: char) -> bool {
    '0' <= c && c <= '7'
}

pub open spec fn oct_digit(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

pub open spec fn is_hex_digit(c: char) -> bool {
    digit(c) || ('a' <= c && c <= 'f') || ('A' <= c && c <= 'F')
}

pub open spec fn hex_digit(c: char) -> nat {
    if digit(c) {
        digit_val(c)
    } else if 'a' <= c && c <= 'f' {
        ((c as nat) - ('a' as nat) + 10) as nat
    } else {
        ((c as nat) - ('A' as nat) + 10) as nat
    }
}

/// Fixed single-character escapes of `echo -e`.
pub open spec fn fixed_echo(c: char) -> Option<char> {
    if c == 'a' { Some('\u{7}') }
    else if c == 'b' { Some('\u{8}') }
    else if c == 'e' || c == 'E' { Some('\u{1b}') }
    else if c == 'f' { Some('\u{c}') }
    else if c == 'n' { Some('\n') }
    else if c == 'r' { Some('\r') }
    else if c == 't' { Some('\t') }
    else if c == 'v' { Some('\u{b}') }
    else if c == '\\' { Some('\\') }
    else { None }
}

/// The octal loop consumes at most two more digits at `i`.
pub open spec fn oct_consumed(s: Seq<char>, i: int) -> int {
    if i < s.len() && is_oct(s[i]) {
        if i + 1 < s.len() && is_oct(s[i + 1]) { 2 } else { 1 }
    } else {
        0
    }
}

pub open spec fn oct_value(s: Seq<char>, i: int, first: nat) -> nat {
    if i < s.len() && is_oct(s[i]) {
        if i + 1 < s.len() && is_oct(s[i + 1]) {
            first * 64 + oct_digit(s[i]) * 8 + oct_digit(s[i + 1])
        } else {
            first * 8 + oct_digit(s[i])
        }
    } else {
        first
    }
}

/// The `\x` loop consumes at most two hex digits at `i`.
pub open spec fn hex_consumed(s: Seq<char>, i: int) -> int {
    if i < s.len() && is_hex_digit(s[i]) {
        if i + 1 < s.len() && is_hex_digit(s[i + 1]) { 2 } else { 1 }
    } else {
        0
    }
}

pub open spec fn hex_value(s: Seq<char>, i: int) -> nat {
    if i < s.len() && is_hex_digit(s[i]) {
        if i + 1 < s.len() && is_hex_digit(s[i + 1]) {
            hex_digit(s[i]) * 16 + hex_digit(s[i + 1])
        } else {
            hex_digit(s[i])
        }
    } else {
        0
    }
}

pub open spec fn echo_next_oct(s: Seq<char>, i: int) -> int {
    if i + 2 + oct_consumed(s, i + 2) > s.len() as int { s.len() as int }
    else { i + 2 + oct_consumed(s, i + 2) }
}

pub open spec fn echo_next_hex(s: Seq<char>, i: int) -> int {
    if i + 2 + hex_consumed(s, i + 2) > s.len() as int { s.len() as int }
    else { i + 2 + hex_consumed(s, i + 2) }
}

pub open spec fn echo_decode(s: Seq<char>, i: int) -> Option<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(Seq::empty())
    } else if s[i] != '\\' {
        prepend(s[i], echo_decode(s, i + 1))
    } else if i + 1 >= s.len() {
        None
    } else {
        match fixed_echo(s[i + 1]) {
            Some(d) => prepend(d, echo_decode(s, i + 2)),
            None => if is_oct(s[i + 1]) {
                if oct_value(s, i + 2, oct_digit(s[i + 1])) == 0 {
                    None
                } else {
                    prepend((oct_value(s, i + 2, oct_digit(s[i + 1])) as int) as char,
                        echo_decode(s, echo_next_oct(s, i)))
                }
            } else if s[i + 1] == 'x' {
                if hex_consumed(s, i + 2) == 0 {
                    prepend2('\\', 'x', echo_decode(s, i + 2))
                } else if hex_value(s, i + 2) == 0 {
                    None
                } else {
                    prepend((hex_value(s, i + 2) as int) as char,
                        echo_decode(s, echo_next_hex(s, i)))
                }
            } else if s[i + 1] == 'c' || s[i + 1] == 'u' || s[i + 1] == 'U' {
                None
            } else {
                prepend2('\\', s[i + 1], echo_decode(s, i + 2))
            }
        }
    }
}

pub open spec fn decode_echo_escapes_spec(s: Seq<char>) -> Option<Seq<char>> {
    echo_decode(s, 0)
}

// ── seq_text ─────────────────────────────────────────────────────────

pub open spec fn i64_max() -> int { 9223372036854775807 }
pub open spec fn i64_min() -> int { -9223372036854775808 }

/// One generated line, then the checked add of `step`, up to `budget` lines.
/// `budget == 0` with the range still active is the source's
/// `lines.len() >= MAX_LINES` refusal; an overflowing add is `checked_add?`.
pub open spec fn seq_loop(first: int, step: int, last: int, budget: nat) -> Option<Seq<int>>
    decreases budget,
{
    if !((step > 0 && first <= last) || (step < 0 && first >= last)) {
        Some(Seq::empty())
    } else if budget == 0 {
        None
    } else if step > 0 {
        if first + step > i64_max() {
            None
        } else {
            match seq_loop(first + step, step, last, (budget - 1) as nat) {
                Some(rest) => Some(seq![first].add(rest)),
                None => None,
            }
        }
    } else {
        if first + step < i64_min() {
            None
        } else {
            match seq_loop(first + step, step, last, (budget - 1) as nat) {
                Some(rest) => Some(seq![first].add(rest)),
                None => None,
            }
        }
    }
}

/// The source's positional shape selection and step-0 refusal over already
/// parsed operands (`None` is a failed literal/trim/parse).
pub open spec fn seq_text_spec(args: Seq<Option<int>>, budget: nat) -> Option<Seq<int>> {
    if args.len() == 1 {
        match args[0] {
            Some(last) => seq_loop(1, 1, last, budget),
            None => None,
        }
    } else if args.len() == 2 {
        match args[0] {
            Some(first) => match args[1] {
                Some(last) => seq_loop(first, 1, last, budget),
                None => None,
            },
            None => None,
        }
    } else if args.len() == 3 {
        match args[0] {
            Some(first) => match args[1] {
                Some(step) => match args[2] {
                    Some(last) => if step == 0 { None } else { seq_loop(first, step, last, budget) },
                    None => None,
                },
                None => None,
            },
            None => None,
        }
    } else {
        None
    }
}

// ── head_count ───────────────────────────────────────────────────────

/// The source's `filter_map`: non-string args are skipped.
pub open spec fn collect_strs(args: Seq<Option<Seq<char>>>) -> Seq<Seq<char>>
    decreases args.len(),
{
    if args.len() == 0 {
        Seq::empty()
    } else {
        match args[0] {
            Some(s) => seq![s].add(collect_strs(args.skip(1))),
            None => collect_strs(args.skip(1)),
        }
    }
}

pub open spec fn has_ascii_digit_from(s: Seq<char>, start: int) -> bool {
    exists |k: int| start <= k < s.len() && digit(s[k])
}

pub open spec fn head_scan(strs: Seq<Seq<char>>, i: int) -> Option<int>
    decreases (strs.len() - i) as nat,
{
    if i >= strs.len() {
        None
    } else if strs[i] == seq!['-','n'] || strs[i] == seq!['-','c'] {
        if i + 1 < strs.len() {
            parse_i64(strs[i + 1])
        } else {
            head_scan(strs, i + 1)
        }
    } else if strs[i].len() >= 1 && strs[i][0] == '-' {
        if strs[i].len() >= 2 && has_ascii_digit_from(strs[i], 1) {
            match parse_i64_from(strs[i], 1) {
                Some(n) => Some(n),
                None => head_scan(strs, i + 1),
            }
        } else {
            head_scan(strs, i + 1)
        }
    } else {
        head_scan(strs, i + 1)
    }
}

pub open spec fn head_count_spec(args: Seq<Option<Seq<char>>>) -> Option<int> {
    head_scan(collect_strs(args), 0)
}

// ── parse_i64 pins ───────────────────────────────────────────────────

proof fn parse_i64_pins() {
    assert(parse_i64(seq!['4', '2']) == Some(42int)) by (compute);
    assert(parse_i64(seq!['+', '5']) == Some(5int)) by (compute);
    assert(parse_i64(seq!['-', '5']) == Some(-5int)) by (compute);
    assert(parse_i64(seq!['-', '0']) == Some(0int)) by (compute);
    assert(parse_i64(seq!['0']) == Some(0int)) by (compute);
    assert(parse_i64(seq![]).is_none()) by (compute);
    assert(parse_i64(seq!['+']).is_none()) by (compute);
    assert(parse_i64(seq!['-']).is_none()) by (compute);
    assert(parse_i64(seq!['0', 'x']).is_none()) by (compute);
    assert(parse_i64(seq![' ','5']).is_none()) by (compute);
    assert(parse_i64(seq!['9','2','2','3','3','7','2','0','3','6','8','5','4','7','7','5','8','0','7'])
        == Some(9223372036854775807int)) by (compute);
    assert(parse_i64(seq!['9','2','2','3','3','7','2','0','3','6','8','5','4','7','7','5','8','0','8'])
        .is_none()) by (compute);
    assert(parse_i64(seq!['-','9','2','2','3','3','7','2','0','3','6','8','5','4','7','7','5','8','0','8'])
        == Some(-9223372036854775808int)) by (compute);
    assert(parse_i64(seq!['-','9','2','2','3','3','7','2','0','3','6','8','5','4','7','7','5','8','0','9'])
        .is_none()) by (compute);
}

// ── decode_tr_escapes pins ───────────────────────────────────────────

proof fn decode_tr_escapes_pins() {
    assert(decode_tr_escapes_spec(seq!['a', 'b']) == Some(seq!['a','b'])) by (compute);
    assert(decode_tr_escapes_spec(seq!['\\', 'n']) == Some(seq!['\n'])) by (compute);
    assert(decode_tr_escapes_spec(
        seq!['\\','a','\\','b','\\','t','\\','r','\\','f','\\','v','\\','\\'])
        == Some(seq!['\u{7}','\u{8}','\t','\r','\u{c}','\u{b}','\\'])) by (compute);
    // Unknown escapes, octal and a trailing backslash refuse.
    assert(decode_tr_escapes_spec(seq!['\\', 'q']).is_none()) by (compute);
    assert(decode_tr_escapes_spec(seq!['\\', '0']).is_none()) by (compute);
    assert(decode_tr_escapes_spec(seq!['\\', '1', '0', '1']).is_none()) by (compute);
    assert(decode_tr_escapes_spec(seq!['\\', 'x', '4', '1']).is_none()) by (compute);
    assert(decode_tr_escapes_spec(seq!['a', '\\']).is_none()) by (compute);
    assert(decode_tr_escapes_spec(seq!['\\']).is_none()) by (compute);
}

// ── tr_class_members pins ────────────────────────────────────────────

proof fn tr_class_members_pins() {
    assert(tr_class_members_spec(lower_class()) == Some(alpha_run('a', 26)));
    assert(tr_class_members_spec(upper_class()) == Some(alpha_run('A', 26)));
    assert(tr_class_members_spec(digit_class()) == Some(alpha_run('0', 10)));
    let lo = tr_class_members_spec(lower_class()).unwrap();
    assert(lo.len() == 26 && lo[0] == 'a' && lo[25] == 'z');
    let up = tr_class_members_spec(upper_class()).unwrap();
    assert(up.len() == 26 && up[0] == 'A' && up[25] == 'Z');
    let dg = tr_class_members_spec(digit_class()).unwrap();
    assert(dg.len() == 10 && dg[0] == '0' && dg[9] == '9');
    // Other and mixed classes refuse.
    assert(tr_class_members_spec(seq!['[',':','s','p','a','c','e',':',']']).is_none());
    assert(tr_class_members_spec(seq!['[',':','a','l','p','h','a',':',']']).is_none());
    assert(tr_class_members_spec(
        seq!['a','[',':','d','i','g','i','t',':',']']).is_none());
    assert(tr_class_members_spec(Seq::<char>::empty()).is_none()) by (compute);
}

// ── decode_echo_escapes pins ─────────────────────────────────────────

/// Plain text and every fixed single-character escape.
proof fn decode_echo_plain_fixed() {
    reveal_with_fuel(echo_decode, 4);
    assert(decode_echo_escapes_spec(seq!['a', 'b']) == Some(seq!['a','b']));
    assert(decode_echo_escapes_spec(seq!['\\','a']) == Some(seq!['\u{7}']));
    assert(decode_echo_escapes_spec(seq!['\\','b']) == Some(seq!['\u{8}']));
    assert(decode_echo_escapes_spec(seq!['\\','e']) == Some(seq!['\u{1b}']));
    assert(decode_echo_escapes_spec(seq!['\\','E']) == Some(seq!['\u{1b}']));
    assert(decode_echo_escapes_spec(seq!['\\','f']) == Some(seq!['\u{c}']));
    assert(decode_echo_escapes_spec(seq!['\\','n']) == Some(seq!['\n']));
    assert(decode_echo_escapes_spec(seq!['\\','r']) == Some(seq!['\r']));
    assert(decode_echo_escapes_spec(seq!['\\','t']) == Some(seq!['\t']));
    assert(decode_echo_escapes_spec(seq!['\\','v']) == Some(seq!['\u{b}']));
    assert(decode_echo_escapes_spec(seq!['\\','\\']) == Some(seq!['\\']));
}

/// Octal: up to three digits total (the first is the match arm).
proof fn decode_echo_octal() {
    reveal_with_fuel(echo_decode, 4);
    assert(decode_echo_escapes_spec(seq!['\\', '1', '0', '1']) == Some(seq!['A']));
    assert(decode_echo_escapes_spec(seq!['\\', '1', '2']) == Some(seq!['\n']));
    assert(decode_echo_escapes_spec(seq!['\\', '0', '1', '0']) == Some(seq!['\u{8}']));
    // Bare NUL (and zero-valued octal) refuses.
    assert(decode_echo_escapes_spec(seq!['\\', '0']).is_none());
    assert(decode_echo_escapes_spec(seq!['\\', '0', '0']).is_none());
}

/// Hex: up to two digits; no digit keeps literal `\x`; hex NUL refuses.
proof fn decode_echo_hex() {
    reveal_with_fuel(echo_decode, 4);
    assert(decode_echo_escapes_spec(seq!['\\', 'x', '4', '1']) == Some(seq!['A']));
    assert(decode_echo_escapes_spec(seq!['\\', 'x', '1', 'b']) == Some(seq!['\u{1b}']));
    assert(decode_echo_escapes_spec(seq!['\\', 'x', '4']) == Some(seq!['\u{4}']));
    assert(decode_echo_escapes_spec(seq!['\\', 'x']) == Some(seq!['\\','x']));
    assert(decode_echo_escapes_spec(seq!['\\', 'x', 'g']) == Some(seq!['\\','x','g']));
    assert(decode_echo_escapes_spec(seq!['\\', 'x', '0']).is_none());
    assert(decode_echo_escapes_spec(seq!['\\', 'x', '0', '0']).is_none());
}

/// Unknown escapes stay as backslash + char; \c/\u/\U and a trailing
/// backslash refuse.
proof fn decode_echo_unknown_and_refusals() {
    reveal_with_fuel(echo_decode, 4);
    assert(decode_echo_escapes_spec(seq!['\\', 'q']) == Some(seq!['\\','q']));
    assert(decode_echo_escapes_spec(seq!['\\', 'c']).is_none());
    assert(decode_echo_escapes_spec(seq!['\\', 'u', '0', '0', '4', '1']).is_none());
    assert(decode_echo_escapes_spec(seq!['a', '\\']).is_none());
    assert(decode_echo_escapes_spec(seq!['\\']).is_none());
}

// ── seq_text pins and budget law ─────────────────────────────────────

/// With step 1, `budget` lines suffice only if the range is shorter. If the
/// range still has at least one line after `fuel` generated lines, the
/// budget refusal returns None.
proof fn seq_loop_step1_over_budget(first: int, last: int, fuel: nat)
    requires
        first + fuel <= last,
    ensures
        seq_loop(first, 1, last, fuel).is_none(),
    decreases fuel,
{
    if fuel == 0 {
        // first <= last, so the range is active and budget is exhausted.
    } else {
        if first + 1 > i64_max() {
            // checked_add overflows after the first line.
        } else {
            seq_loop_step1_over_budget(first + 1, last, (fuel - 1) as nat);
        }
    }
}

proof fn seq_text_pins() {
    // seq LAST
    assert(seq_text_spec(seq![Some(3int)], 4096) == Some(seq![1int, 2int, 3int])) by (compute);
    // seq FIRST LAST
    assert(seq_text_spec(seq![Some(2int), Some(4int)], 4096)
        == Some(seq![2int, 3int, 4int])) by (compute);
    // seq FIRST STEP LAST (ascending)
    assert(seq_text_spec(seq![Some(1int), Some(2int), Some(5int)], 4096)
        == Some(seq![1int, 3int, 5int])) by (compute);
    // descending
    assert(seq_text_spec(seq![Some(3int), Some(-1int), Some(1int)], 4096)
        == Some(seq![3int, 2int, 1int])) by (compute);
    // reversed positive range writes no lines (trailing_newline == false)
    assert(seq_text_spec(seq![Some(3int), Some(1int)], 4096)
        == Some(Seq::<int>::empty())) by (compute);
    // Step 0, wrong arity and a failed operand refuse.
    assert(seq_text_spec(seq![Some(1int), Some(0int), Some(5int)], 4096).is_none()) by (compute);
    assert(seq_text_spec(seq![], 4096).is_none()) by (compute);
    assert(seq_text_spec(seq![Some(1int), Some(2int), Some(3int), Some(4int)], 4096)
        .is_none()) by (compute);
    assert(seq_text_spec(seq![Some(3int), None], 4096).is_none()) by (compute);
    // checked_add overflow refuses (first = i64::MAX, step = 1).
    assert(seq_text_spec(seq![Some(9223372036854775807int), Some(1int), Some(9223372036854775807int)], 4096)
        .is_none()) by (compute);
    // MAX_LINES = 4096: seq 1 4097 would generate 4097 lines, so it refuses.
    assert(seq_text_spec(seq![Some(1int), Some(4097int)], 4096).is_none()) by {
        seq_loop_step1_over_budget(1, 4097, 4096);
    }
}

// ── head_count pins ──────────────────────────────────────────────────

proof fn head_count_pins() {
    // -n K and -c K
    assert(head_count_spec(seq![
        Some(seq!['-','n']), Some(seq!['5'])]) == Some(5int)) by (compute);
    assert(head_count_spec(seq![
        Some(seq!['-','c']), Some(seq!['2','0'])]) == Some(20int)) by (compute);
    // -K: the parse is stated on the literal slice, then head_scan unfolds.
    assert(parse_i64_from(seq!['-','5'], 1) == Some(5int)) by (compute);
    reveal_with_fuel(head_scan, 2);
    reveal_with_fuel(collect_strs, 2);
    assert(head_count_spec(seq![Some(seq!['-','5'])]) == Some(5int));
    assert(parse_i64_from(seq!['-','0'], 1) == Some(0int)) by (compute);
    assert(head_count_spec(seq![Some(seq!['-','0'])]) == Some(0int));
    assert(parse_i64_from(seq!['-','+','5'], 1) == Some(5int)) by (compute);
    assert(head_count_spec(seq![Some(seq!['-','+','5'])]) == Some(5int));
    // -n with a non-number refuses at once, even if a later arg is valid.
    assert(head_count_spec(seq![
        Some(seq!['-','n']), Some(seq!['x']), Some(seq!['-','3'])]).is_none()) by (compute);
    // -n with no following arg refuses.
    assert(head_count_spec(seq![Some(seq!['-','n'])]).is_none()) by (compute);
    // A malformed -K is skipped; no later shape -> None.
    assert(parse_i64_from(seq!['-','5','x'], 1).is_none()) by (compute);
    reveal_with_fuel(head_scan, 4);
    reveal_with_fuel(collect_strs, 2);
    assert(head_count_spec(seq![Some(seq!['-','5','x'])]).is_none());
    // A later valid shape still wins after a malformed -K.
    assert(parse_i64(seq!['3']) == Some(3int)) by (compute);
    reveal_with_fuel(head_scan, 4);
    reveal_with_fuel(collect_strs, 4);
    assert(head_count_spec(seq![Some(seq!['-','x']), Some(seq!['-','n']), Some(seq!['3'])])
        == Some(3int));
    // First valid shape returns immediately.
    assert(parse_i64_from(seq!['-','3'], 1) == Some(3int)) by (compute);
    assert(head_count_spec(seq![Some(seq!['-','3']), Some(seq!['-','n']), Some(seq!['4'])])
        == Some(3int));
    // Non-string args are skipped by the collect.
    assert(head_count_spec(seq![Some(seq!['-','n']), None, Some(seq!['4'])])
        == Some(4int)) by (compute);
    // No shape -> None.
    assert(head_count_spec(seq![]).is_none()) by (compute);
    assert(head_count_spec(seq![Some(seq!['1','2'])]).is_none()) by (compute);
    assert(head_count_spec(seq![Some(seq!['5'])]).is_none()) by (compute);
    assert(head_count_spec(seq![Some(seq!['-'])]).is_none()) by (compute);
}

fn main() {}

} // verus!
