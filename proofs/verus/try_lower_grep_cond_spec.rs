// PROOF OF THE REAL `try_lower_grep_cond`, `peel_to_cmd_arrow` AND
// `with_status_zero` in sh2perl/src/transforms/text_ops.rs
//
// `peel_to_cmd_arrow` unwraps the wrappers a pipeline stage can carry around
// its command:
//   - a single-statement `Arrow` whose statement is an expression that is a
//     `redirect` call or a `Capture` recurses INTO that expression (and so
//     drops the Arrow itself);
//   - any other single-expression `Arrow` is returned as-is (the innermost
//     command-bearing Arrow);
//   - a `Capture` recurses into its expression;
//   - a `redirect` call recurses into its FIRST argument (or refuses when it
//     has no argument);
//   - anything else (including an Arrow with 0 or 2+ statements, or a
//     single statement that is not an expression) refuses.
//
// `try_lower_grep_cond` first peels BOTH stages, then extracts the text
// source from stage 1 (`extract_text_from_stage`), then requires stage 2 to
// be exactly a single `exec`/`builtin` call `grep ARGS`, and finally returns
// `try_lower_grep(text, ARGS)`. Anything refused keeps the original
// pipeline (the condition is not rewritten).
//
// `with_status_zero` wraps a statement-level reduction in
// `Block([stmt, SetChildError(0)])` so the replaced command still leaves
// `$? = 0`.
//
// The model represents a stage expression as a chain of wrappers from the
// OUTERMOST node inward, ending in either an Arrow whose body is the
// command payload (`W::ArrowPlain`) or a non-matching terminal node.
// `Body` carries the verdicts the source's helper calls produce:
//   - `src_ok`: `extract_text_from_stage` succeeds on this Arrow body;
//   - `grep_cmd`: the body is exactly one `Expr(Call exec|builtin
//     [Str(name), Array(args)])`;
//   - `grep_name`: that name equals `"grep"`;
//   - `grep_ok`: `try_lower_grep(text, args)` accepts (its own offered gate
//     included).
//
// NOT MODELLED: the IR extraction beyond these shapes, the construction of
// the `StringContains` node, the `extract_text_from_stage` decision (proved
// separately), the `try_lower_grep` decision (proved in
// `try_lower_grep_spec.rs`), the `offered` manifest gate, and runtime
// execution.

use vstd::prelude::*;

verus! {

/// The payload of an Arrow body as far as this decision can observe it.
pub struct Body {
    pub src_ok: bool,
    pub grep_cmd: bool,
    pub grep_name: bool,
    pub grep_ok: bool,
}

/// One node on the path from the outer expression to the command-bearing
/// Arrow.
pub enum W {
    /// `IrExpr::Capture { expr, .. }`: unary wrapper, peel recurses.
    Cap,
    /// `redirect` call with at least one argument.
    Red1,
    /// `redirect` call with no arguments: `first()` is None.
    Red0,
    /// Single-expression `Arrow` with a non-redirect/non-capture expression:
    /// peel returns this Arrow.
    ArrowPlain(Body),
    /// Any Arrow that is not a single expression (0 or 2+ statements, or a
    /// non-expression statement): peel refuses.
    ArrowBad,
    /// Any other expression (not Arrow, Capture or redirect): peel refuses.
    Leaf,
}

/// The accepted lowering shape.
pub enum GrepCondResult {
    StringContains,
}

/// A statement as `with_status_zero` sees it; the result is the block's
/// child list.
pub enum Stmt {
    Orig,
    ChildStatus(int),
}

/// `peel_to_cmd_arrow` over the wrapper chain from the outermost node.
pub open spec fn peel_spec(stage: Seq<W>) -> Option<Body>
    decreases stage.len(),
{
    if stage.len() == 0 {
        None
    } else {
        match stage[0] {
            W::Cap => peel_spec(stage.subrange(1, stage.len() as int)),
            W::Red1 => peel_spec(stage.subrange(1, stage.len() as int)),
            W::Red0 => None,
            W::ArrowBad => None,
            W::Leaf => None,
            W::ArrowPlain(b) => Some(b),
        }
    }
}

// ── the try_lower_grep_cond decision ──────────────────────────────────

pub open spec fn try_lower_grep_cond_spec(stage1: Seq<W>, stage2: Seq<W>)
    -> Option<GrepCondResult>
{
    match peel_spec(stage1) {
        None => None,
        Some(b1) => {
            match peel_spec(stage2) {
                None => None,
                Some(b2) => {
                    if !b1.src_ok {
                        None
                    } else if !b2.grep_cmd {
                        None
                    } else if !b2.grep_name {
                        None
                    } else if !b2.grep_ok {
                        None
                    } else {
                        Some(GrepCondResult::StringContains)
                    }
                }
            }
        }
    }
}

// ── the with_status_zero decision ─────────────────────────────────────

/// Child list of the `Block([s, SetChildError(0)])` the source builds.
pub open spec fn with_status_zero_spec(s: Stmt) -> Seq<Stmt> {
    seq![s, Stmt::ChildStatus(0)]
}

// ── general laws: peel ───────────────────────────────────────────────

/// An Arrow with a plain single-expression body is returned at once, even
/// after outer wrappers.
pub proof fn peel_arrow_plain_returns_body(b: Body)
    ensures
        peel_spec(seq![W::ArrowPlain(b)]) == Some(b),
        peel_spec(seq![W::Cap, W::ArrowPlain(b)]) == Some(b),
        peel_spec(seq![W::Red1, W::ArrowPlain(b)]) == Some(b),
        peel_spec(seq![W::Cap, W::Red1, W::ArrowPlain(b)]) == Some(b),
{
    reveal_with_fuel(peel_spec, 4);
}

/// An accepted peel cannot come from an empty chain.
pub proof fn peel_requires_nonempty(stage: Seq<W>)
    ensures
        peel_spec(stage).is_some() ==> stage.len() >= 1,
{
    if stage.len() == 0 {
        reveal_with_fuel(peel_spec, 1);
        assert(peel_spec(stage).is_none());
    }
}

// ── general laws: try_lower_grep_cond ────────────────────────────────

/// Acceptance is exactly: both stages peel to an Arrow body, stage 1 carries
/// a text source, and stage 2 is a `grep` call `try_lower_grep` accepts.
pub proof fn accepted_iff(stage1: Seq<W>, stage2: Seq<W>)
    ensures
        try_lower_grep_cond_spec(stage1, stage2).is_some()
            <==> match peel_spec(stage1) {
                Some(b1) => b1.src_ok && match peel_spec(stage2) {
                    Some(b2) => b2.grep_cmd && b2.grep_name && b2.grep_ok,
                    None => false,
                },
                None => false,
            },
{
}

/// The only accepted result is `StringContains`.
pub proof fn accepted_shape(stage1: Seq<W>, stage2: Seq<W>)
    ensures
        try_lower_grep_cond_spec(stage1, stage2).is_none()
            || try_lower_grep_cond_spec(stage1, stage2)
                == Some(GrepCondResult::StringContains),
{
}

/// When every guard holds the result is accepted, also through wrappers.
pub proof fn accepted_all_guards_pins()
    ensures
        try_lower_grep_cond_spec(
            seq![W::ArrowPlain(Body {
                src_ok: true, grep_cmd: false, grep_name: false, grep_ok: false,
            })],
            seq![W::ArrowPlain(Body {
                src_ok: false, grep_cmd: true, grep_name: true, grep_ok: true,
            })],
        ) == Some(GrepCondResult::StringContains),
        try_lower_grep_cond_spec(
            seq![W::Cap, W::ArrowPlain(Body {
                src_ok: true, grep_cmd: false, grep_name: false, grep_ok: false,
            })],
            seq![W::Red1, W::ArrowPlain(Body {
                src_ok: false, grep_cmd: true, grep_name: true, grep_ok: true,
            })],
        ) == Some(GrepCondResult::StringContains),
{
    reveal_with_fuel(peel_spec, 4);
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(peel_spec, 4);
    let s1_ok: Seq<W> = seq![W::ArrowPlain(Body {
        src_ok: true, grep_cmd: false, grep_name: false, grep_ok: false,
    })];
    let s2_ok: Seq<W> = seq![W::ArrowPlain(Body {
        src_ok: false, grep_cmd: true, grep_name: true, grep_ok: true,
    })];

    // Stage 1: no Arrow at all, Arrow with bad/multiple statements, leaf.
    assert(try_lower_grep_cond_spec(Seq::<W>::empty(), s2_ok).is_none());
    assert(try_lower_grep_cond_spec(seq![W::ArrowBad], s2_ok).is_none());
    assert(try_lower_grep_cond_spec(seq![W::Leaf], s2_ok).is_none());
    assert(try_lower_grep_cond_spec(seq![W::Red0], s2_ok).is_none());

    // Stage 2: no Arrow, bad Arrow, leaf, or argumentless redirect.
    assert(try_lower_grep_cond_spec(s1_ok, Seq::<W>::empty()).is_none());
    assert(try_lower_grep_cond_spec(s1_ok, seq![W::ArrowBad]).is_none());
    assert(try_lower_grep_cond_spec(s1_ok, seq![W::Leaf]).is_none());
    assert(try_lower_grep_cond_spec(s1_ok, seq![W::Cap, W::Red0]).is_none());

    // Stage 1 text extraction refused.
    assert(try_lower_grep_cond_spec(
        seq![W::ArrowPlain(Body {
            src_ok: false, grep_cmd: false, grep_name: false, grep_ok: false,
        })],
        s2_ok,
    ).is_none());

    // Stage 2 is not a single grep call / wrong name / try_lower_grep refuses.
    assert(try_lower_grep_cond_spec(
        s1_ok,
        seq![W::ArrowPlain(Body {
            src_ok: true, grep_cmd: false, grep_name: true, grep_ok: true,
        })],
    ).is_none());
    assert(try_lower_grep_cond_spec(
        s1_ok,
        seq![W::ArrowPlain(Body {
            src_ok: true, grep_cmd: true, grep_name: false, grep_ok: true,
        })],
    ).is_none());
    assert(try_lower_grep_cond_spec(
        s1_ok,
        seq![W::ArrowPlain(Body {
            src_ok: true, grep_cmd: true, grep_name: true, grep_ok: false,
        })],
    ).is_none());

    // Wrapping stage 2's Arrow in a Capture does not excuse a refused grep.
    assert(try_lower_grep_cond_spec(
        s1_ok,
        seq![W::Cap, W::ArrowPlain(Body {
            src_ok: true, grep_cmd: true, grep_name: true, grep_ok: false,
        })],
    ).is_none());
}

// ── general laws and pins: with_status_zero ──────────────────────────

pub proof fn with_status_zero_shape(s: Stmt)
    ensures
        with_status_zero_spec(s).len() == 2,
        with_status_zero_spec(s)[0] == s,
        with_status_zero_spec(s)[1] == Stmt::ChildStatus(0),
{
}

pub proof fn with_status_zero_pins() {
    assert(with_status_zero_spec(Stmt::Orig) == seq![
        Stmt::Orig, Stmt::ChildStatus(0)
    ]);
}

fn main() {}

} // verus!
