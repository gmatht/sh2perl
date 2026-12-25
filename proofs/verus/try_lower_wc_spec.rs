// PROOF OF THE REAL `try_lower_wc` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_wc` decides whether a `wc ARGS` stage can lower to a count
// node: `wc -c` / `wc -m` -> StrLen, `wc -l` -> RegCount("\n"),
// `wc -w` -> WordCount.
//
// The source does two passes:
//
//   - first, every argument must be a literal word that starts with '-'
//     (`IrExpr::Str`, or a one-part `Interpolate` whose part is a literal
//     string). A file operand, a dynamic word, an empty string, or a bare
//     word refuses at once (the old code dropped the operand and counted
//     the pipe instead).
//   - then each flag word's characters after the leading '-' are read:
//     'c' or 'm' set the character/byte mode, 'l' sets the line mode, 'w'
//     sets the word mode, and any other character is ignored. The three
//     modes are independent booleans, so `-c -m` is ONE mode but `-l -l`
//     is also one mode, and unknown letters alone (`-q`) set no mode.
//   - exactly one mode must be set (`set_count != 1` refuses): a combined
//     `-lc`, `-lw`, `-cw` or no recognised flag refuses. `-clq` refuses
//     because both c and l are set; `-lq` is accepted as line mode.
//
// NOT MODELLED: the IR extraction beyond literal word-or-None, the
// `StrLen` / `RegCount` / `WordCount` node construction, the
// `trailing_newline` text rewrite for `wc -l`, and the `offered(...)`
// manifest gate. The argument decision is what this spec owns.

use vstd::prelude::*;

verus! {

// ── the try_lower_wc decision ────────────────────────────────────────

/// Read the characters of one flag word after its leading '-'.
/// Result: the three mode booleans (chars, lines, words).
pub open spec fn scan_flag_chars(s: Seq<char>, i: int, c: bool, l: bool, w: bool)
    -> (bool, bool, bool)
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        (c, l, w)
    } else {
        let ch: char = s[i];
        if ch == 'c' || ch == 'm' {
            scan_flag_chars(s, i + 1, true, l, w)
        } else if ch == 'l' {
            scan_flag_chars(s, i + 1, c, true, w)
        } else if ch == 'w' {
            scan_flag_chars(s, i + 1, c, l, true)
        } else {
            scan_flag_chars(s, i + 1, c, l, w)
        }
    }
}

/// The source's argument scan: every argument must be a literal word
/// starting with '-'; then its flag characters update the mode booleans.
pub open spec fn wc_scan(
    args: Seq<Option<Seq<char>>>,
    i: int,
    c: bool,
    l: bool,
    w: bool,
) -> Option<nat>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        wc_finish(c, l, w)
    } else {
        match args[i] {
            None => None,
            Some(s) => if s.len() == 0 || s[0] != '-' {
                None // operand, empty arg, or bare word
            } else {
                let m: (bool, bool, bool) = scan_flag_chars(s, 1, c, l, w);
                wc_scan(args, i + 1, m.0, m.1, m.2)
            },
        }
    }
}

/// Exactly one mode must be set. Result: 1 = StrLen (chars),
/// 2 = RegCount (lines), 3 = WordCount (words).
pub open spec fn wc_finish(c: bool, l: bool, w: bool) -> Option<nat> {
    if c && !l && !w {
        Some(1)
    } else if !c && l && !w {
        Some(2)
    } else if !c && !l && w {
        Some(3)
    } else {
        None
    }
}

pub open spec fn try_lower_wc_spec(args: Seq<Option<Seq<char>>>) -> Option<nat> {
    wc_scan(args, 0, false, false, false)
}

// ── general laws ─────────────────────────────────────────────────────

/// Every argument of the list is a literal word.
pub open spec fn args_are_literal(args: Seq<Option<Seq<char>>>) -> bool {
    forall |k: int| 0 <= k < args.len() ==> args[k].is_some()
}

/// Every argument before position `i` is a literal word.
pub open spec fn literal_prefix(args: Seq<Option<Seq<char>>>, i: int) -> bool {
    forall |k: int| 0 <= k < i && k < args.len() ==> args[k].is_some()
}

pub proof fn scan_laws(
    args: Seq<Option<Seq<char>>>,
    i: int,
    c: bool,
    l: bool,
    w: bool,
)
    requires
        0 <= i,
        literal_prefix(args, i),
    ensures
        wc_scan(args, i, c, l, w).is_some() ==> args_are_literal(args),
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        assert forall |k: int| 0 <= k < args.len() implies args[k].is_some() by {
            assert(k < i);
        };
    } else {
        match args[i] {
            None => {
                assert(wc_scan(args, i, c, l, w) == None);
            }
            Some(s) => {
                if s.len() == 0 || s[0] != '-' {
                    assert(wc_scan(args, i, c, l, w) == None);
                } else {
                    assert(literal_prefix(args, i + 1));
                    let m: (bool, bool, bool) = scan_flag_chars(s, 1, c, l, w);
                    scan_laws(args, i + 1, m.0, m.1, m.2);
                }
            }
        }
    }
}

/// An accepted `wc` has literal words only: the first pass refuses any
/// non-literal argument before reading the flags.
pub proof fn accepted_args_are_literal(args: Seq<Option<Seq<char>>>)
    ensures
        try_lower_wc_spec(args).is_some() ==> args_are_literal(args),
{
    scan_laws(args, 0, false, false, false);
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn accepted_pins() {
    // The three basic modes.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'c'])]) == Some(1)) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'l'])]) == Some(2)) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'w'])]) == Some(3)) by (compute);

    // `-m` is the same mode as `-c`.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'm'])]) == Some(1)) by (compute);

    // Repeated flags: one mode only, accepted.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'l']), Some(seq!['-', 'l'])])
        == Some(2)) by (compute);
    // `-cm` sets the same boolean twice, so it is ONE mode.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'c', 'm'])]) == Some(1)) by (compute);

    // Unknown letters are ignored when exactly one known mode is present;
    // a second dash is one of them, and flag order does not matter.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'q', 'w'])]) == Some(3)) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', '-', 'l'])]) == Some(2)) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'q']), Some(seq!['-', 'c'])])
        == Some(1)) by (compute);
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn refusal_pins() {
    // No flags, or only unknown flags: set_count == 0.
    assert(try_lower_wc_spec(seq![]) == None) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-'])]) == None) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'q'])]) == None) by (compute);

    // Multiple modes: set_count != 1.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'l', 'c'])]) == None) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'c']), Some(seq!['-', 'w'])]) == None)
        by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'c', 'l', 'q'])]) == None) by (compute);

    // File operands, bare words, an empty argument and dynamic words refuse.
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'l']), Some(seq!['f'])]) == None)
        by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['f'])]) == None) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq![])]) == None) by (compute);
    assert(try_lower_wc_spec(seq![Some(seq!['-', 'l']), None]) == None) by (compute);
    assert(try_lower_wc_spec(seq![None]) == None) by (compute);
}

fn main() {}

} // verus!
