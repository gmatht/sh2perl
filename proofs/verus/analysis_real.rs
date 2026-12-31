// REAL-CODE PROOF of `src/shir_passes/analysis.rs` — the shipped pass file is
// compiled into this proof crate with `#[path = ...]` and its real pure
// decision helpers for the `RuntimeFootprint` walk carry `verus_spec`
// contracts:
//   * `pure_call_name` — the 15-name pure-call allowlist;
//   * `output_target_is_runtime` — an `Output` fd target marks runtime;
//   * `expr_pure_leaf` — Int/Bool/Str/Var are leaf-pure;
//   * `arith_pure_leaf` — Num/Var/Ident/Sizeof/IncDec are leaf-pure;
//   * `stmt_pure_leaf` — Label/Goto/Return(None)/Exit(None)/Break/Continue
//     are pure control-flow leaves.
//
// PROVED (for every name / node / boolean):
//   * the pure-call table is exactly the source's 15 names (matching model
//     `pure_call` / `pure_call_table_exact` in proofs/verus/analysis.rs);
//   * an Output fd target is marked runtime exactly when it is present;
//   * each leaf predicate matches its declared variant set and rejects the
//     fail-closed cases (`Other`, nested expressions/arithmetic, and the
//     non-leaf statement shapes).
//
// NOT VERIFIED HERE (trusted boundary, stated as in status_reads_real.rs):
//   * the recursive `stmt_needs` / `expr_needs` / `arith_needs` walkers and
//     the Vec loops over program statements/subs are not verified in this
//     real-code slice; the standalone model `proofs/verus/analysis.rs`
//     proves the whole-walker soundness/completeness laws;
//   * the stub `ir` module stands for the real IR node surface;
//   * the vstd specs for String/str/Vec/Box and `matches!` desugaring.
//
// SOURCE EDITS (semantics-preserving):
//   * extracted the inline pure-call `matches!` and target/leaf tests into
//     the five named helpers above; every return value is unchanged.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/analysis_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[derive(Debug)]
pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

#[derive(Debug)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

#[derive(Debug)]
pub enum ArithAst {
    Num(i64),
    Var(String),
    Ident(String),
    Sizeof(String),
    Index { var: String, key: Box<ArithAst> },
    Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { op: String, arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
    Assign { var: String, op: String, rhs: Box<ArithAst> },
    IncDec { var: String, delta: i64, prefix: bool },
    Cast { ty: String, arg: Box<ArithAst> },
    Other,
}

#[derive(Debug)]
pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<String>),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: String, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Arith(Box<ArithAst>, Option<String>),
    Bool(bool),
    Array(Vec<IrExpr>),
    Other,
}

#[derive(Debug)]
pub struct AssignTarget {
    pub indices: Vec<IrExpr>,
}

#[derive(Debug)]
pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub enum IrStmt {
    Output { value: IrExpr, target: Option<String> },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr },
    Declare { init: Option<IrExpr> },
    DeclareArray { elements: Vec<IrExpr> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For { iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    Block(Vec<IrStmt>),
    Function { body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Label(String),
    Goto(String),
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Expr(IrExpr),
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Break,
    Continue,
    Other,
}

#[derive(Debug)]
pub struct IrSub {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for ArithAst {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AssignTarget {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for TryExcept {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrCaseClause {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrSub {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrProgram {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

pub mod shir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {
    #[verifier::external_body]
    pub fn numeric_lift_vars(_prog: &crate::ir::IrProgram) -> Vec<String> {
        Vec::new()
    }
    #[verifier::external_body]
    pub fn string_lift_vars(_prog: &crate::ir::IrProgram, _numeric: &Vec<String>) -> (Vec<String>, ()) {
        (Vec::new(), ())
    }
    #[verifier::external_body]
    pub fn analyze_var_const(_prog: &crate::ir::IrProgram) -> Vec<(String, ())> {
        Vec::new()
    }
    #[verifier::external_body]
    pub fn ir_may_enable_errexit(_prog: &crate::ir::IrProgram) -> bool {
        false
    }
    #[verifier::external_body]
    pub fn ir_may_enable_nocasematch(_prog: &crate::ir::IrProgram) -> bool {
        false
    }
    #[verifier::external_body]
    pub fn ir_has_persist_fd1(_prog: &crate::ir::IrProgram) -> bool {
        false
    }
    #[verifier::external_body]
    pub fn collect_program_functions(_stmts: &Vec<crate::ir::IrStmt>, _set: &mut std::collections::HashSet<String>) {
    }
}
}

pub mod shir_passes {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {
    pub trait Analysis {
        fn name(&self) -> &'static str;
        fn run(&self, prog: &crate::ir::IrProgram, ctx: &mut PassContext);
    }

    pub struct PassContext {
        pub lifted_numeric: Vec<String>,
        pub lifted_string: Vec<String>,
        pub const_vars: Vec<(String, ())>,
        pub may_errexit: bool,
        pub case_nocase: bool,
        pub persist_fd1: bool,
        pub program_functions: std::collections::HashSet<String>,
        pub function_sccs: Vec<Vec<usize>>,
        pub function_scc_index: std::collections::HashMap<usize, usize>,
        pub needs_runtime: bool,
    }

    pub mod scc {
        #[cfg(verus_only)]
        use vstd::prelude::*;
        verus! {
            #[verifier::external_body]
            pub fn build_call_graph(_prog: &crate::ir::IrProgram) -> Vec<(usize, Vec<usize>)> {
                Vec::new()
            }
            #[verifier::external_body]
            pub fn tarjan_sccs(_graph: &Vec<(usize, Vec<usize>)>) -> Vec<Vec<usize>> {
                Vec::new()
            }
            #[verifier::external_body]
            pub fn scc_index(_sccs: &Vec<Vec<usize>>) -> std::collections::HashMap<usize, usize> {
                std::collections::HashMap::new()
            }
        }
    }

    pub mod analysis {
        #[cfg(verus_only)]
        use vstd::prelude::*;
        verus! {
            #[verifier::external_body]
            pub fn needs_runtime(_prog: &crate::ir::IrProgram) -> bool {
                false
            }
        }
    }
}
}

pub use shir_passes::Analysis;

verus! {

pub open spec fn spec_pure_call_name(func: Seq<char>) -> bool {
    func == "builtin"@
        || func == "exec"@
        || func == "test"@
        || func == "arith"@
        || func == "getVar"@
        || func == "param"@
        || func == "arrayLen"@
        || func == "arrayIndex"@
        || func == "assign"@
        || func == "return"@
        || func == "break"@
        || func == "continue"@
        || func == "and"@
        || func == "setArray"@
        || func == "setArrayAppend"@
}

pub open spec fn spec_output_target_runtime(has_target: bool) -> bool {
    has_target
}

pub open spec fn spec_expr_pure_leaf(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Int(_) | ir::IrExpr::Bool(_) | ir::IrExpr::Str(..) | ir::IrExpr::Var(..) => true,
        _ => false,
    }
}

pub open spec fn spec_arith_pure_leaf(a: ir::ArithAst) -> bool {
    match a {
        ir::ArithAst::Num(_)
        | ir::ArithAst::Var(_)
        | ir::ArithAst::Ident(_)
        | ir::ArithAst::Sizeof(_)
        | ir::ArithAst::IncDec { .. } => true,
        _ => false,
    }
}

pub open spec fn spec_stmt_pure_leaf(s: ir::IrStmt) -> bool {
    match s {
        ir::IrStmt::Label(_)
        | ir::IrStmt::Goto(_)
        | ir::IrStmt::Return(None)
        | ir::IrStmt::Exit(None)
        | ir::IrStmt::Break
        | ir::IrStmt::Continue => true,
        _ => false,
    }
}

// ---- fidelity pins --------------------------------------------------------

proof fn pin_pure_call_table() {
    assert(spec_pure_call_name("builtin"@));
    assert(spec_pure_call_name("exec"@));
    assert(spec_pure_call_name("test"@));
    assert(spec_pure_call_name("arith"@));
    assert(spec_pure_call_name("getVar"@));
    assert(spec_pure_call_name("param"@));
    assert(spec_pure_call_name("arrayLen"@));
    assert(spec_pure_call_name("arrayIndex"@));
    assert(spec_pure_call_name("assign"@));
    assert(spec_pure_call_name("return"@));
    assert(spec_pure_call_name("break"@));
    assert(spec_pure_call_name("continue"@));
    assert(spec_pure_call_name("and"@));
    assert(spec_pure_call_name("setArray"@));
    assert(spec_pure_call_name("setArrayAppend"@));
    assert(!spec_pure_call_name("capture"@));
    assert(!spec_pure_call_name("pipeline"@));
    assert(!spec_pure_call_name("setVar"@));
}

proof fn pin_output_target_rule() {
    assert(spec_output_target_runtime(true));
    assert(!spec_output_target_runtime(false));
}

proof fn pin_expr_pure_leafs(s: String, args: Vec<ir::IrExpr>) {
    assert(spec_expr_pure_leaf(ir::IrExpr::Int(0)));
    assert(spec_expr_pure_leaf(ir::IrExpr::Bool(true)));
    assert(spec_expr_pure_leaf(ir::IrExpr::Str(s, ir::StrStyle::SingleQuoted)));
    assert(spec_expr_pure_leaf(ir::IrExpr::Var(s, None)));
    assert(!spec_expr_pure_leaf(ir::IrExpr::Index {
        var: s,
        key: Box::new(ir::IrExpr::Int(0)),
    }));
    assert(!spec_expr_pure_leaf(ir::IrExpr::Call {
        func: s,
        args,
    }));
    assert(!spec_expr_pure_leaf(ir::IrExpr::Other));
}

proof fn pin_arith_pure_leafs(s: String) {
    assert(spec_arith_pure_leaf(ir::ArithAst::Num(1)));
    assert(spec_arith_pure_leaf(ir::ArithAst::Var(s)));
    assert(spec_arith_pure_leaf(ir::ArithAst::Ident(s)));
    assert(spec_arith_pure_leaf(ir::ArithAst::Sizeof(s)));
    assert(spec_arith_pure_leaf(ir::ArithAst::IncDec {
        var: s,
        delta: 1,
        prefix: false,
    }));
    assert(!spec_arith_pure_leaf(ir::ArithAst::Bin {
        op: s,
        lhs: Box::new(ir::ArithAst::Num(1)),
        rhs: Box::new(ir::ArithAst::Num(2)),
    }));
    assert(!spec_arith_pure_leaf(ir::ArithAst::Other));
}

proof fn pin_stmt_pure_leafs(s: String) {
    assert(spec_stmt_pure_leaf(ir::IrStmt::Label(s)));
    assert(spec_stmt_pure_leaf(ir::IrStmt::Goto(s)));
    assert(spec_stmt_pure_leaf(ir::IrStmt::Return(None)));
    assert(spec_stmt_pure_leaf(ir::IrStmt::Exit(None)));
    assert(spec_stmt_pure_leaf(ir::IrStmt::Break));
    assert(spec_stmt_pure_leaf(ir::IrStmt::Continue));
    assert(!spec_stmt_pure_leaf(ir::IrStmt::Output {
        value: ir::IrExpr::Int(0),
        target: None,
    }));
    assert(!spec_stmt_pure_leaf(ir::IrStmt::Return(Some(ir::IrExpr::Int(0)))));
    assert(!spec_stmt_pure_leaf(ir::IrStmt::Other));
}

} // verus!

#[path = "../../src/shir_passes/analysis.rs"]
mod real;

fn main() {}
