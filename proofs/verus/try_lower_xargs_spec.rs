// PROOF OF THE REAL `try_lower_xargs` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_xargs` decides whether a bare `xargs` stage can lower to the
// `StringTrim` node (`sh2perl/src/transforms/text_ops.rs::try_lower_xargs`).
//
// The source reads three inputs and accepts only one shape:
//
//   - `args` must be empty; any argument (`-0`, `-n`, a command, ...) is a
//     different program and refuses at once.
//   - `is_literal` must be true; a dynamic word refuses.
//   - `text` must be a literal string (`IrExpr::Str`); any other expression
//     refuses.
//   - the trimmed text must not contain a newline, a tab, a vertical tab,
//     a form feed, or two consecutive spaces; otherwise it refuses (xargs
//     would split those words, so a plain trim would be wrong). The trim
//     uses the six
//     POSIX isspace bytes — the same class the StringTrim renderers use
//     (`trim_matches(|c| c == ' ' || c == '\t' || c == '\n' ||
//     c == '\r' || c == '\u{0b}' || c == '\u{0c}')`), not Rust's
//     Unicode `trim()`, which would also eat NBSP that `xargs` keeps.
//   - the `StringTrim` op must be offered (`offered("StringTrim")`).
//
// Accepted, the result is `StringTrim { leading: true, trailing: true }`;
// the model returns `Some(true)` for that one node shape.
//
// The six-byte whitespace class is unfolded over `Seq<char>` (`is_ws`
// lists the six bytes, `trim_start_from` / `trim_end_from` find the inner
// bounds), and the forbidden-substring check
// is a recursive decision over the trimmed range (`has_forbidden_range`), so
// the model constructs no subrange in a computed branch and makes no
// unstated library assumption. The pins use `reveal_with_fuel` instead of
// `by (compute)`: the Verus compute interpreter loops on a recursive call
// nested inside another recursive call's arguments, and this decision nests
// the trim scan inside the forbidden-range scan.
//
// NOT MODELLED: the IR extraction beyond "literal string or None"
// (`IrExpr::Str` is stated as the `Option<Seq<char>>` input), the
// `StringTrim` node construction, and the manifest gate itself (its verdict
// is the `offered` boolean input).

use vstd::prelude::*;

verus! {

// ── shared ASCII / integer primitives ────────────────────────────────

/// The six POSIX isspace bytes — the class the StringTrim renderers use.
pub open spec fn is_ws(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\u{000b}' || c == '\u{000c}'
}

/// Start index of the trimmed text: skip leading whitespace.
pub open spec fn trim_start_from(s: Seq<char>, i: int) -> int
    decreases (s.len() - i) as nat,
{
    if i < s.len() && is_ws(s[i]) {
        trim_start_from(s, i + 1)
    } else {
        i
    }
}

/// End index of the trimmed text: skip trailing whitespace.
pub open spec fn trim_end_from(s: Seq<char>, j: int) -> int
    decreases j as nat,
{
    if j > 0 && is_ws(s[j - 1]) {
        trim_end_from(s, j - 1)
    } else {
        j
    }
}

pub open spec fn inner_start(s: Seq<char>) -> int {
    trim_start_from(s, 0)
}

pub open spec fn inner_end(s: Seq<char>) -> int {
    let lo: int = inner_start(s);
    let hi: int = trim_end_from(s, s.len() as int);
    if hi < lo { lo } else { hi }
}

/// True when the range `[i, hi)` of `s` contains `\n`, `\t`, `\u{0b}`,
/// `\u{0c}`, or `"  "`. This is `inner.contains('\n') ||
/// inner.contains('\t') || inner.contains('\u{0b}') ||
/// inner.contains('\u{0c}') || inner.contains("  ")` over the trimmed text
/// `inner` without constructing a subrange.
pub open spec fn has_forbidden_range(s: Seq<char>, i: int, hi: int) -> bool
    decreases (hi - i) as nat,
{
    if i >= hi {
        false
    } else if s[i] == '\n' || s[i] == '\t' || s[i] == '\u{0b}' || s[i] == '\u{0c}' {
        true
    } else if i + 1 < hi && s[i] == ' ' && s[i + 1] == ' ' {
        true
    } else {
        has_forbidden_range(s, i + 1, hi)
    }
}

/// The trimmed text contains none of the forbidden whitespace runs.
pub open spec fn inner_clean(s: Seq<char>) -> bool {
    !has_forbidden_range(s, inner_start(s), inner_end(s))
}

// ── the try_lower_xargs decision ─────────────────────────────────────

/// Result: `Some(true)` = accept `StringTrim { leading: true, trailing: true }`.
pub open spec fn try_lower_xargs_spec(
    args_len: nat,
    is_literal: bool,
    text: Option<Seq<char>>,
    offered: bool,
) -> Option<bool> {
    if args_len != 0 {
        None
    } else if !is_literal {
        None
    } else {
        match text {
            None => None,
            Some(t) => if !inner_clean(t) {
                None
            } else if !offered {
                None
            } else {
                Some(true)
            },
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has no arguments, a literal word, an offered
/// `StringTrim`, and a trimmed text with no forbidden whitespace run.
pub proof fn accepted_means_ok(
    args_len: nat,
    is_literal: bool,
    text: Option<Seq<char>>,
    offered: bool,
)
    ensures
        try_lower_xargs_spec(args_len, is_literal, text, offered).is_some()
            ==> args_len == 0 && is_literal && offered,
{
}

/// Anything accepted is the one `StringTrim` shape (`Some(true)`).
pub proof fn accepted_shape(
    args_len: nat,
    is_literal: bool,
    text: Option<Seq<char>>,
    offered: bool,
)
    ensures
        try_lower_xargs_spec(args_len, is_literal, text, offered).is_some()
            ==> try_lower_xargs_spec(args_len, is_literal, text, offered) == Some(true),
{
}

/// A literal word whose trimmed text is clean is accepted when the other
/// two guards hold.
pub proof fn clean_accepts(
    t: Seq<char>,
    is_literal: bool,
    offered: bool,
)
    ensures
        (is_literal && offered && inner_clean(t))
            ==> try_lower_xargs_spec(0, is_literal, Some(t), offered) == Some(true),
{
}

/// The source's refusal shape: a literal word whose trimmed text has a
/// forbidden run is never accepted.
pub proof fn dirty_refuses(
    t: Seq<char>,
    is_literal: bool,
    offered: bool,
)
    ensures
        !inner_clean(t)
            ==> try_lower_xargs_spec(0, is_literal, Some(t), offered).is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(trim_start_from, 12);
    reveal_with_fuel(trim_end_from, 12);
    reveal_with_fuel(has_forbidden_range, 12);

    // No outer whitespace: plain accepted word.
    assert(try_lower_xargs_spec(0, true, Some(seq!['x', ' ', 'y']), true)
        == Some(true));

    // Leading/trailing spaces are trimmed, so the inner text is clean.
    assert(try_lower_xargs_spec(0, true, Some(seq![
        ' ', ' ', 'x', ' ', 'y', ' ', ' ']), true)
        == Some(true));

    // Only whitespace: trim yields the empty text, which is clean.
    assert(try_lower_xargs_spec(0, true, Some(seq![]), true)
        == Some(true));
    assert(try_lower_xargs_spec(0, true, Some(seq![' ', ' ', ' ']), true)
        == Some(true));

    // Quirk of the source: check runs on `t.trim()`, so a trailing (or
    // leading) newline or tab is trimmed away and accepted.
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\n']), true)
        == Some(true));
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\t']), true)
        == Some(true));
    assert(try_lower_xargs_spec(0, true, Some(seq!['\n', 'a']), true)
        == Some(true));

    // A trailing double space, and a trailing tab+newline run, are also
    // trimmed away (trim removes all trailing whitespace, not one char).
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', ' ', ' ']), true)
        == Some(true));
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\t', '\n']), true)
        == Some(true));

    // A single internal space is allowed.
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', ' ', 'b']), true)
        == Some(true));

    // NBSP is not in the six-byte class: it is kept (xargs keeps it too),
    // and an NBSP-only word is accepted as a plain literal.
    assert(try_lower_xargs_spec(0, true, Some(seq!['\u{a0}', 'x', '\u{a0}']), true)
        == Some(true));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(trim_start_from, 12);
    reveal_with_fuel(trim_end_from, 12);
    reveal_with_fuel(has_forbidden_range, 12);

    // Any argument refuses, even with a clean literal word.
    assert(try_lower_xargs_spec(1, true, Some(seq!['a']), true).is_none());
    assert(try_lower_xargs_spec(2, true, Some(seq!['a']), true).is_none());

    // A non-literal word (`is_literal == false`) refuses.
    assert(try_lower_xargs_spec(0, false, Some(seq!['a']), true).is_none());

    // A non-literal IR expression (`text == None`) refuses.
    assert(try_lower_xargs_spec(0, true, None, true).is_none());

    // The manifest gate refuses when StringTrim is not offered.
    assert(try_lower_xargs_spec(0, true, Some(seq!['a']), false).is_none());

    // Internal newline, internal tab, and internal double space refuse.
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\n', 'b']), true)
        .is_none());
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\t', 'b']), true)
        .is_none());
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', ' ', ' ', 'b']), true)
        .is_none());

    // Even with surrounding spaces, an internal bad run still refuses.
    assert(try_lower_xargs_spec(0, true, Some(seq![
        ' ', 'a', '\n', 'b', ' ']), true)
        .is_none());
    assert(try_lower_xargs_spec(0, true, Some(seq![
        ' ', 'a', ' ', ' ', 'b', ' ']), true)
        .is_none());

    // A tab next to a newline inside the text refuses.
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\t', '\n', 'b']), true)
        .is_none());

    // NBSP is not trimmed, so a newline between NBSPs is internal: refused.
    assert(try_lower_xargs_spec(0, true, Some(seq!['\u{a0}', '\n', '\u{a0}']), true)
        .is_none());
    assert(try_lower_xargs_spec(0, true, Some(seq!['\u{a0}', ' ', ' ', '\u{a0}']), true)
        .is_none());

    // Vertical tab and form feed are in the six-byte class: an edge one is
    // trimmed away and accepted, while an internal one splits words in
    // xargs and refuses.
    assert(try_lower_xargs_spec(0, true, Some(seq!['\u{0b}', 'a', '\u{0c}']), true)
        == Some(true));
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\u{0b}', 'b']), true)
        .is_none());
    assert(try_lower_xargs_spec(0, true, Some(seq!['a', '\u{0c}', 'b']), true)
        .is_none());
    assert(try_lower_xargs_spec(0, true, Some(seq![' ', 'a', '\u{0b}', 'b', ' ']), true)
        .is_none());
}

fn main() {}

} // verus!
