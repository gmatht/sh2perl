// PROOF OF THE REAL `try_lower_command`, `path_operand`, AND `arg_to_expr`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_command` lowers a single command on here-string/here-doc text:
//   - `basename` always becomes a `PathName` node with `which = "basename"`;
//   - `dirname` always becomes a `PathName` node with `which = "dirname"`;
//   - any other command normalizes the text through `literal_text` (a bare
//     `Str` or an all-literal `Interpolate` becomes a literal `Str` with
//     `is_literal = true`, anything else keeps the expression and sets
//     `is_literal = false`), then asks `lower_text_cmd` on that source with
//     `trailing_newline = true` and `stmt_level = true`.
//
// Quirk pinned: the `basename`/`dirname` arms do NOT consult `path_operand`,
// `arg_to_expr`, or `lower_text_cmd` — they accept for ANY text and ANY
// arguments, including flags and extra operands.
//
// `path_operand` accepts exactly one operand that is either a non-dash `Str`
// or any non-`Str` expression. `arg_to_expr` accepts a `Str`, a single-Lit
// `Interpolate`, a one-part non-Lit `Interpolate` (passed through), a `Var`,
// or a `getVar`/`param` call; it refuses multi-literal interpolation, other
// calls, and every other shape.
//
// `lower_text_cmd` is modelled as an input verdict (`lower_accepts`) for the
// source `try_lower_command` builds; the `offered` manifest gate and runtime
// execution are not modelled.

use vstd::prelude::*;

verus! {

/// The expression shapes the three decisions distinguish.
pub enum Expr {
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// `IrExpr::Interpolate` with exactly one `Lit` part.
    InterpLit(Seq<char>),
    /// `IrExpr::Interpolate` with more than one part, all `Lit`.
    InterpMultiLit(Seq<char>),
    /// `IrExpr::Interpolate` with exactly one non-`Lit` part.
    InterpOneDyn,
    /// Any other `IrExpr::Interpolate` (empty or mixed/multi-part).
    InterpOther,
    /// `IrExpr::Var(..)`.
    Var,
    /// `IrExpr::Call { func: "getVar", .. }`.
    GetVar,
    /// `IrExpr::Call { func: "param", .. }`.
    Param,
    /// Any other `IrExpr::Call`.
    OtherCall,
    /// Any other expression.
    Other,
}

/// The result shapes `arg_to_expr` returns: a fresh literal string, or the
/// argument passed through unchanged.
pub enum ArgOut {
    StrLit(Seq<char>),
    SelfVar,
    SelfInterpDyn,
    SelfGetVar,
    SelfParam,
}

/// The result shapes `try_lower_command` returns.
pub enum CmdOut {
    Basename,
    Dirname,
    Lowered,
}

// ── source primitives over `Seq<char>` ───────────────────────────────

/// `s.starts_with('-')`.
pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// `literal_text`: `Str` or an all-literal (non-empty) `Interpolate`.
pub open spec fn literal_text_spec(e: Expr) -> Option<Seq<char>> {
    match e {
        Expr::Str(s) => Some(s),
        Expr::InterpLit(s) => Some(s),
        Expr::InterpMultiLit(s) => Some(s),
        _ => None,
    }
}

// ── the path_operand decision ────────────────────────────────────────

pub open spec fn path_operand_spec(args: Seq<Expr>) -> Option<Expr> {
    if args.len() != 1 {
        None
    } else {
        match args[0] {
            Expr::Str(s) => {
                if starts_with_dash(s) {
                    None
                } else {
                    Some(args[0])
                }
            }
            _ => Some(args[0]),
        }
    }
}

// ── the arg_to_expr decision ─────────────────────────────────────────

pub open spec fn arg_to_expr_spec(a: Expr) -> Option<ArgOut> {
    match a {
        Expr::Str(s) => Some(ArgOut::StrLit(s)),
        Expr::InterpLit(s) => Some(ArgOut::StrLit(s)),
        Expr::InterpOneDyn => Some(ArgOut::SelfInterpDyn),
        Expr::Var => Some(ArgOut::SelfVar),
        Expr::GetVar => Some(ArgOut::SelfGetVar),
        Expr::Param => Some(ArgOut::SelfParam),
        Expr::InterpMultiLit(_) => None,
        Expr::InterpOther => None,
        Expr::OtherCall => None,
        Expr::Other => None,
    }
}

// ── the try_lower_command decision ───────────────────────────────────

pub open spec fn is_basename(name: Seq<char>) -> bool {
    name == seq!['b', 'a', 's', 'e', 'n', 'a', 'm', 'e']
}

pub open spec fn is_dirname(name: Seq<char>) -> bool {
    name == seq!['d', 'i', 'r', 'n', 'a', 'm', 'e']
}

/// `lower_accepts` is the verdict of `lower_text_cmd` on the normalized
/// source (`trailing_newline = true`, `stmt_level = true`).
pub open spec fn try_lower_command_spec(
    text: Expr,
    cmd_name: Seq<char>,
    lower_accepts: bool,
) -> Option<CmdOut> {
    if is_basename(cmd_name) {
        Some(CmdOut::Basename)
    } else if is_dirname(cmd_name) {
        Some(CmdOut::Dirname)
    } else if lower_accepts {
        Some(CmdOut::Lowered)
    } else {
        None
    }
}

// ── general laws: try_lower_command ──────────────────────────────────

/// `basename` accepts for every text and ignores the lowering verdict.
pub proof fn basename_always(
    text: Expr,
    lower_accepts: bool,
)
    ensures
        try_lower_command_spec(text, seq!['b', 'a', 's', 'e', 'n', 'a', 'm', 'e'],
            lower_accepts) == Some(CmdOut::Basename),
{
}

/// `dirname` accepts for every text and ignores the lowering verdict.
pub proof fn dirname_always(
    text: Expr,
    lower_accepts: bool,
)
    ensures
        try_lower_command_spec(text, seq!['d', 'i', 'r', 'n', 'a', 'm', 'e'],
            lower_accepts) == Some(CmdOut::Dirname),
{
}

/// For any other command, acceptance is exactly the `lower_text_cmd` verdict.
pub proof fn other_accepts_iff_lower(
    text: Expr,
    cmd_name: Seq<char>,
    lower_accepts: bool,
)
    requires
        !is_basename(cmd_name),
        !is_dirname(cmd_name),
    ensures
        try_lower_command_spec(text, cmd_name, lower_accepts).is_some()
            <==> lower_accepts,
        try_lower_command_spec(text, cmd_name, lower_accepts).is_some()
            ==> try_lower_command_spec(text, cmd_name, lower_accepts)
                == Some(CmdOut::Lowered),
{
}

/// Acceptance is exactly: basename, dirname, or the lowerer accepts.
pub proof fn accepted_iff(
    text: Expr,
    cmd_name: Seq<char>,
    lower_accepts: bool,
)
    ensures
        try_lower_command_spec(text, cmd_name, lower_accepts).is_some()
            <==> is_basename(cmd_name) || is_dirname(cmd_name) || lower_accepts,
{
}

/// The two `PathName` arms are disjoint: no command name is both.
pub proof fn basename_dirname_distinct(cmd_name: Seq<char>)
    ensures
        !(is_basename(cmd_name) && is_dirname(cmd_name)),
{
}

// ── general laws: path_operand ───────────────────────────────────────

/// The sole argument is a dash-leading `Str`, when there is one.
pub open spec fn sole_arg_is_dash_str(args: Seq<Expr>) -> bool {
    if args.len() == 1 {
        match args[0] {
            Expr::Str(s) => starts_with_dash(s),
            _ => false,
        }
    } else {
        false
    }
}

/// Acceptance is exactly: one argument, not a dash-leading `Str`.
pub proof fn path_operand_accepted_iff(args: Seq<Expr>)
    ensures
        path_operand_spec(args).is_some()
            <==> args.len() == 1 && !sole_arg_is_dash_str(args),
{
}

// ── general laws: arg_to_expr ────────────────────────────────────────

/// Acceptance is exactly the accepted shape list.
pub proof fn arg_accepted_iff(a: Expr)
    ensures
        arg_to_expr_spec(a).is_some()
            <==> (exists|s: Seq<char>| a == Expr::Str(s))
                || (exists|s: Seq<char>| a == Expr::InterpLit(s))
                || a == Expr::InterpOneDyn
                || a == Expr::Var
                || a == Expr::GetVar
                || a == Expr::Param,
{
}

// ── pins: literal_text and the command decision ──────────────────────

pub proof fn literal_text_pins() {
    // Str and all-literal interpolations are literal.
    assert(literal_text_spec(Expr::Str(seq!['a', 'b'])) == Some(seq!['a', 'b']));
    assert(literal_text_spec(Expr::InterpLit(seq!['a', 'b'])) == Some(seq!['a', 'b']));
    assert(literal_text_spec(Expr::InterpMultiLit(seq!['a', 'b'])) == Some(seq!['a', 'b']));
    // Runtime shapes are not.
    assert(literal_text_spec(Expr::InterpOneDyn).is_none());
    assert(literal_text_spec(Expr::InterpOther).is_none());
    assert(literal_text_spec(Expr::Var).is_none());
    assert(literal_text_spec(Expr::Other).is_none());
}

pub proof fn command_pins() {
    // basename/dirname accept regardless of text and lowering verdict.
    assert(try_lower_command_spec(Expr::Other,
        seq!['b', 'a', 's', 'e', 'n', 'a', 'm', 'e'], false)
        == Some(CmdOut::Basename));
    assert(try_lower_command_spec(Expr::Var,
        seq!['d', 'i', 'r', 'n', 'a', 'm', 'e'], false)
        == Some(CmdOut::Dirname));
    // Another command accepts exactly when the lowerer accepts.
    assert(try_lower_command_spec(Expr::Str(seq!['x', ':', 'y']),
        seq!['c', 'u', 't'], true) == Some(CmdOut::Lowered));
    assert(try_lower_command_spec(Expr::Str(seq!['x', ':', 'y']),
        seq!['c', 'u', 't'], false).is_none());
    // A near-miss name is not basename/dirname.
    assert(seq!['b', 'a', 's', 'e'].len() == 4);
    assert(seq!['b', 'a', 's', 'e', 'n', 'a', 'm', 'e'].len() == 8);
    assert(seq!['d', 'i', 'r'].len() == 3);
    assert(seq!['d', 'i', 'r', 'n', 'a', 'm', 'e'].len() == 7);
    assert(!is_basename(seq!['b', 'a', 's', 'e']));
    assert(!is_dirname(seq!['d', 'i', 'r']));
}

// ── pins: path_operand ───────────────────────────────────────────────

pub proof fn path_operand_pins() {
    // No operand / two operands refuse.
    assert(path_operand_spec(Seq::empty()).is_none());
    assert(path_operand_spec(seq![Expr::Str(seq!['a']), Expr::Str(seq!['b'])])
        .is_none());
    // A flag refuses.
    assert(path_operand_spec(seq![Expr::Str(seq!['-', 'z']) ]).is_none());
    // A plain path is accepted.
    assert(path_operand_spec(seq![Expr::Str(seq!['a', '.', 's', 'h']) ])
        == Some(Expr::Str(seq!['a', '.', 's', 'h'])));
    // A dash later in the string is not a flag.
    assert(path_operand_spec(seq![Expr::Str(seq!['.', '/', '-', 'f']) ])
        == Some(Expr::Str(seq!['.', '/', '-', 'f'])));
    // A non-Str expression is accepted as the sole operand.
    assert(path_operand_spec(seq![Expr::Var]) == Some(Expr::Var));
    assert(path_operand_spec(seq![Expr::InterpOneDyn]) == Some(Expr::InterpOneDyn));
}

// ── pins: arg_to_expr ────────────────────────────────────────────────

pub proof fn arg_to_expr_pins() {
    // Literals become fresh literal strings.
    assert(arg_to_expr_spec(Expr::Str(seq!['p'])) == Some(ArgOut::StrLit(seq!['p'])));
    assert(arg_to_expr_spec(Expr::InterpLit(seq!['p']))
        == Some(ArgOut::StrLit(seq!['p'])));
    // A one-part dynamic interpolation passes through as itself.
    assert(arg_to_expr_spec(Expr::InterpOneDyn) == Some(ArgOut::SelfInterpDyn));
    // Reads pass through.
    assert(arg_to_expr_spec(Expr::Var) == Some(ArgOut::SelfVar));
    assert(arg_to_expr_spec(Expr::GetVar) == Some(ArgOut::SelfGetVar));
    assert(arg_to_expr_spec(Expr::Param) == Some(ArgOut::SelfParam));
}

pub proof fn arg_to_expr_refusal_pins() {
    // A multi-literal interpolation is LITERAL for literal_text but REFUSED
    // by arg_to_expr: the asymmetry is pinned, not hidden.
    assert(literal_text_spec(Expr::InterpMultiLit(seq!['a', 'b']))
        == Some(seq!['a', 'b']));
    assert(arg_to_expr_spec(Expr::InterpMultiLit(seq!['a', 'b'])).is_none());
    // Other shapes refuse.
    assert(arg_to_expr_spec(Expr::InterpOther).is_none());
    assert(arg_to_expr_spec(Expr::OtherCall).is_none());
    assert(arg_to_expr_spec(Expr::Other).is_none());
}

fn main() {}

} // verus!
