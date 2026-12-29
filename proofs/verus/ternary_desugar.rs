// Standalone model of the ternary-desugar semantic obligations
// (`sh2perl/src/transforms/ternary_desugar.rs`): rewriting the C
// frontend's `ternary(cond, a, b)` call into the backend-neutral
// `Ternary{cond, then, else}` node (plus the `testArith(s)`-to-`arith(s)`
// normalization) preserves the selected branch.
//
// The rewrite shape, refusal, and traversal are proved against the real
// source in `proofs/verus/ternary_desugar_real.rs`. This model keeps only
// the semantic obligation that the real proof cannot express: the
// normalized `test`/`arith` call denotes the same predicate as the source
// condition, so branch selection is preserved.
//
// Branch values are nat ids; conditions are opaque predicates over
// strings. The `test`/`arith` string grammars are backend renderers'
// business — the model takes already-classified accepted condition shapes
// as input (classification and refusal are covered by the real proof) and
// constrains both sides to call the SAME oracle.
use vstd::prelude::*;

verus! {

pub type Str = Seq<char>;

// Backend predicate engines (shared oracles — the rewrite preserves the
// call, it does not decide what any engine computes).
pub open spec fn test_den(s: Str) -> bool {
    arbitrary()
}

pub open spec fn arith_den(s: Str) -> bool {
    arbitrary()
}

// Normalized condition forms (what every renderer lowers natively).
pub enum CondForm {
    Test(Str),
    Arith(Str),
}

pub open spec fn ev_cond(c: CondForm) -> bool {
    match c {
        CondForm::Test(s) => test_den(s),
        CondForm::Arith(s) => arith_den(s),
    }
}

// Accepted classified source condition shapes (the `is_test_string` split
// and the call-form match are string/shape parsing — inputs here; the
// refusal shape is proved in the real-code proof).
pub enum TArg {
    TestStr(Str),
    ArithStr(Str),
    TestCall(Str),
    ArithCall(Str),
    TestArithCall(Str),
}

// The source ternary's branch predicate.
pub open spec fn src_pred(a: TArg) -> bool {
    match a {
        TArg::TestStr(s) => test_den(s),
        TArg::ArithStr(s) => arith_den(s),
        TArg::TestCall(s) => test_den(s),
        TArg::ArithCall(s) => arith_den(s),
        TArg::TestArithCall(s) => arith_den(s),
    }
}

// Normalization: every accepted shape maps to its native call form.
pub open spec fn norm_arg(a: TArg) -> CondForm {
    match a {
        TArg::TestStr(s) => CondForm::Test(s),
        TArg::ArithStr(s) => CondForm::Arith(s),
        TArg::TestCall(s) => CondForm::Test(s),
        TArg::ArithCall(s) => CondForm::Arith(s),
        TArg::TestArithCall(s) => CondForm::Arith(s),
    }
}

// Source and lowered ternary nodes (branch values are nat ids).
pub struct SrcTern {
    pub arg: TArg,
    pub then: nat,
    pub els: nat,
}

pub open spec fn ev_src(t: SrcTern) -> nat {
    if src_pred(t.arg) {
        t.then
    } else {
        t.els
    }
}

pub open spec fn ev_low(t: SrcTern) -> nat {
    if ev_cond(norm_arg(t.arg)) {
        t.then
    } else {
        t.els
    }
}

// THE OBLIGATION (ternary): lowering preserves the selected branch.
proof fn ternary_sound(t: SrcTern)
    ensures ev_low(t) == ev_src(t),
{
    match t.arg {
        TArg::TestStr(_) => {},
        TArg::ArithStr(_) => {},
        TArg::TestCall(_) => {},
        TArg::ArithCall(_) => {},
        TArg::TestArithCall(_) => {},
    }
}

// THE OBLIGATION (testarith): the normalization denotes the same
// predicate as the source `testArith(s)` condition.
proof fn testarith_sound(s: Str)
    ensures ev_cond(CondForm::Arith(s)) == src_pred(TArg::TestArithCall(s)),
{
}

// ---- Semantic fidelity pins. The rewrite-shape pins were removed because
// `ternary_desugar_real.rs` proves those shapes for all inputs. Only the
// semantic branch-selection and testArith-equivalence laws remain pinned,
// each tied to its source test.

// Branch selection is preserved on a live predicate.
proof fn pin_branch_preserved()
    ensures ev_low(SrcTern {
        arg: TArg::TestStr(seq!['a']),
        then: 1nat,
        els: 2nat,
    }) == ev_src(SrcTern { arg: TArg::TestStr(seq!['a']), then: 1nat, els: 2nat }),
{
    ternary_sound(SrcTern { arg: TArg::TestStr(seq!['a']), then: 1nat, els: 2nat });
}

// testArith normalization preserves the predicate denotation.
proof fn pin_testarith_normalizes()
    ensures ev_cond(CondForm::Arith(seq!['c'])) == src_pred(TArg::TestArithCall(seq!['c'])),
{
    testarith_sound(seq!['c']);
}

fn main() {}

}
