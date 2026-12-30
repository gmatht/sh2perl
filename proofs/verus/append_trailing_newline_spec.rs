// PROOF OF THE REAL `append_trailing_newline`
// sh2perl/src/transforms/text_ops.rs
//
// `append_trailing_newline(text: IrExpr) -> IrExpr` appends one newline to
// the text a shell command produces:
//
//   - `IrExpr::Str(s, style)` becomes `IrExpr::Str(format!("{}\n", s),
//     style)`: the string gains exactly one `\n`, and its quoting `style`
//     is kept unchanged;
//   - every other expression `e` becomes `IrExpr::Interpolate(vec![
//     InterpPart::Expr(Box::new(e)), InterpPart::Lit("\n")])`: the original
//     expression is the first part and a literal `"\n"` is the last part.
//
// The model carries the exact output shape: `Out::Str(s, style)` for the
// first arm and `Out::Interp(e)` for the second. `render_out` is the text
// the output produces (`Out::Interp(e)` renders as the original expression
// followed by the literal newline). The key general law `appends_one_newline`
// says that for EVERY input expression the rendered output equals the input
// text followed by exactly one newline. `str_keeps_style` says the literal
// arm keeps the original style. Concrete pins cover the empty string, a
// string that already ends in a newline, style preservation and every
// non-string shape.
//
// NOT MODELLED: `IrExpr` beyond the shapes above, `format!`, `Box`, and
// runtime execution.

use vstd::prelude::*;

verus! {

/// Quoting style on a string literal (`StrStyle`).
#[derive(PartialEq, Eq)]
pub enum Style {
    SingleQuoted,
    DoubleQuoted,
}

/// The expression shapes the decision distinguishes.
pub enum Expr {
    Str(Seq<char>, Style),
    Var,
    Int,
    Call,
    Other,
}

/// The interpolation part shapes the non-string arm produces.
pub enum Part {
    ExprPart(Expr),
    Lit(Seq<char>),
}

/// The result of `append_trailing_newline`.
pub enum Out {
    /// `IrExpr::Str(text, style)`.
    Str(Seq<char>, Style),
    /// `IrExpr::Interpolate([ExprPart(e), Lit("\n")])`; only `e` is stored
    /// because the literal newline part is fixed by the source.
    Interp(Expr),
}

/// The literal newline byte sequence.
pub open spec fn nl() -> Seq<char> {
    seq!['\n']
}

/// The real decision: literal strings get one `\n` appended with the same
/// style; every other expression is wrapped with a trailing literal newline.
pub open spec fn append_nl(e: Expr) -> Out {
    match e {
        Expr::Str(s, st) => Out::Str(s.push('\n'), st),
        _ => Out::Interp(e),
    }
}

/// The interpolation parts of an output. The literal arm is not an
/// interpolation, so its part list is empty.
pub open spec fn parts(o: Out) -> Seq<Part> {
    match o {
        Out::Str(_, _) => Seq::empty(),
        Out::Interp(e) => seq![Part::ExprPart(e), Part::Lit(nl())],
    }
}

/// Abstract rendered text of an input expression (a string is its bytes; the
/// non-string shapes get distinct opaque text so the laws can talk about
/// "the original text").
pub open spec fn render_expr(e: Expr) -> Seq<char> {
    match e {
        Expr::Str(s, _) => s,
        Expr::Var => seq!['$', 'v'],
        Expr::Int => seq!['0'],
        Expr::Call => seq!['c'],
        Expr::Other => seq!['o'],
    }
}

/// Rendered text of the output: a literal is its bytes; an interpolation is
/// the original expression's text followed by the literal newline part.
pub open spec fn render_out(o: Out) -> Seq<char> {
    match o {
        Out::Str(s, _) => s,
        Out::Interp(e) => render_expr(e).push('\n'),
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// For EVERY expression, the output renders as the original text followed
/// by exactly one newline.
pub proof fn appends_one_newline(e: Expr)
    ensures
        render_out(append_nl(e)) == render_expr(e).push('\n'),
{
    match e {
        Expr::Str(_, _) => {}
        Expr::Var => {}
        Expr::Int => {}
        Expr::Call => {}
        Expr::Other => {}
    }
}

/// A literal string keeps its quoting style and gains exactly one byte.
pub proof fn str_keeps_style(s: Seq<char>, st: Style)
    ensures
        append_nl(Expr::Str(s, st)) == Out::Str(s.push('\n'), st),
{
}

/// The literal arm never produces an interpolation.
pub proof fn str_is_not_interp(s: Seq<char>, st: Style)
    ensures
        !is_interp(append_nl(Expr::Str(s, st))),
        parts(append_nl(Expr::Str(s, st))) == Seq::<Part>::empty(),
{
}

pub open spec fn is_interp(o: Out) -> bool {
    match o {
        Out::Interp(_) => true,
        Out::Str(_, _) => false,
    }
}

/// Every non-string expression is wrapped as an interpolation whose two
/// parts are the original expression and a literal `"\n"`.
pub proof fn non_str_is_wrap(e: Expr)
    requires
        !is_str(e),
    ensures
        append_nl(e) == Out::Interp(e),
        parts(append_nl(e)) == seq![Part::ExprPart(e), Part::Lit(nl())],
{
    match e {
        Expr::Str(_, _) => { assert(false); }
        Expr::Var => {}
        Expr::Int => {}
        Expr::Call => {}
        Expr::Other => {}
    }
}

pub open spec fn is_str(e: Expr) -> bool {
    match e {
        Expr::Str(_, _) => true,
        _ => false,
    }
}

// ── pins: accepted shapes ────────────────────────────────────────────

/// Empty string: gains exactly one newline, style kept.
pub proof fn pin_empty_string() {
    assert(append_nl(Expr::Str(Seq::empty(), Style::DoubleQuoted))
        =~= Out::Str(seq!['\n'], Style::DoubleQuoted));
}

/// A string that already ends in a newline gains a second one.
pub proof fn pin_existing_newline() {
    assert(append_nl(Expr::Str(seq!['x', '\n'], Style::SingleQuoted))
        =~= Out::Str(seq!['x', '\n', '\n'], Style::SingleQuoted)) by (compute);
}

/// Normal string: style is preserved either way.
pub proof fn pin_style_preserved() {
    assert(append_nl(Expr::Str(seq!['x'], Style::SingleQuoted))
        =~= Out::Str(seq!['x', '\n'], Style::SingleQuoted)) by (compute);
    assert(append_nl(Expr::Str(seq!['x'], Style::DoubleQuoted))
        =~= Out::Str(seq!['x', '\n'], Style::DoubleQuoted)) by (compute);
}

/// Non-string shapes are all wrapped with a literal trailing newline.
pub proof fn pin_non_string_wraps() {
    assert(append_nl(Expr::Var) =~= Out::Interp(Expr::Var));
    assert(append_nl(Expr::Int) =~= Out::Interp(Expr::Int));
    assert(append_nl(Expr::Call) =~= Out::Interp(Expr::Call));
    assert(append_nl(Expr::Other) =~= Out::Interp(Expr::Other));
    assert(parts(append_nl(Expr::Var))
        =~= seq![Part::ExprPart(Expr::Var), Part::Lit(seq!['\n'])]);
}

fn main() {}

} // verus!
