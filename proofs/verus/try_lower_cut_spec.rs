// PROOF OF THE REAL `try_lower_cut` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_cut` decides whether a `cut ARGS` stage lowers to the
// `FieldExtract` node. The source works in three steps:
//
//   1. Every argument must be a literal string (`IrExpr::Str`); any other
//      argument refuses at once (a dynamic word cannot be checked for
//      `-d`/`-f`/`-s` here; it used to be dropped by `filter_map`).
//   2. It scans the literal words left to right:
//        - `-dX` sets the delimiter to `X`; a bare `-d` takes the next word
//          as the delimiter when one exists, else keeps the old delimiter;
//        - `-fX` sets the field spec to `X`; a bare `-f` takes the next word
//          as the field spec when one exists, else keeps the old spec;
//        - `-s` sets `suppress_no_delim`;
//        - any other word is ignored.
//      A bare `-d`/`-f` consumes the next word even when that word looks
//      like a flag (`-d -f1` makes the delimiter `-f1` and leaves no field
//      spec, so the command refuses).
//   3. After the scan it refuses when:
//        - the field spec is empty (no `-f`), or
//        - any word is `-c`, `-b`, or starts with `--`
//          (character/byte selection and `--complement` are not modelled by
//          the node), or
//        - `parse_field_spec` refuses the spec or selects no fields.
//      The last word starting with `-o` sets the output delimiter to the
//      rest of that word (possibly empty).
//
// The spec below models steps 1-3 over `Seq<char>`. `parse_field_spec` and
// the empty-selection check are NOT re-proved here; their verdict is the
// `fields_accepted` boolean input (`parse_field_spec` itself is proved in
// `text_ops_field_spec.rs`). The field count (`literal_text(&text)` and
// `split(delimiter).count()`) is part of that verdict and is not modelled.
//
// NOT MODELLED: the IR extraction beyond literal-or-None,
// `parse_field_spec` and its field-count input, the `FieldExtract` node
// construction, and the `cut` per-line execution.

use vstd::prelude::*;

verus! {

// ── source primitives over `Seq<char>` ───────────────────────────────

/// Every argument is a literal string (the source's per-argument check).
pub open spec fn all_literal(args: Seq<Option<Seq<char>>>, i: int) -> bool
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        true
    } else {
        args[i].is_some() && all_literal(args, i + 1)
    }
}

/// The literal strings of `args` in order (only meaningful when every
/// argument is `Some`; a `None` is skipped).
pub open spec fn lits_of(args: Seq<Option<Seq<char>>>, i: int) -> Seq<Seq<char>>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        Seq::empty()
    } else {
        match args[i] {
            Some(s) => seq![s].add(lits_of(args, i + 1)),
            None => lits_of(args, i + 1),
        }
    }
}

/// `s.strip_prefix("-d")`.
pub open spec fn strip_prefix_d(s: Seq<char>) -> Option<Seq<char>> {
    if s.len() >= 2 && s[0] == '-' && s[1] == 'd' {
        Some(s.subrange(2, s.len() as int))
    } else {
        None
    }
}

/// `s.strip_prefix("-f")`.
pub open spec fn strip_prefix_f(s: Seq<char>) -> Option<Seq<char>> {
    if s.len() >= 2 && s[0] == '-' && s[1] == 'f' {
        Some(s.subrange(2, s.len() as int))
    } else {
        None
    }
}

/// `s.strip_prefix("-o")`.
pub open spec fn strip_prefix_o(s: Seq<char>) -> Option<Seq<char>> {
    if s.len() >= 2 && s[0] == '-' && s[1] == 'o' {
        Some(s.subrange(2, s.len() as int))
    } else {
        None
    }
}

/// One word that the source refuses: `-c`, `-b`, or `--...`.
pub open spec fn unsupported_flag(s: Seq<char>) -> bool {
    s == seq!['-', 'c']
        || s == seq!['-', 'b']
        || (s.len() >= 2 && s[0] == '-' && s[1] == '-')
}

/// `args_str.iter().any(...)` over the literal words.
pub open spec fn has_unsupported(lits: Seq<Seq<char>>, i: int) -> bool
    decreases (lits.len() - i) as nat,
{
    if i >= lits.len() {
        false
    } else if unsupported_flag(lits[i]) {
        true
    } else {
        has_unsupported(lits, i + 1)
    }
}

// ── the try_lower_cut decision ───────────────────────────────────────

/// (delimiter, field spec, suppress).
pub type CutScan = (Seq<char>, Seq<char>, bool);

/// (delimiter, field spec, suppress, output delimiter).
pub type CutCfg = (Seq<char>, Seq<char>, bool, Option<Seq<char>>);

/// The source's `while i < args_str.len()` scan.
pub open spec fn cut_scan(
    lits: Seq<Seq<char>>,
    i: int,
    delimiter: Seq<char>,
    fields_str: Seq<char>,
    suppress: bool,
) -> CutScan
    decreases (lits.len() - i) as nat,
{
    if i >= lits.len() {
        (delimiter, fields_str, suppress)
    } else {
        let arg: Seq<char> = lits[i];
        match strip_prefix_d(arg) {
            Some(d) => {
                if d.len() != 0 {
                    cut_scan(lits, i + 1, d, fields_str, suppress)
                } else if i + 1 < lits.len() {
                    cut_scan(lits, i + 2, lits[i + 1], fields_str, suppress)
                } else {
                    cut_scan(lits, i + 1, delimiter, fields_str, suppress)
                }
            }
            None => {
                match strip_prefix_f(arg) {
                    Some(f) => {
                        if f.len() != 0 {
                            cut_scan(lits, i + 1, delimiter, f, suppress)
                        } else if i + 1 < lits.len() {
                            cut_scan(lits, i + 2, delimiter, lits[i + 1], suppress)
                        } else {
                            cut_scan(lits, i + 1, delimiter, fields_str, suppress)
                        }
                    }
                    None => {
                        if arg == seq!['-', 's'] {
                            cut_scan(lits, i + 1, delimiter, fields_str, true)
                        } else {
                            cut_scan(lits, i + 1, delimiter, fields_str, suppress)
                        }
                    }
                }
            }
        }
    }
}

/// The final `-o` loop: the last word starting with `-o` wins.
pub open spec fn last_output_delim(
    lits: Seq<Seq<char>>,
    i: int,
    acc: Option<Seq<char>>,
) -> Option<Seq<char>>
    decreases (lits.len() - i) as nat,
{
    if i >= lits.len() {
        acc
    } else {
        match strip_prefix_o(lits[i]) {
            Some(d) => last_output_delim(lits, i + 1, Some(d)),
            None => last_output_delim(lits, i + 1, acc),
        }
    }
}

/// The whole decision: the literal check, the scan, the empty-spec refusal,
/// the unsupported-flag refusal, the field-spec verdict (as an input), and
/// the output delimiter.
pub open spec fn try_lower_cut_spec(
    args: Seq<Option<Seq<char>>>,
    fields_accepted: bool,
) -> Option<CutCfg> {
    if !all_literal(args, 0) {
        None
    } else {
        let lits: Seq<Seq<char>> = lits_of(args, 0);
        let cfg = cut_scan(lits, 0, seq![','], Seq::empty(), false);
        if cfg.1.len() == 0 {
            None
        } else if has_unsupported(lits, 0) {
            None
        } else if !fields_accepted {
            None
        } else {
            Some((cfg.0, cfg.1, cfg.2, last_output_delim(lits, 0, None)))
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has only literal arguments, a non-empty field spec,
/// no unsupported flag, and the field-spec verdict true.
pub proof fn accepted_means_ok(
    args: Seq<Option<Seq<char>>>,
    fields_accepted: bool,
)
    ensures
        try_lower_cut_spec(args, fields_accepted).is_some()
            ==> all_literal(args, 0)
                && fields_accepted
                && !has_unsupported(lits_of(args, 0), 0)
                && cut_scan(lits_of(args, 0), 0, seq![','], Seq::empty(), false).1.len() != 0,
{
}

/// Anything accepted has literal arguments only.
pub proof fn accepted_args_are_literal(
    args: Seq<Option<Seq<char>>>,
    fields_accepted: bool,
)
    ensures
        try_lower_cut_spec(args, fields_accepted).is_some()
            ==> all_literal(args, 0),
{
}

/// Anything accepted has the one `FieldExtract` shape: the scanned
/// delimiter/suppress, the scanned field spec, and the last `-o` value.
pub proof fn accepted_shape(
    args: Seq<Option<Seq<char>>>,
    fields_accepted: bool,
)
    ensures
        try_lower_cut_spec(args, fields_accepted).is_some()
            ==> try_lower_cut_spec(args, fields_accepted)
                == Some((
                    cut_scan(lits_of(args, 0), 0, seq![','], Seq::empty(), false).0,
                    cut_scan(lits_of(args, 0), 0, seq![','], Seq::empty(), false).1,
                    cut_scan(lits_of(args, 0), 0, seq![','], Seq::empty(), false).2,
                    last_output_delim(lits_of(args, 0), 0, None),
                )),
{
}

/// Any non-literal argument refuses the command.
pub proof fn non_literal_refuses(
    args: Seq<Option<Seq<char>>>,
    fields_accepted: bool,
)
    requires
        !all_literal(args, 0),
    ensures
        try_lower_cut_spec(args, fields_accepted).is_none(),
{
}

/// An unsupported flag anywhere in the literal words refuses the command.
pub proof fn unsupported_refuses(
    args: Seq<Option<Seq<char>>>,
    fields_accepted: bool,
)
    requires
        all_literal(args, 0),
        has_unsupported(lits_of(args, 0), 0),
    ensures
        try_lower_cut_spec(args, fields_accepted).is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(all_literal, 16);
    reveal_with_fuel(lits_of, 16);
    reveal_with_fuel(cut_scan, 16);
    reveal_with_fuel(has_unsupported, 16);
    reveal_with_fuel(last_output_delim, 16);

    // Separate `-d` and `-f` operands, default delta after the scan.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'd']), Some(seq![':']), Some(seq!['-', 'f', '1'])], true)
        == Some((seq![':'], seq!['1'], false, None)));

    // Attached forms; a multi-character delimiter is kept whole.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'd', ':', ':']), Some(seq!['-', 'f', '1', ',', '3'])], true)
        == Some((seq![':', ':'], seq!['1', ',', '3'], false, None)));

    // `-s` sets suppress, and the order of `-f` and `-s` does not matter.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '2']), Some(seq!['-', 's'])], true)
        == Some((seq![','], seq!['2'], true, None)));

    // `-o` sets the output delimiter; the last `-o` wins.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'o', '|'])], true)
        == Some((seq![','], seq!['1'], false, Some(seq!['|']))));
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'o', '|']), Some(seq!['-', 'o'])], true)
        == Some((seq![','], seq!['1'], false, Some(seq![]))));
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'o', '|']), Some(seq!['-', 'o', ':', 'x'])], true)
        == Some((seq![','], seq!['1'], false, Some(seq![':', 'x']))));

    // A bare `-o` is a valid empty `strip_prefix("-o")`.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'o'])], true)
        == Some((seq![','], seq!['1'], false, Some(seq![]))));

    // Unknown words are ignored, and a later `-f` overwrites an earlier one.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'x']), Some(seq!['-', 'f', '1']), Some(seq!['-', 'f', '4'])], true)
        == Some((seq![','], seq!['4'], false, None)));

    // A trailing bare `-d` / `-f` with no operand keeps the old value.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'd'])], true)
        == Some((seq![','], seq!['1'], false, None)));
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'd', ':']), Some(seq!['-', 'f', '1']), Some(seq!['-', 'f'])], true)
        == Some((seq![':'], seq!['1'], false, None)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(all_literal, 16);
    reveal_with_fuel(lits_of, 16);
    reveal_with_fuel(cut_scan, 16);
    reveal_with_fuel(has_unsupported, 16);
    reveal_with_fuel(last_output_delim, 16);

    // No field spec at all: no args, a delimiter only, or a bare `-f`.
    assert(try_lower_cut_spec(seq![], true).is_none());
    assert(try_lower_cut_spec(seq![Some(seq!['-', 'd', ':'])], true).is_none());
    assert(try_lower_cut_spec(seq![Some(seq!['-', 'f'])], true).is_none());

    // Quirk: a bare `-d` consumes the next word even when it looks like a
    // flag, so `cut -d -f1` sets the delimiter to `-f1` and has no fields.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'd']), Some(seq!['-', 'f', '1'])], true)
        .is_none());

    // `-c`, `-b`, and any `--...` word refuse, even with a valid field spec.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'c'])], true).is_none());
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', 'b'])], true).is_none());
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']),
            Some(seq!['-', '-', 'c', 'o', 'm', 'p', 'l', 'e', 'm', 'e', 'n', 't'])], true)
        .is_none());
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), Some(seq!['-', '-'])], true).is_none());

    // A `-c` word consumed as a delimiter operand is still refused later.
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'd']), Some(seq!['-', 'c']), Some(seq!['-', 'f', '1'])], true)
        .is_none());

    // `parse_field_spec` refusing, or selecting no fields, refuses.
    assert(try_lower_cut_spec(seq![Some(seq!['-', 'f', '1'])], false).is_none());
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'd', ':']), Some(seq!['-', 'f', '1'])], false)
        .is_none());

    // Any non-literal argument refuses, even when the literal words alone
    // would form a valid `-f1` command.
    assert(try_lower_cut_spec(seq![Some(seq!['-', 'f', '1']), None], true).is_none());
    assert(try_lower_cut_spec(seq![None, Some(seq!['-', 'f', '1'])], true).is_none());
    assert(try_lower_cut_spec(
        seq![Some(seq!['-', 'f', '1']), None, Some(seq!['-', 's'])], true)
        .is_none());
}

fn main() {}

} // verus!
