// PROOF OF THE REAL `literal_text` in sh2perl/src/transforms/text_ops.rs
//
// `literal_text(e: &IrExpr) -> Option<String>` extracts the EXACT bytes of a
// compile-time literal:
//   - a plain `IrExpr::Str(s, _)` is literal and returns `s`;
//   - an `IrExpr::Interpolate(parts)` is literal exactly when `parts` is
//     NON-EMPTY and every part is `InterpPart::Lit(_)`; the result is the
//     concatenation of all part bytes (the `Lit` arm's unreachable branch is
//     never taken under that guard);
//   - an empty `Interpolate` refuses (`None`);
//   - an `Interpolate` with any `InterpPart::Expr(_)` part refuses (`None`);
//   - every other expression shape (`Var`, `Call`, `Int`, ...) refuses
//     (`None`): a read is a runtime fact, not a literal.
//
// The model carries the two part shapes the decision distinguishes. The key
// general laws proved here:
//   * `str_accepts`: every string literal is accepted with its own bytes;
//   * `interp_accepts_concat`: a non-empty all-`Lit` interpolation is
//     accepted with the concatenation of its part bytes;
//   * `interp_empty_refuses`: the empty interpolation refuses;
//   * `interp_refuses_with_expr_part`: an interpolation with an `Expr` part
//     refuses;
//   * `all_lit_iff_no_expr_part`: `all_lit` is exactly "has no `Expr` part",
//     so the guard is a real no-read condition;
//   * `other_refuses`: every other expression shape refuses.
//
// NOT MODELLED: `String` allocation/cloning, the rest of `IrExpr`, and
// runtime execution.

use vstd::prelude::*;

verus! {

/// One interpolation part.
pub enum Part {
    /// `InterpPart::Lit(bytes)`.
    Lit(Seq<char>),
    /// `InterpPart::Expr(_)` — any runtime-read part.
    ExprPart,
}

/// The expression shapes `literal_text` distinguishes.
pub enum Expr {
    /// `IrExpr::Str(s, _)` (the style is not observed).
    Str(Seq<char>),
    /// `IrExpr::Interpolate(parts)`.
    Interp(Seq<Part>),
    /// Any other expression shape.
    Other,
}

/// `parts.iter().all(|p| matches!(p, InterpPart::Lit(_)))`.
pub open spec fn all_lit(ps: Seq<Part>) -> bool
    decreases ps.len(),
{
    if ps.len() == 0 {
        true
    } else {
        match ps[0] {
            Part::Lit(_) => all_lit(ps.subrange(1, ps.len() as int)),
            Part::ExprPart => false,
        }
    }
}

/// Does any part read a runtime expression?
pub open spec fn has_expr_part(ps: Seq<Part>) -> bool
    decreases ps.len(),
{
    if ps.len() == 0 {
        false
    } else {
        match ps[0] {
            Part::Lit(_) => has_expr_part(ps.subrange(1, ps.len() as int)),
            Part::ExprPart => true,
        }
    }
}

/// Concatenation of every `Lit` part's bytes, in order.
pub open spec fn concat_lits(ps: Seq<Part>) -> Seq<char>
    decreases ps.len(),
{
    if ps.len() == 0 {
        Seq::empty()
    } else {
        match ps[0] {
            Part::Lit(s) => s.add(concat_lits(ps.subrange(1, ps.len() as int))),
            Part::ExprPart => Seq::empty(),
        }
    }
}

// ── the literal_text decision ────────────────────────────────────────

pub open spec fn literal_text_spec(e: Expr) -> Option<Seq<char>> {
    match e {
        Expr::Str(s) => Some(s),
        Expr::Interp(ps) => {
            if ps.len() > 0 && all_lit(ps) {
                Some(concat_lits(ps))
            } else {
                None
            }
        }
        Expr::Other => None,
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Every plain string literal is accepted with its own bytes.
pub proof fn str_accepts(s: Seq<char>)
    ensures
        literal_text_spec(Expr::Str(s)) == Some(s),
{
}

/// Every other expression shape refuses.
pub proof fn other_refuses()
    ensures
        literal_text_spec(Expr::Other) == None,
{
}

/// The empty interpolation refuses.
pub proof fn interp_empty_refuses()
    ensures
        literal_text_spec(Expr::Interp(Seq::empty())) == None,
{
    reveal_with_fuel(all_lit, 1);
}

/// A non-empty all-`Lit` interpolation is accepted with the concatenation of
/// its literal bytes.
pub proof fn interp_accepts_concat(ps: Seq<Part>)
    requires
        ps.len() > 0,
        all_lit(ps),
    ensures
        literal_text_spec(Expr::Interp(ps)) == Some(concat_lits(ps)),
{
}

/// An interpolation with an `Expr` part refuses.
pub proof fn interp_refuses_with_expr_part(ps: Seq<Part>)
    requires
        has_expr_part(ps),
    ensures
        literal_text_spec(Expr::Interp(ps)) == None,
{
    all_lit_iff_no_expr_part(ps);
}

/// The `all_lit` guard is exactly "no `Expr` part".
pub proof fn all_lit_iff_no_expr_part(ps: Seq<Part>)
    ensures
        all_lit(ps) <==> !has_expr_part(ps),
    decreases ps.len(),
{
    if ps.len() == 0 {
        reveal_with_fuel(all_lit, 1);
        reveal_with_fuel(has_expr_part, 1);
    } else {
        let tail = ps.subrange(1, ps.len() as int);
        all_lit_iff_no_expr_part(tail);
        reveal_with_fuel(all_lit, 2);
        reveal_with_fuel(has_expr_part, 2);
    }
}

/// An accepted interpolation is non-empty and has no runtime-read part.
pub proof fn accepted_interp_is_literal(ps: Seq<Part>)
    requires
        literal_text_spec(Expr::Interp(ps)) is Some,
    ensures
        ps.len() > 0,
        all_lit(ps),
        !has_expr_part(ps),
        literal_text_spec(Expr::Interp(ps)) == Some(concat_lits(ps)),
{
    all_lit_iff_no_expr_part(ps);
}

// ── pins ─────────────────────────────────────────────────────────────

pub proof fn pins_accepted() {
    // Plain strings: empty, ordinary, and one that already ends in a newline.
    assert(literal_text_spec(Expr::Str(Seq::empty())) == Some(Seq::empty()));
    assert(literal_text_spec(Expr::Str(seq!['a', 'b', 'c'])) == Some(seq!['a', 'b', 'c']));
    assert(literal_text_spec(Expr::Str(seq!['a', '\n'])) == Some(seq!['a', '\n']));

    // Multi-part interpolation: concatenation in order.
    let two = seq![Part::Lit(seq!['x']), Part::Lit(seq!['y', 'z'])];
    reveal_with_fuel(concat_lits, 4);
    reveal_with_fuel(all_lit, 4);
    assert(concat_lits(two) == seq!['x', 'y', 'z']);
    assert(all_lit(two));
    assert(literal_text_spec(Expr::Interp(two)) == Some(seq!['x', 'y', 'z']));

    // One Lit part (a here-string's target "x:y:z").
    let one = seq![Part::Lit(seq!['x', ':', 'y', ':', 'z'])];
    reveal_with_fuel(concat_lits, 2);
    reveal_with_fuel(all_lit, 2);
    assert(literal_text_spec(Expr::Interp(one)) == Some(seq!['x', ':', 'y', ':', 'z']));

    // NON-EMPTY parts containing one empty Lit still accept (empty bytes).
    let one_empty = seq![Part::Lit(Seq::empty())];
    reveal_with_fuel(concat_lits, 2);
    reveal_with_fuel(all_lit, 2);
    assert(literal_text_spec(Expr::Interp(one_empty)) == Some(Seq::empty()));
}

pub proof fn pins_refused() {
    // Empty parts: `!parts.is_empty()` refuses even though `all` is vacuous.
    reveal_with_fuel(all_lit, 1);
    assert(literal_text_spec(Expr::Interp(Seq::empty())) == None);

    // Any Expr part refuses, wherever it sits.
    let e_first = seq![Part::ExprPart, Part::Lit(seq!['a'])];
    reveal_with_fuel(all_lit, 3);
    reveal_with_fuel(has_expr_part, 3);
    assert(has_expr_part(e_first));
    assert(!all_lit(e_first));
    assert(literal_text_spec(Expr::Interp(e_first)) == None);

    let e_last = seq![Part::Lit(seq!['a']), Part::ExprPart];
    reveal_with_fuel(all_lit, 3);
    reveal_with_fuel(has_expr_part, 3);
    assert(has_expr_part(e_last));
    assert(!all_lit(e_last));
    assert(literal_text_spec(Expr::Interp(e_last)) == None);

    let e_only = seq![Part::ExprPart];
    reveal_with_fuel(all_lit, 2);
    reveal_with_fuel(has_expr_part, 2);
    assert(literal_text_spec(Expr::Interp(e_only)) == None);

    // Non-Str / non-Interpolate shapes (Var, Call, Int, ...) all refuse.
    assert(literal_text_spec(Expr::Other) == None);
}

fn main() {}

} // verus!
