// PROOF OF THE REAL `param_var` — sh2perl/src/transforms/text_ops.rs
//
// `param_var(name) -> Option<IrExpr>` turns a variable NAME into the shIR's
// plain-read form `param("", name)`:
//
//   - `IrExpr::Str(s, _)` yields
//     `Some(IrExpr::Call { func: "param",
//        args: [Str("", DoubleQuoted), Str(s, DoubleQuoted)] })`;
//   - every other expression (Var, Int, Call, Interpolate, ...) yields `None`.
//
// The function is annotated `#[allow(dead_code)]`: the live callers in the
// file use `param_var_read` (a different helper). The model still matches the
// source definition exactly.
//
// NOT MODELLED: the Rust IR enum itself, the `StrStyle` carried on the two
// argument strings (the source uses `DoubleQuoted` for both; the model only
// records the scope and the name), and runtime evaluation.

use vstd::prelude::*;

verus! {

/// The expression shapes `param_var` distinguishes.
pub enum IrShape {
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// Any other expression.
    Other,
}

/// The `param("", name)` call the function builds.
pub struct ParamCall {
    pub func: Seq<char>,
    pub scope: Seq<char>,
    pub name: Seq<char>,
}

pub open spec fn param_name() -> Seq<char> {
    seq!['p', 'a', 'r', 'a', 'm']
}

// ── the param_var decision ───────────────────────────────────────────

pub open spec fn param_var_spec(name: IrShape) -> Option<ParamCall> {
    match name {
        IrShape::Str(s) => Some(ParamCall {
            func: param_name(),
            scope: Seq::empty(),
            name: s,
        }),
        IrShape::Other => None,
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Accepted exactly for a string literal.
pub proof fn accepted_iff_is_str(name: IrShape)
    ensures
        param_var_spec(name).is_some() <==> matches!(name, IrShape::Str(_)),
{
}

/// Every accepted result is the two-argument `param` call: function name
/// `param`, an empty scope, and the input variable name.
pub proof fn accepted_is_param_call(name: IrShape)
    requires
        param_var_spec(name).is_some(),
    ensures
        exists|s: Seq<char>| name == IrShape::Str(s)
            && param_var_spec(name) == Some(ParamCall {
                func: param_name(),
                scope: Seq::empty(),
                name: s,
            }),
{
    match name {
        IrShape::Str(s) => {}
        IrShape::Other => { assert(false); }
    }
}

// ── pins: accepted shapes ───────────────────────────────────────────

pub proof fn accepted_pins() {
    // Empty variable name is accepted.
    assert(param_var_spec(IrShape::Str(Seq::empty())) == Some(ParamCall {
        func: param_name(),
        scope: Seq::empty(),
        name: Seq::empty(),
    }));

    // Ordinary name: `param("", "x")`.
    assert(param_var_spec(IrShape::Str(seq!['x'])) == Some(ParamCall {
        func: param_name(),
        scope: Seq::empty(),
        name: seq!['x'],
    }));
}

// ── pins: refusals ──────────────────────────────────────────────────

pub proof fn refusal_pins() {
    // Any non-Str expression shape refuses.
    assert(param_var_spec(IrShape::Other).is_none());
}

fn main() {}

} // verus!
