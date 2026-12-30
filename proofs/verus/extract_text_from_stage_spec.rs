// PROOF OF THE REAL `extract_text_from_stage`
// sh2perl/src/transforms/text_ops.rs
//
// `extract_text_from_stage` decides whether a pipeline stage is a known text
// producer and returns its `TextSource`. In source order:
//
//   1. A single `Expr` statement whose `const_printf_output` is `Some(raw)`:
//      the exact printf bytes. A trailing `\n` is stripped and recorded in
//      `trailing_newline`; `is_literal` is true. This arm runs BEFORE the
//      command match, so it wins over `echo`/`seq`/literal shapes.
//   2. A single `exec`/`builtin` call with `[Str(name), Array(args)]`:
//        - `echo`: scan leading literal flags (`-n` clears trailing newline,
//          `-e`/`-E` set escapes with the last one winning; any other first
//          argument stops the scan). Then `join_echo_args(rest)?`. Without
//          escapes, the joined expression is the text and `is_literal` is
//          true only for a `Str` join. With escapes, the joined text must be
//          a literal and `decode_echo_escapes` must accept; the decoded text
//          is a literal with the scanned `trailing_newline`.
//        - `seq`: return `seq_text(args)` verbatim.
//        - any other name: refuse (`None`).
//   3. Any other single `Expr` statement: a literal `Str` or an all-literal
//      `Interpolate` is accepted with `trailing_newline: true` and
//      `is_literal: true`; anything else refuses.
//   4. Any other statement list refuses.
//
// The model takes the helper verdicts as inputs: `JoinOut` is the verdict of
// `join_echo_args(rest)`, `decode_out` is the verdict of
// `decode_echo_escapes` on the literal joined text, and `seq_out` is the
// verdict of `seq_text(args)`. `CallShape` is present only when the source's
// `exec`/`builtin` + `[Str(name), Array(args)]` destructuring succeeds.
//
// NOT MODELLED: the IR extraction beyond the shapes above, `const_printf_output`
// itself, `join_echo_args`, `decode_echo_escapes`, `seq_text`, `literal_text`,
// string copying, and runtime execution.

use vstd::prelude::*;

verus! {

/// One command argument: a literal string, or anything else.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// A text expression: a literal string, an all-literal interpolation, or
/// any other expression.
pub enum TextVal {
    Str(Seq<char>),
    InterpLit,
    Other,
}

/// The returned source shape.
pub struct TextSource {
    pub text: TextVal,
    pub trailing_newline: bool,
    pub is_literal: bool,
}

/// What a single `Expr` statement is.
pub enum ExprKind {
    Str(Seq<char>),
    InterpLit,
    Other,
}

/// A successful `exec`/`builtin` + `[Str(name), Array(args)]` destructuring.
pub struct CallShape {
    pub name: Seq<char>,
    pub args: Seq<Arg>,
}

/// The input stage shape.
pub enum Shape {
    /// Not exactly one `Expr` statement (or the statement has one of the
    /// refused expression shapes).
    NotSingle,
    /// Exactly one `Expr` statement. `printf_raw` is the verdict of
    /// `const_printf_output(e)`; `call` is present when the shell-call
    /// destructuring succeeds; `expr_kind` is the plain expression shape.
    Single {
        printf_raw: Option<Seq<char>>,
        call: Option<CallShape>,
        expr_kind: ExprKind,
    },
}

/// The verdict of `join_echo_args(rest)`.
pub enum JoinOut {
    Refuse,
    Str(Seq<char>),
    Other,
}

// ── the leading `echo` flag scan ─────────────────────────────────────

/// Source scan of `rest.first()` for `-n`, `-E`, `-e`, carrying the current
/// `(trailing_newline, escapes)` state. Returns
/// `(trailing_newline, escapes, rest_after_flags)`.
pub open spec fn scan_from(
    args: Seq<Arg>,
    nl: bool,
    esc: bool,
) -> (bool, bool, Seq<Arg>)
    decreases args.len(),
{
    if args.len() == 0 {
        (nl, esc, args)
    } else {
        match args[0] {
            Arg::Str(s) => {
                if s == seq!['-', 'n'] {
                    scan_from(args.subrange(1, args.len() as int), false, esc)
                } else if s == seq!['-', 'E'] {
                    scan_from(args.subrange(1, args.len() as int), nl, false)
                } else if s == seq!['-', 'e'] {
                    scan_from(args.subrange(1, args.len() as int), nl, true)
                } else {
                    (nl, esc, args)
                }
            }
            Arg::Other => (nl, esc, args),
        }
    }
}

/// The leading `echo` flag scan, starting at `trailing_newline = true` and
/// `escapes = false`.
pub open spec fn scan_flags(args: Seq<Arg>) -> (bool, bool, Seq<Arg>) {
    scan_from(args, true, false)
}

// ── the real decision ────────────────────────────────────────────────

/// The `echo` branch after its flag scan.
pub open spec fn echo_decision(
    args: Seq<Arg>,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
) -> Option<TextSource> {
    let (nl, esc, _rest) = scan_flags(args);
    match join_out {
        JoinOut::Refuse => None,
        JoinOut::Str(s) => {
            if esc {
                match decode_out {
                    Some(dec) => Some(TextSource {
                        text: TextVal::Str(dec),
                        trailing_newline: nl,
                        is_literal: true,
                    }),
                    None => None,
                }
            } else {
                Some(TextSource {
                    text: TextVal::Str(s),
                    trailing_newline: nl,
                    is_literal: true,
                })
            }
        }
        JoinOut::Other => {
            if esc {
                None
            } else {
                Some(TextSource {
                    text: TextVal::Other,
                    trailing_newline: nl,
                    is_literal: false,
                })
            }
        }
    }
}

/// The `const_printf_output` arm.
pub open spec fn printf_decision(raw: Seq<char>) -> TextSource {
    if raw.len() > 0 && raw[raw.len() - 1] == '\n' {
        TextSource {
            text: TextVal::Str(raw.subrange(0, raw.len() - 1)),
            trailing_newline: true,
            is_literal: true,
        }
    } else {
        TextSource {
            text: TextVal::Str(raw),
            trailing_newline: false,
            is_literal: true,
        }
    }
}

pub open spec fn extract_text_from_stage_spec(
    shape: Shape,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
) -> Option<TextSource> {
    match shape {
        Shape::NotSingle => None,
        Shape::Single { printf_raw, call, expr_kind } => {
            match printf_raw {
                Some(raw) => Some(printf_decision(raw)),
                None => {
                    match call {
                        Some(c) => {
                            if c.name == seq!['e', 'c', 'h', 'o'] {
                                echo_decision(c.args, join_out, decode_out)
                            } else if c.name == seq!['s', 'e', 'q'] {
                                seq_out
                            } else {
                                None
                            }
                        }
                        None => {
                            match expr_kind {
                                ExprKind::Str(s) => Some(TextSource {
                                    text: TextVal::Str(s),
                                    trailing_newline: true,
                                    is_literal: true,
                                }),
                                ExprKind::InterpLit => Some(TextSource {
                                    text: TextVal::InterpLit,
                                    trailing_newline: true,
                                    is_literal: true,
                                }),
                                ExprKind::Other => None,
                            }
                        }
                    }
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// A multi-statement (or otherwise non-single-expression) stage refuses.
pub proof fn not_single_refuses(
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
)
    ensures
        extract_text_from_stage_spec(Shape::NotSingle, join_out, decode_out, seq_out)
            .is_none(),
{
}

/// When printf output is known, the result is exactly the stripped printf
/// bytes, and it wins over any call/literal shape.
pub proof fn printf_arm_wins(
    raw: Seq<char>,
    call: Option<CallShape>,
    expr_kind: ExprKind,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
)
    ensures
        extract_text_from_stage_spec(
            Shape::Single { printf_raw: Some(raw), call, expr_kind },
            join_out,
            decode_out,
            seq_out,
        ) == Some(printf_decision(raw)),
{
}

/// The `echo` branch is exactly `echo_decision` on its argument list.
pub proof fn echo_branch_matches(
    c: CallShape,
    expr_kind: ExprKind,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
)
    requires
        c.name == seq!['e', 'c', 'h', 'o'],
    ensures
        extract_text_from_stage_spec(
            Shape::Single { printf_raw: None, call: Some(c), expr_kind },
            join_out,
            decode_out,
            seq_out,
        ) == echo_decision(c.args, join_out, decode_out),
{
}

/// The `seq` branch returns the `seq_text` verdict verbatim.
pub proof fn seq_branch_matches(
    c: CallShape,
    expr_kind: ExprKind,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
)
    requires
        c.name == seq!['s', 'e', 'q'],
    ensures
        extract_text_from_stage_spec(
            Shape::Single { printf_raw: None, call: Some(c), expr_kind },
            join_out,
            decode_out,
            seq_out,
        ) == seq_out,
{
}

/// Any other shell-call name refuses (it does not fall through to the
/// literal-expression arm).
pub proof fn other_call_refuses(
    c: CallShape,
    expr_kind: ExprKind,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
)
    requires
        c.name != seq!['e', 'c', 'h', 'o'],
        c.name != seq!['s', 'e', 'q'],
    ensures
        extract_text_from_stage_spec(
            Shape::Single { printf_raw: None, call: Some(c), expr_kind },
            join_out,
            decode_out,
            seq_out,
        ).is_none(),
{
}

/// Without printf output or a recognised shell call, only a literal `Str`
/// or an all-literal `Interpolate` is accepted; both carry a trailing
/// newline and the literal flag.
pub proof fn literal_arm_matches(
    expr_kind: ExprKind,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
    seq_out: Option<TextSource>,
)
    ensures
        extract_text_from_stage_spec(
            Shape::Single { printf_raw: None, call: None, expr_kind },
            join_out,
            decode_out,
            seq_out,
        ) == match expr_kind {
            ExprKind::Str(s) => Some(TextSource {
                text: TextVal::Str(s),
                trailing_newline: true,
                is_literal: true,
            }),
            ExprKind::InterpLit => Some(TextSource {
                text: TextVal::InterpLit,
                trailing_newline: true,
                is_literal: true,
            }),
            ExprKind::Other => None,
        },
{
}

/// Accepted echo results need the join to succeed, and an escaping echo
/// needs a literal join plus a successful decode.
pub proof fn echo_accepted_guards(
    args: Seq<Arg>,
    join_out: JoinOut,
    decode_out: Option<Seq<char>>,
)
    ensures
        echo_decision(args, join_out, decode_out).is_some() ==> !matches!(join_out, JoinOut::Refuse),
        echo_decision(args, join_out, decode_out).is_some()
            ==> (scan_flags(args).1 ==> (matches!(join_out, JoinOut::Str(_)) && decode_out.is_some())),
{
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(scan_from, 6);
    let raw_no_nl = seq!['a', 'b'];
    let raw_nl = seq!['a', 'b', '\n'];

    // printf bytes with and without a trailing newline.
    assert(printf_decision(raw_no_nl) == (TextSource {
        text: TextVal::Str(seq!['a', 'b']),
        trailing_newline: false,
        is_literal: true,
    }));
    assert(raw_nl.subrange(0, raw_nl.len() - 1) == seq!['a', 'b']);
    assert(printf_decision(raw_nl) == (TextSource {
        text: TextVal::Str(seq!['a', 'b']),
        trailing_newline: true,
        is_literal: true,
    }));

    // printf wins over an echo call declared in the same single-expression.
    let echo_call = CallShape { name: seq!['e', 'c', 'h', 'o'], args: Seq::empty() };
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: Some(raw_no_nl), call: Some(echo_call), expr_kind: ExprKind::Other },
        JoinOut::Refuse, None, None) == Some(printf_decision(raw_no_nl)));

    // `echo a`: trailing newline kept, literal join.
    let a = seq![Arg::Str(seq!['a'])];
    assert(echo_decision(a, JoinOut::Str(seq!['a']), None) == Some(TextSource {
        text: TextVal::Str(seq!['a']),
        trailing_newline: true,
        is_literal: true,
    }));

    // `echo -n a`: trailing newline cleared.
    let n_a = seq![Arg::Str(seq!['-', 'n']), Arg::Str(seq!['a'])];
    assert(echo_decision(n_a, JoinOut::Str(seq!['a']), None) == Some(TextSource {
        text: TextVal::Str(seq!['a']),
        trailing_newline: false,
        is_literal: true,
    }));

    // `echo -e a` with a literal join decodes and stays literal.
    let e_a = seq![Arg::Str(seq!['-', 'e']), Arg::Str(seq!['a'])];
    assert(echo_decision(e_a, JoinOut::Str(seq!['\\', 'n']), Some(seq!['\n']))
        == Some(TextSource {
            text: TextVal::Str(seq!['\n']),
            trailing_newline: true,
            is_literal: true,
        }));

    // `-n -e`: both effects apply.
    let n_e_a = seq![Arg::Str(seq!['-', 'n']), Arg::Str(seq!['-', 'e']), Arg::Str(seq!['a'])];
    assert(echo_decision(n_e_a, JoinOut::Str(seq!['x']), Some(seq!['y']))
        == Some(TextSource {
            text: TextVal::Str(seq!['y']),
            trailing_newline: false,
            is_literal: true,
        }));

    // `-e -E`: the last flag wins, so no decode is applied.
    let e_E_a = seq![Arg::Str(seq!['-', 'e']), Arg::Str(seq!['-', 'E']), Arg::Str(seq!['a'])];
    assert(echo_decision(e_E_a, JoinOut::Str(seq!['x']), Some(seq!['y']))
        == Some(TextSource {
            text: TextVal::Str(seq!['x']),
            trailing_newline: true,
            is_literal: true,
        }));

    // `-E -e`: the last flag wins, so decode is applied.
    let E_e_a = seq![Arg::Str(seq!['-', 'E']), Arg::Str(seq!['-', 'e']), Arg::Str(seq!['a'])];
    assert(echo_decision(E_e_a, JoinOut::Str(seq!['x']), Some(seq!['y']))
        == Some(TextSource {
            text: TextVal::Str(seq!['y']),
            trailing_newline: true,
            is_literal: true,
        }));

    // Non-escaping echo of a dynamic join keeps the value non-literal.
    assert(echo_decision(a, JoinOut::Other, None) == Some(TextSource {
        text: TextVal::Other,
        trailing_newline: true,
        is_literal: false,
    }));

    // `seq` returns its helper verdict verbatim.
    let seq_call = CallShape { name: seq!['s', 'e', 'q'], args: Seq::empty() };
    let seq_ts = TextSource {
        text: TextVal::Str(seq!['1']),
        trailing_newline: true,
        is_literal: true,
    };
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: None, call: Some(seq_call), expr_kind: ExprKind::Other },
        JoinOut::Refuse, None, Some(seq_ts)) == Some(seq_ts));

    // Plain literal statement.
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: None, call: None, expr_kind: ExprKind::Str(seq!['h', 'i']) },
        JoinOut::Refuse, None, None) == Some(TextSource {
            text: TextVal::Str(seq!['h', 'i']),
            trailing_newline: true,
            is_literal: true,
        }));

    // All-literal interpolation statement.
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: None, call: None, expr_kind: ExprKind::InterpLit },
        JoinOut::Refuse, None, None) == Some(TextSource {
            text: TextVal::InterpLit,
            trailing_newline: true,
            is_literal: true,
        }));
}

// ── pins: refusals keep the original command ─────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(scan_from, 6);
    // Unknown first flag stops the scan: it stays in the argument list and
    // leaves trailing_newline true, escapes false.
    let x_a = seq![Arg::Str(seq!['-', 'x']), Arg::Str(seq!['a'])];
    assert(scan_flags(x_a) == (true, false, x_a));
    let dash_other = seq![Arg::Str(seq!['-', 'n']), Arg::Other];
    assert(scan_flags(dash_other) == (false, false, seq![Arg::Other]));

    // Join refusal refuses.
    assert(echo_decision(seq![Arg::Str(seq!['a'])], JoinOut::Refuse, None).is_none());

    // Escaping echo needs a literal join and a successful decode.
    let e_a = seq![Arg::Str(seq!['-', 'e']), Arg::Str(seq!['a'])];
    assert(echo_decision(e_a, JoinOut::Other, Some(seq!['x'])).is_none());
    assert(echo_decision(e_a, JoinOut::Str(seq!['x']), None).is_none());

    // `seq` refusal stays a refusal.
    let seq_call = CallShape { name: seq!['s', 'e', 'q'], args: Seq::empty() };
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: None, call: Some(seq_call), expr_kind: ExprKind::Other },
        JoinOut::Refuse, None, None).is_none());

    // Other command names (`cat`, `printf` spelled as a call, `echo` typo)
    // refuse even if a literal expression shape is also present.
    let cat_call = CallShape { name: seq!['c', 'a', 't'], args: Seq::empty() };
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: None, call: Some(cat_call), expr_kind: ExprKind::Str(seq!['x']) },
        JoinOut::Str(seq!['x']), None, None).is_none());

    // Non-literal single expression refuses.
    assert(extract_text_from_stage_spec(
        Shape::Single { printf_raw: None, call: None, expr_kind: ExprKind::Other },
        JoinOut::Refuse, None, None).is_none());

    // Non-single-expression stage refuses.
    assert(extract_text_from_stage_spec(Shape::NotSingle,
        JoinOut::Refuse, None, None).is_none());
}

fn main() {}

} // verus!
