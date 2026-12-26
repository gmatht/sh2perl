// PROOF OF THE REAL `try_normalize_let_cond` AND `let_cond_from_text`
// sh2perl/src/transforms/text_ops.rs
//
// `try_normalize_let_cond(args)` recognises `exec("let", [TEXT])` in
// condition position and asks `let_cond_from_text(TEXT)` to parse it:
//   - `args` must be EXACTLY two elements: a `Str(n)` and an `Array(wa)`;
//   - `n` must equal `"let"`;
//   - `wa` must be EXACTLY one element and it must be `Str(text)`;
//   - the result is `let_cond_from_text(text)`.
// Any other length, head, or argv shape refuses.
//
// `let_cond_from_text(text)` first guards against "assignment-shaped" text:
// when `text` contains `'='` and does not start with an ASCII digit, it
// trims the leading non-word characters (anything outside ASCII alphanumeric
// and `'_'`) and refuses only when the trimmed body starts with `'='`.
// Then it parses `text` with `parse_arith` and accepts iff that parser
// accepts, returning `Arith(ast)`.
//
// KEY RESULT: the assignment-shaped guard is DEAD CODE. `trim_start_matches`
// removes every leading non-word character, and `'='` is not a word
// character, so a non-empty trimmed body always starts with a word character
// and can never start with `'='`. Therefore `let_cond_from_text(text)` is
// exactly "accept iff `parse_arith(text)` accepts", for EVERY text, and the
// `text.contains('=') && !first-is-digit` test changes no outcome. This is
// proved as `let_cond_ignores_assignment_guard` and pinned in both
// directions (including `"x=1"` and `" =1"`), and the drift guard records the
// exact source lines so a future fix to the guard turns it red.
//
// `parse_arith` is a separate Rust parser (not modelled here): its verdict
// is the `parse_ok: bool` input, and the result AST is abstracted as
// `Cond::Arith`. The trim decision is unfolded over `Seq<char>`
// (`is_word`, `trim_nons`, `has_eq`, `first_is_digit`, `starts_eq`).
//
// Negative control (measured on a /tmp copy): making
// `let_cond_from_text_spec` ignore `parse_ok` gives 12 verified, 3 errors
// (including `let_cond_ignores_assignment_guard` and core/wrapper pins);
// the restored file gives 15 verified, 0 errors.
//
// NOT MODELLED: the IR extraction beyond the three element shapes,
// `parse_arith` itself, construction of the AST, and runtime execution.

use vstd::prelude::*;

verus! {

/// The abstract accepted result: `Some(IrExpr::Arith(ast, None))`.
pub enum Cond {
    Arith,
}

/// One argument word inside the `let` argv array.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// One element of the `try_normalize_let_cond` argument slice.
pub enum TheExpr {
    Str(Seq<char>),
    Array(Seq<Arg>),
    Other,
}

// ── the text primitives (unfolded over Seq<char>) ────────────────────

/// `char::is_ascii_digit`: the ASCII range `'0'..='9'`.
pub open spec fn is_ascii_digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

/// `char::is_ascii_alphanumeric`: ASCII letters and digits.
pub open spec fn is_ascii_alphanumeric(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z') || ('0' <= c && c <= '9')
}

/// The predicate of `trim_start_matches`: a character is KEPT when it is
/// ASCII alphanumeric or `'_'`.
pub open spec fn is_word(c: char) -> bool {
    is_ascii_alphanumeric(c) || c == '_'
}

/// `text.contains('=')`.
pub open spec fn has_eq(text: Seq<char>) -> bool
    decreases text.len(),
{
    if text.len() == 0 {
        false
    } else {
        text[0] == '=' || has_eq(text.subrange(1, text.len() as int))
    }
}

/// `matches!(text.chars().next(), Some(c) if c.is_ascii_digit())`.
pub open spec fn first_is_digit(text: Seq<char>) -> bool {
    text.len() > 0 && is_ascii_digit(text[0])
}

/// `text.trim_start_matches(|c| !is_word(c))`: drop leading non-word
/// characters, returning the remaining suffix.
pub open spec fn trim_nons(text: Seq<char>) -> Seq<char>
    decreases text.len(),
{
    if text.len() == 0 || is_word(text[0]) {
        text
    } else {
        trim_nons(text.subrange(1, text.len() as int))
    }
}

/// `body.starts_with('=')`.
pub open spec fn starts_eq(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '='
}

// ── the let_cond_from_text decision ──────────────────────────────────

/// The real decision of `let_cond_from_text`, with `parse_arith`'s verdict
/// as the `parse_ok` input.
pub open spec fn let_cond_from_text_spec(text: Seq<char>, parse_ok: bool) -> Option<Cond> {
    if has_eq(text) && !first_is_digit(text) {
        if starts_eq(trim_nons(text)) {
            None
        } else if parse_ok {
            Some(Cond::Arith)
        } else {
            None
        }
    } else if parse_ok {
        Some(Cond::Arith)
    } else {
        None
    }
}

// ── the try_normalize_let_cond decision ──────────────────────────────

/// The TEXT extracted from the argument slice, or None when the shape is
/// refused: exactly `[Str("let"), Array([Str(text)])]`.
pub open spec fn let_text_of(args: Seq<TheExpr>) -> Option<Seq<char>> {
    if args.len() != 2 {
        None
    } else {
        match args[0] {
            TheExpr::Str(n) => {
                if n != seq!['l', 'e', 't'] {
                    None
                } else {
                    match args[1] {
                        TheExpr::Array(wa) => {
                            if wa.len() != 1 {
                                None
                            } else {
                                match wa[0] {
                                    Arg::Str(t) => Some(t),
                                    Arg::Other => None,
                                }
                            }
                        },
                        _ => None,
                    }
                }
            },
            _ => None,
        }
    }
}

/// The real decision of `try_normalize_let_cond`.
pub open spec fn try_normalize_let_cond_spec(
    args: Seq<TheExpr>,
    parse_ok: bool,
) -> Option<Cond> {
    match let_text_of(args) {
        Some(t) => let_cond_from_text_spec(t, parse_ok),
        None => None,
    }
}

/// Shape predicate: the first element is the literal word `"let"`.
pub open spec fn head_is_let(e: TheExpr) -> bool {
    match e {
        TheExpr::Str(n) => n == seq!['l', 'e', 't'],
        _ => false,
    }
}

/// Shape predicate: the second element is a one-element Array holding a Str.
pub open spec fn second_is_one_str(e: TheExpr) -> bool {
    match e {
        TheExpr::Array(wa) => {
            wa.len() == 1 && match wa[0] {
                Arg::Str(_) => true,
                Arg::Other => false,
            }
        },
        _ => false,
    }
}

// ── general laws: the trim and the dead guard ────────────────────────

/// Every non-empty trimmed suffix starts with a word character.
pub proof fn trim_nons_first_is_word(text: Seq<char>)
    ensures
        trim_nons(text).len() > 0 ==> is_word(trim_nons(text)[0]),
    decreases text.len(),
{
    if text.len() == 0 {
    } else if is_word(text[0]) {
        reveal_with_fuel(trim_nons, 1);
        assert(trim_nons(text) == text);
    } else {
        trim_nons_first_is_word(text.subrange(1, text.len() as int));
        assert(trim_nons(text) == trim_nons(text.subrange(1, text.len() as int)));
    }
}

/// The trimmed body can never start with `'='`: `'='` is not a word
/// character, so `body.starts_with('=')` is unreachable.
pub proof fn assignment_guard_is_dead(text: Seq<char>)
    ensures
        !(has_eq(text) && !first_is_digit(text)) || !starts_eq(trim_nons(text)),
{
    trim_nons_first_is_word(text);
    if starts_eq(trim_nons(text)) {
        assert(trim_nons(text).len() > 0);
        assert(is_word(trim_nons(text)[0]));
        assert(is_word('=') == false);
    }
}

/// The core decision ignores the assignment-shaped guard entirely: it
/// accepts iff `parse_arith` accepts.
pub proof fn let_cond_ignores_assignment_guard(text: Seq<char>, parse_ok: bool)
    ensures
        let_cond_from_text_spec(text, parse_ok)
            == (if parse_ok { Some(Cond::Arith) } else { None }),
{
    if parse_ok {
        if has_eq(text) && !first_is_digit(text) {
            assignment_guard_is_dead(text);
            assert(!starts_eq(trim_nons(text)));
            assert(let_cond_from_text_spec(text, parse_ok) == Some(Cond::Arith));
        } else {
            assert(let_cond_from_text_spec(text, parse_ok) == Some(Cond::Arith));
        }
    } else {
        if has_eq(text) && !first_is_digit(text) {
            assignment_guard_is_dead(text);
            assert(!starts_eq(trim_nons(text)));
            assert(let_cond_from_text_spec(text, parse_ok) == None);
        } else {
            assert(let_cond_from_text_spec(text, parse_ok) == None);
        }
    }
}

// ── general laws: try_normalize_let_cond ─────────────────────────────

/// Any extracted TEXT has the exact argument shape.
pub proof fn let_text_implies_shape(args: Seq<TheExpr>)
    ensures
        let_text_of(args).is_some() ==> args.len() == 2,
        let_text_of(args).is_some() ==> head_is_let(args[0]),
        let_text_of(args).is_some() ==> second_is_one_str(args[1]),
{
    if args.len() == 2 {
        match args[0] {
            TheExpr::Str(n) => {
                if n == seq!['l', 'e', 't'] {
                    match args[1] {
                        TheExpr::Array(wa) => {
                            if wa.len() == 1 {
                                match wa[0] {
                                    Arg::Str(t) => {},
                                    Arg::Other => {},
                                }
                            }
                        },
                        _ => {},
                    }
                }
            },
            _ => {},
        }
    }
}

/// A well-formed argument slice always yields its single TEXT.
pub proof fn let_text_of_shape(args: Seq<TheExpr>)
    requires
        args.len() == 2,
        head_is_let(args[0]),
        second_is_one_str(args[1]),
    ensures
        let_text_of(args).is_some(),
{
    match args[0] {
        TheExpr::Str(n) => {},
        _ => {},
    }
    match args[1] {
        TheExpr::Array(wa) => {},
        _ => {},
    }
}

/// Accepted implies a well-formed shape.
pub proof fn accepted_means_shape(args: Seq<TheExpr>, parse_ok: bool)
    ensures
        try_normalize_let_cond_spec(args, parse_ok).is_some()
            ==> (args.len() == 2 && head_is_let(args[0]) && second_is_one_str(args[1])),
{
    if let_text_of(args).is_some() {
        let_text_implies_shape(args);
    }
}

/// Accepted implies `parse_arith` accepted.
pub proof fn accepted_means_parse_ok(args: Seq<TheExpr>, parse_ok: bool)
    ensures
        try_normalize_let_cond_spec(args, parse_ok).is_some() ==> parse_ok,
{
    if let_text_of(args).is_some() {
        let t = let_text_of(args).unwrap();
        let_cond_ignores_assignment_guard(t, parse_ok);
    }
}

/// When the shape is well formed and `parse_arith` accepts, the result is
/// the `Arith` node.
pub proof fn accepted_when_shape_and_parse(args: Seq<TheExpr>, parse_ok: bool)
    requires
        args.len() == 2,
        head_is_let(args[0]),
        second_is_one_str(args[1]),
        parse_ok,
    ensures
        try_normalize_let_cond_spec(args, parse_ok) == Some(Cond::Arith),
{
    let_text_of_shape(args);
    let t = let_text_of(args).unwrap();
    let_cond_ignores_assignment_guard(t, parse_ok);
}

/// A malformed argument slice refuses regardless of the parse verdict.
pub proof fn bad_shape_refuses(args: Seq<TheExpr>, parse_ok: bool)
    requires
        let_text_of(args).is_none(),
    ensures
        try_normalize_let_cond_spec(args, parse_ok).is_none(),
{
}

/// When the shape matches but `parse_arith` refuses, the result is None.
pub proof fn parse_refusal_blocks(args: Seq<TheExpr>)
    requires
        args.len() == 2,
        head_is_let(args[0]),
        second_is_one_str(args[1]),
    ensures
        try_normalize_let_cond_spec(args, false).is_none(),
{
    let_text_of_shape(args);
    let t = let_text_of(args).unwrap();
    let_cond_ignores_assignment_guard(t, false);
}

// ── pins: the core decision ──────────────────────────────────────────

pub proof fn core_pins() {
    reveal_with_fuel(trim_nons, 3);
    let assign: Seq<char> = seq!['x', '=', '1'];
    let signed: Seq<char> = seq!['1', '=', '2'];
    let spaced: Seq<char> = seq![' ', '=', '1'];
    let expr: Seq<char> = seq!['i', '<', '3'];
    let empty: Seq<char> = Seq::empty();

    // The comment calls assignment-shaped text a refusal, but the leading
    // word keeps the trimmed body from starting with '=': with a parseable
    // text `x=1` is NOT refused by the guard, and with a refused parse it
    // refuses only because parse_arith refused.
    assert(let_cond_from_text_spec(assign, true) == Some(Cond::Arith));
    assert(let_cond_from_text_spec(assign, false).is_none());

    // A leading digit skips the guard in the source; same outcome.
    assert(let_cond_from_text_spec(signed, true) == Some(Cond::Arith));
    assert(let_cond_from_text_spec(signed, false).is_none());

    // Leading spaces and '=' are trimmed away by trim_start_matches, so the
    // body is "1" and the guard still cannot fire.
    assert(trim_nons(spaced) == seq!['1']);
    assert(!starts_eq(trim_nons(spaced)));
    assert(let_cond_from_text_spec(spaced, true) == Some(Cond::Arith));

    // A condition with no '=' skips the guard.
    assert(let_cond_from_text_spec(expr, true) == Some(Cond::Arith));
    assert(let_cond_from_text_spec(expr, false).is_none());

    // Empty text: the guard cannot run (no '='), so only parse_arith decides.
    assert(!has_eq(empty));
    assert(let_cond_from_text_spec(empty, true) == Some(Cond::Arith));
    assert(let_cond_from_text_spec(empty, false).is_none());
}

// ── pins: the wrapper decision ───────────────────────────────────────

pub proof fn wrapper_pins() {
    let good: Seq<TheExpr> = seq![
        TheExpr::Str(seq!['l', 'e', 't']),
        TheExpr::Array(seq![Arg::Str(seq!['i', '<', '3'])]),
    ];
    assert(let_text_of(good) == Some(seq!['i', '<', '3']));
    assert(try_normalize_let_cond_spec(good, true) == Some(Cond::Arith));
    assert(try_normalize_let_cond_spec(good, false).is_none());

    // Wrong arity: empty, one element, three elements.
    assert(try_normalize_let_cond_spec(Seq::empty(), true).is_none());
    assert(try_normalize_let_cond_spec(
        seq![TheExpr::Str(seq!['l', 'e', 't'])], true,
    ).is_none());
    assert(try_normalize_let_cond_spec(
        seq![
            TheExpr::Str(seq!['l', 'e', 't']),
            TheExpr::Array(seq![Arg::Str(seq!['1'])]),
            TheExpr::Other,
        ],
        true,
    ).is_none());

    // Wrong head name, or a non-Str head.
    assert(try_normalize_let_cond_spec(
        seq![
            TheExpr::Str(seq!['e', 'c', 'h', 'o']),
            TheExpr::Array(seq![Arg::Str(seq!['1'])]),
        ],
        true,
    ).is_none());
    assert(try_normalize_let_cond_spec(
        seq![TheExpr::Other, TheExpr::Array(seq![Arg::Str(seq!['1'])])],
        true,
    ).is_none());

    // Second argument is not an Array.
    assert(try_normalize_let_cond_spec(
        seq![
            TheExpr::Str(seq!['l', 'e', 't']),
            TheExpr::Str(seq!['1']),
        ],
        true,
    ).is_none());
    assert(try_normalize_let_cond_spec(
        seq![TheExpr::Str(seq!['l', 'e', 't']), TheExpr::Other],
        true,
    ).is_none());

    // Argv is empty, has two words, or its single word is not a Str.
    assert(try_normalize_let_cond_spec(
        seq![
            TheExpr::Str(seq!['l', 'e', 't']),
            TheExpr::Array(Seq::empty()),
        ],
        true,
    ).is_none());
    assert(try_normalize_let_cond_spec(
        seq![
            TheExpr::Str(seq!['l', 'e', 't']),
            TheExpr::Array(seq![Arg::Str(seq!['1']), Arg::Str(seq!['2'])]),
        ],
        true,
    ).is_none());
    assert(try_normalize_let_cond_spec(
        seq![
            TheExpr::Str(seq!['l', 'e', 't']),
            TheExpr::Array(seq![Arg::Other]),
        ],
        true,
    ).is_none());
}

fn main() {}

} // verus!
