// PROOF OF THE REAL `try_lower_cut` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_cut` decides whether a `cut ARGS` stage lowers to the
// `FieldExtract` node. The source works in three steps:
//
//   1. It collects the literal-string arguments with a `filter_map` (only
//      `IrExpr::Str` is kept; every other argument is DROPPED, not refused).
//   2. It scans the collected words left to right:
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
//        - any collected word is `-c`, `-b`, or starts with `--`
//          (character/byte selection and `--complement` are not modelled by
//          the node), or
//        - `parse_field_spec` refuses the spec or selects no fields.
//      The last collected word starting with `-o` sets the output delimiter
//      to the rest of that word (possibly empty).
//
// The spec below models steps 1-3 over `Seq<char>`. The `filter_map` is
// modelled by the caller passing the collected literal words (the source's
// dropped non-literal arguments are NOT modelled: the input is the collected
// word list). `parse_field_spec` and the empty-selection check are NOT
// re-proved here; their verdict is the `fields_accepted` boolean input
// (`parse_field_spec` itself is proved in `text_ops_field_spec.rs`). The
// field count (`literal_text(&text)` and `split(delimiter).count()`) is part
// of that verdict and is not modelled.
//
// NOT MODELLED: the `filter_map` drop of non-literal arguments,
// `parse_field_spec` and its field-count input, the `FieldExtract` node
// construction, and the `cut` per-line execution.

use vstd::prelude::*;

verus! {

// ── source primitives over `Seq<char>` ───────────────────────────────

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

/// One collected word that the source refuses: `-c`, `-b`, or `--...`.
pub open spec fn unsupported_flag(s: Seq<char>) -> bool {
    s == seq!['-', 'c']
        || s == seq!['-', 'b']
        || (s.len() >= 2 && s[0] == '-' && s[1] == '-')
}

/// `args_str.iter().any(...)` over the collected literal words.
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

/// The final `-o` loop: the last collected word starting with `-o` wins.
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

/// The whole decision: the scan, then the empty-spec refusal, the
/// unsupported-flag refusal, the field-spec verdict (as an input), and the
/// output delimiter.
pub open spec fn try_lower_cut_spec(
    lits: Seq<Seq<char>>,
    fields_accepted: bool,
) -> Option<CutCfg> {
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

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has a non-empty field spec, no unsupported flag, and
/// the field-spec verdict true.
pub proof fn accepted_means_ok(
    lits: Seq<Seq<char>>,
    fields_accepted: bool,
)
    ensures
        try_lower_cut_spec(lits, fields_accepted).is_some()
            ==> fields_accepted
                && !has_unsupported(lits, 0)
                && cut_scan(lits, 0, seq![','], Seq::empty(), false).1.len() != 0,
{
}

/// Anything accepted has the one `FieldExtract` shape: the scanned
/// delimiter/suppress, the scanned field spec, and the last `-o` value.
pub proof fn accepted_shape(
    lits: Seq<Seq<char>>,
    fields_accepted: bool,
)
    ensures
        try_lower_cut_spec(lits, fields_accepted).is_some()
            ==> try_lower_cut_spec(lits, fields_accepted)
                == Some((
                    cut_scan(lits, 0, seq![','], Seq::empty(), false).0,
                    cut_scan(lits, 0, seq![','], Seq::empty(), false).1,
                    cut_scan(lits, 0, seq![','], Seq::empty(), false).2,
                    last_output_delim(lits, 0, None),
                )),
{
}

/// An unsupported flag anywhere in the collected words refuses the command.
pub proof fn unsupported_refuses(
    lits: Seq<Seq<char>>,
    fields_accepted: bool,
)
    requires
        has_unsupported(lits, 0),
    ensures
        try_lower_cut_spec(lits, fields_accepted).is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(cut_scan, 12);
    reveal_with_fuel(has_unsupported, 12);
    reveal_with_fuel(last_output_delim, 12);

    // Separate `-d` and `-f` operands, default delta after the scan.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'd'], seq![':'], seq!['-', 'f', '1']], true)
        == Some((seq![':'], seq!['1'], false, None)));

    // Attached forms; a multi-character delimiter is kept whole.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'd', ':', ':'], seq!['-', 'f', '1', ',', '3']], true)
        == Some((seq![':', ':'], seq!['1', ',', '3'], false, None)));

    // `-s` sets suppress, and the order of `-f` and `-s` does not matter.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '2'], seq!['-', 's']], true)
        == Some((seq![','], seq!['2'], true, None)));

    // `-o` sets the output delimiter; the last `-o` wins.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'o', '|']], true)
        == Some((seq![','], seq!['1'], false, Some(seq!['|']))));
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'o', '|'], seq!['-', 'o']], true)
        == Some((seq![','], seq!['1'], false, Some(seq![]))));
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'o', '|'], seq!['-', 'o', ':']], true)
        == Some((seq![','], seq!['1'], false, Some(seq![':']))));

    // A bare `-o` is a valid empty `strip_prefix("-o")`.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'o']], true)
        == Some((seq![','], seq!['1'], false, Some(seq![]))));

    // Unknown words are ignored, and a later `-f` overwrites an earlier one.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'x'], seq!['-', 'f', '1'], seq!['-', 'f', '4']], true)
        == Some((seq![','], seq!['4'], false, None)));

    // A trailing bare `-d` / `-f` with no operand keeps the old value.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'd']], true)
        == Some((seq![','], seq!['1'], false, None)));
    assert(try_lower_cut_spec(
        seq![seq!['-', 'd', ':'], seq!['-', 'f', '1'], seq!['-', 'f']], true)
        == Some((seq![':'], seq!['1'], false, None)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(cut_scan, 12);
    reveal_with_fuel(has_unsupported, 12);
    reveal_with_fuel(last_output_delim, 12);

    // No field spec at all: no args, a delimiter only, or a bare `-f`.
    assert(try_lower_cut_spec(seq![], true).is_none());
    assert(try_lower_cut_spec(seq![seq!['-', 'd', ':']], true).is_none());
    assert(try_lower_cut_spec(seq![seq!['-', 'f']], true).is_none());

    // Quirk: a bare `-d` consumes the next word even when it looks like a
    // flag, so `cut -d -f1` sets the delimiter to `-f1` and has no fields.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'd'], seq!['-', 'f', '1']], true)
        .is_none());

    // `-c`, `-b`, and any `--...` word refuse, even with a valid field spec.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'c']], true).is_none());
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', 'b']], true).is_none());
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', '-', 'c', 'o', 'm', 'p', 'l', 'e', 'm', 'e', 'n', 't']], true)
        .is_none());
    assert(try_lower_cut_spec(
        seq![seq!['-', 'f', '1'], seq!['-', '-']], true).is_none());

    // A `-c` word consumed as a delimiter operand is still refused later.
    assert(try_lower_cut_spec(
        seq![seq!['-', 'd'], seq!['-', 'c'], seq!['-', 'f', '1']], true)
        .is_none());

    // `parse_field_spec` refusing, or selecting no fields, refuses.
    assert(try_lower_cut_spec(seq![seq!['-', 'f', '1']], false).is_none());
    assert(try_lower_cut_spec(
        seq![seq!['-', 'd', ':'], seq!['-', 'f', '1']], false)
        .is_none());
}

fn main() {}

} // verus!
