//! Fixed-width C integer analysis for Fil-C-native C output.
//!
//! The C frontend preserves C integer widths in SHIR (`var_types` entries and
//! `ArithAst::Cast` nodes). The legacy BigInt/GMP classifier in
//! `shir::arith_refs_bigint` treats every `Int64`/`UInt64` cast as an
//! arbitrary-precision marker. For C programs that is wrong: a `(long long)`
//! cast is a fixed-width C cast, and homing those values in GMP makes the C
//! backend emit `#include <gmp.h>`, which breaks Fil-C builds (filcc has no
//! GMP headers).
//!
//! This module separates the two meanings. When a program declares C
//! fixed-width variables (or uses C-only 32-bit width casts), fixed-width
//! `Cast` nodes are native C casts and do not count as BigInt references.
//! Programs without such evidence keep the existing BigInt interpretation.

use crate::ir::{ArithAst, InterpPart, IrExpr, IrProgram, IrStmt, IrType};
use std::collections::BTreeSet;

/// Verdict for the fixed-width C integer analysis.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FixedWidth {
    /// True when the program uses native C fixed-width integer types: at
    /// least one fixed-width entry in `IrProgram::var_types`, or a C-only
    /// 32-bit cast target (`Int32`/`UInt32`). In this mode a fixed-width
    /// `Cast` is a native C cast, not an arbitrary-precision marker.
    pub native_c_widths: bool,
    /// Variables declared with fixed-width C integer types (`Int32`,
    /// `UInt32`, `Int64`, `UInt64`). Sorted for deterministic output.
    pub vars: BTreeSet<String>,
}

impl FixedWidth {
    /// Whether `name` is a declared fixed-width C integer variable.
    pub fn is_fixed_var(&self, name: &str) -> bool {
        self.vars.contains(name)
    }

    /// Whether a `Cast` to `ty` is a native C fixed-width cast in this
    /// program. False when the program has no native width evidence, so the
    /// legacy BigInt interpretation must be preserved.
    pub fn cast_is_native(&self, ty: &IrType) -> bool {
        self.native_c_widths && is_fixed_width_type(ty)
    }
}

/// True for the fixed-width C integer types (`Int32`, `UInt32`, `Int64`,
/// `UInt64`); false for widthless `Int`, strings, floats and any other
/// variant.
pub fn is_fixed_width_type(ty: &IrType) -> bool {
    matches!(
        ty,
        IrType::Int32 | IrType::UInt32 | IrType::Int64 | IrType::UInt64
    )
}

/// The shared SHIR analysis entry point (registered in `Pipeline::canonical`).
pub struct FilCInts;

impl super::Analysis for FilCInts {
    fn name(&self) -> &'static str {
        "filc_ints"
    }

    fn run(&self, prog: &IrProgram, ctx: &mut crate::shir_passes::PassContext) {
        ctx.filc_ints = analyze(prog);
    }
}

/// Scan a program for fixed-width C integer evidence.
///
/// Collects fixed-width `var_types` entries and walks every statement,
/// subroutine, expression and arithmetic tree to find `Cast` nodes. C-only
/// 32-bit cast targets (`Int32`/`UInt32`) also prove native C width mode even
/// when `var_types` is empty.
pub fn analyze(prog: &IrProgram) -> FixedWidth {
    let mut fw = FixedWidth::default();
    for (name, ty) in &prog.var_types {
        if is_fixed_width_type(ty) {
            fw.vars.insert(name.clone());
            fw.native_c_widths = true;
        }
    }

    let mut saw_c_width_cast = false;
    walk_stmts(&prog.stmts, &mut saw_c_width_cast);
    for sub in &prog.subs {
        for d in &sub.param_defaults {
            if let Some(e) = d {
                walk_expr(e, &mut saw_c_width_cast);
            }
        }
        walk_stmts(&sub.body, &mut saw_c_width_cast);
    }
    if saw_c_width_cast {
        fw.native_c_widths = true;
    }
    fw
}

/// BigInt-reference check that understands native C fixed-width casts.
///
/// Mirrors `shir::arith_refs_bigint` for non-fixed cases. When
/// [`FixedWidth::native_c_widths`] is true, a cast to a fixed-width type is a
/// native C cast: recurse into its operand instead of treating
/// `Int64`/`UInt64` as the BigInt marker. Fixed-width variables are not
/// BigInt variables in that mode even if a stale BigInt set contains them.
pub fn arith_refs_bigint(
    a: &ArithAst,
    bigint_vars: &BTreeSet<String>,
    fw: &FixedWidth,
) -> bool {
    match a {
        ArithAst::Num(_) => false,
        ArithAst::Var(n) | ArithAst::Ident(n) => {
            if fw.native_c_widths && fw.is_fixed_var(n) {
                false
            } else {
                bigint_vars.contains(n)
            }
        }
        ArithAst::Index { key, .. } => arith_refs_bigint(key, bigint_vars, fw),
        ArithAst::Bin { lhs, rhs, .. } => {
            arith_refs_bigint(lhs, bigint_vars, fw)
                || arith_refs_bigint(rhs, bigint_vars, fw)
        }
        ArithAst::Un { arg, .. } => arith_refs_bigint(arg, bigint_vars, fw),
        ArithAst::Cond { test, then, else_ } => {
            arith_refs_bigint(test, bigint_vars, fw)
                || arith_refs_bigint(then, bigint_vars, fw)
                || arith_refs_bigint(else_, bigint_vars, fw)
        }
        ArithAst::Assign { rhs, .. } => arith_refs_bigint(rhs, bigint_vars, fw),
        ArithAst::IncDec { var, .. } => {
            !(fw.native_c_widths && fw.is_fixed_var(var)) && bigint_vars.contains(var)
        }
        ArithAst::Sizeof(_) => false,
        ArithAst::Cast { ty, arg } => {
            if fw.native_c_widths && is_fixed_width_type(ty) {
                arith_refs_bigint(arg, bigint_vars, fw)
            } else {
                match ty {
                    IrType::Int64 | IrType::UInt64 => true,
                    _ => arith_refs_bigint(arg, bigint_vars, fw),
                }
            }
        }
    }
}

fn scan_arith(a: &ArithAst, saw_c_width_cast: &mut bool) {
    match a {
        ArithAst::Num(_) | ArithAst::Var(_) | ArithAst::Ident(_) | ArithAst::Sizeof(_) => {}
        ArithAst::Index { key, .. } => scan_arith(key, saw_c_width_cast),
        ArithAst::Bin { lhs, rhs, .. } => {
            scan_arith(lhs, saw_c_width_cast);
            scan_arith(rhs, saw_c_width_cast);
        }
        ArithAst::Un { arg, .. } => scan_arith(arg, saw_c_width_cast),
        ArithAst::Cond { test, then, else_ } => {
            scan_arith(test, saw_c_width_cast);
            scan_arith(then, saw_c_width_cast);
            scan_arith(else_, saw_c_width_cast);
        }
        ArithAst::Assign { rhs, .. } => scan_arith(rhs, saw_c_width_cast),
        ArithAst::IncDec { .. } => {}
        ArithAst::Cast { ty, arg } => {
            if matches!(ty, IrType::Int32 | IrType::UInt32) {
                *saw_c_width_cast = true;
            }
            scan_arith(arg, saw_c_width_cast);
        }
    }
}

fn walk_expr(e: &IrExpr, saw_c_width_cast: &mut bool) {
    match e {
        IrExpr::Arith(a, _) => scan_arith(a, saw_c_width_cast),
        IrExpr::Call { args, .. } | IrExpr::Array(args) => {
            for a in args {
                walk_expr(a, saw_c_width_cast);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            walk_expr(obj, saw_c_width_cast);
            for a in args {
                walk_expr(a, saw_c_width_cast);
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            walk_expr(cond, saw_c_width_cast);
            walk_expr(then, saw_c_width_cast);
            walk_expr(else_, saw_c_width_cast);
        }
        IrExpr::DefinedOr { expr, default } => {
            walk_expr(expr, saw_c_width_cast);
            walk_expr(default, saw_c_width_cast);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    walk_expr(x, saw_c_width_cast);
                }
            }
        }
        IrExpr::Capture { expr, .. } | IrExpr::Splice(expr) => {
            walk_expr(expr, saw_c_width_cast)
        }
        IrExpr::Index { key, .. } => walk_expr(key, saw_c_width_cast),
        IrExpr::BinOp { lhs, rhs, .. } => {
            walk_expr(lhs, saw_c_width_cast);
            walk_expr(rhs, saw_c_width_cast);
        }
        IrExpr::Arrow(stmts) | IrExpr::Lambda { body: stmts, .. } => {
            walk_stmts(stmts, saw_c_width_cast)
        }
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            walk_expr(iter, saw_c_width_cast);
            walk_expr(elem, saw_c_width_cast);
            if let Some(c) = cond {
                walk_expr(c, saw_c_width_cast);
            }
        }
        IrExpr::Object(pairs) => {
            for (_, v) in pairs {
                walk_expr(v, saw_c_width_cast);
            }
        }
        IrExpr::Ext(x) => {
            for c in crate::shir_nodes::ExtExpr::children(&**x) {
                walk_expr(c, saw_c_width_cast);
            }
        }
        IrExpr::Int(_)
        | IrExpr::Str(_, _)
        | IrExpr::Var(_, _)
        | IrExpr::Regex { .. }
        | IrExpr::Range { .. }
        | IrExpr::RawExpr(_)
        | IrExpr::Bool(_)
        | IrExpr::Json(_)
        | IrExpr::Ident(_) => {}
    }
}

fn walk_stmts(stmts: &[IrStmt], saw_c_width_cast: &mut bool) {
    for st in stmts {
        walk_stmt(st, saw_c_width_cast);
    }
}

fn walk_stmt(st: &IrStmt, saw_c_width_cast: &mut bool) {
    match st {
        IrStmt::Ext(x) => {
            for c in crate::shir_nodes::ExtNode::children(&**x) {
                walk_stmt(c, saw_c_width_cast);
            }
        }
        IrStmt::Output { value, .. } => walk_expr(value, saw_c_width_cast),
        IrStmt::WriteFile { path, content, .. } => {
            walk_expr(path, saw_c_width_cast);
            walk_expr(content, saw_c_width_cast);
        }
        IrStmt::Assign {
            targets, expr, asm, ..
        } => {
            for t in targets {
                for k in &t.indices {
                    walk_expr(k, saw_c_width_cast);
                }
            }
            walk_expr(expr, saw_c_width_cast);
            if let Some(spec) = asm {
                for (_, e) in &spec.outputs {
                    walk_expr(e, saw_c_width_cast);
                }
                for (_, e) in &spec.inputs {
                    walk_expr(e, saw_c_width_cast);
                }
            }
        }
        IrStmt::Declare { init, .. } => {
            if let Some(i) = init {
                walk_expr(i, saw_c_width_cast);
            }
        }
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                walk_expr(e, saw_c_width_cast);
            }
        }
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            walk_expr(cond, saw_c_width_cast);
            walk_stmts(then, saw_c_width_cast);
            for (c, b) in elsifs {
                walk_expr(c, saw_c_width_cast);
                walk_stmts(b, saw_c_width_cast);
            }
            walk_stmts(else_, saw_c_width_cast);
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            walk_stmts(body, saw_c_width_cast);
            for e in excepts {
                if let Some(m) = &e.match_expr {
                    walk_expr(m, saw_c_width_cast);
                }
                walk_stmts(&e.body, saw_c_width_cast);
            }
            walk_stmts(else_body, saw_c_width_cast);
            walk_stmts(finally_body, saw_c_width_cast);
        }
        IrStmt::For { iter, body, .. } => {
            walk_expr(iter, saw_c_width_cast);
            walk_stmts(body, saw_c_width_cast);
        }
        IrStmt::ForInit { init, cond, step, body } => {
            walk_stmts(init, saw_c_width_cast);
            walk_expr(cond, saw_c_width_cast);
            walk_stmts(step, saw_c_width_cast);
            walk_stmts(body, saw_c_width_cast);
        }
        IrStmt::While { cond, body } => {
            walk_expr(cond, saw_c_width_cast);
            walk_stmts(body, saw_c_width_cast);
        }
        IrStmt::DoWhile { body, cond, .. } => {
            walk_stmts(body, saw_c_width_cast);
            walk_expr(cond, saw_c_width_cast);
        }
        IrStmt::Die { expr, .. }
        | IrStmt::Warn { expr, .. }
        | IrStmt::SetChildError(expr) => walk_expr(expr, saw_c_width_cast),
        IrStmt::Exec { cmd, args, redirects, env, .. } => {
            walk_expr(cmd, saw_c_width_cast);
            for a in args {
                walk_expr(a, saw_c_width_cast);
            }
            for r in redirects {
                walk_expr(r, saw_c_width_cast);
            }
            for (_, e) in env {
                walk_expr(e, saw_c_width_cast);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages {
                walk_stmts(stage, saw_c_width_cast);
            }
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            if let Some(e) = e {
                walk_expr(e, saw_c_width_cast);
            }
        }
        IrStmt::Case { discriminant, clauses } => {
            walk_expr(discriminant, saw_c_width_cast);
            for c in clauses {
                walk_stmts(&c.body, saw_c_width_cast);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            walk_stmts(inner, saw_c_width_cast);
            for r in redirects {
                walk_expr(&r.target, saw_c_width_cast);
            }
        }
        IrStmt::Function { body, named_blocks, .. } => {
            walk_stmts(body, saw_c_width_cast);
            for (_, b) in named_blocks {
                walk_stmts(b, saw_c_width_cast);
            }
        }
        IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
            walk_stmts(b, saw_c_width_cast);
        }
        IrStmt::Select { clauses } => {
            for c in clauses {
                if let Some(ch) = &c.ch {
                    walk_expr(ch, saw_c_width_cast);
                }
                if let Some(v) = &c.value {
                    walk_expr(v, saw_c_width_cast);
                }
                walk_stmts(&c.body, saw_c_width_cast);
            }
        }
        IrStmt::Asm { outputs, inputs, .. } => {
            for (_, e) in outputs {
                walk_expr(e, saw_c_width_cast);
            }
            for (_, e) in inputs {
                walk_expr(e, saw_c_width_cast);
            }
        }
        IrStmt::Expr(e) => walk_expr(e, saw_c_width_cast),
        IrStmt::Shaderize { body, .. } => walk_stmts(body, saw_c_width_cast),
        IrStmt::Continue
        | IrStmt::Break
        | IrStmt::Require(_)
        | IrStmt::RawText(_)
        | IrStmt::Label(_)
        | IrStmt::Goto(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, IrType};

    fn empty_prog(var_types: Vec<(String, IrType)>, stmts: Vec<IrStmt>) -> IrProgram {
        IrProgram {
            imports: vec![],
            requires: vec![],
            stmts,
            subs: vec![],
            var_types,
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        }
    }

    fn assign_arith(var: &str, a: ArithAst) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: IrExpr::Arith(Box::new(a), None),
            asm: None,
        }
    }

    #[test]
    fn c_typed_fixed_width_casts_are_native_not_bigint() {
        let big_cast = ArithAst::Cast {
            ty: IrType::Int64,
            arg: Box::new(ArithAst::Var("big".into())),
        };
        let u_cast = ArithAst::Cast {
            ty: IrType::UInt32,
            arg: Box::new(ArithAst::Bin {
                op: "*".into(),
                lhs: Box::new(ArithAst::Var("u".into())),
                rhs: Box::new(ArithAst::Num(2)),
            }),
        };
        let prog = empty_prog(
            vec![
                ("big".into(), IrType::Int64),
                ("u".into(), IrType::UInt32),
            ],
            vec![
                assign_arith("big", big_cast.clone()),
                assign_arith("u", u_cast),
            ],
        );
        let fw = analyze(&prog);
        assert!(fw.native_c_widths);
        assert!(fw.vars.contains("big"));
        assert!(fw.vars.contains("u"));
        assert!(fw.cast_is_native(&IrType::Int64));
        assert!(fw.cast_is_native(&IrType::UInt32));
        assert!(!fw.cast_is_native(&IrType::Int));
        assert!(!fw.cast_is_native(&IrType::Str));

        // Even if a stale bigint set still names the fixed-width var, the
        // native cast must not be treated as a GMP/BigInt reference.
        let stale: BTreeSet<String> = ["big".to_string()].into_iter().collect();
        assert!(!arith_refs_bigint(&big_cast, &stale, &fw));
        assert!(!arith_refs_bigint(&big_cast, &fw.vars, &fw));
        assert!(!arith_refs_bigint(
            &ArithAst::Cast {
                ty: IrType::UInt32,
                arg: Box::new(ArithAst::Var("u".into())),
            },
            &stale,
            &fw
        ));

        // A non-fixed variable that really is a BigInt var still counts.
        let mut bigints = BTreeSet::new();
        bigints.insert("other".to_string());
        assert!(arith_refs_bigint(
            &ArithAst::Cast {
                ty: IrType::Int64,
                arg: Box::new(ArithAst::Var("other".into())),
            },
            &bigints,
            &fw
        ));
    }

    #[test]
    fn python_like_bigint_cast_stays_bigint() {
        let cast = ArithAst::Cast {
            ty: IrType::Int64,
            arg: Box::new(ArithAst::Var("n".into())),
        };
        let prog = empty_prog(vec![], vec![assign_arith("n", cast.clone())]);
        let fw = analyze(&prog);
        assert!(!fw.native_c_widths);
        assert!(fw.vars.is_empty());
        assert!(!fw.cast_is_native(&IrType::Int64));
        let mut bigints = BTreeSet::new();
        bigints.insert("n".to_string());
        assert!(arith_refs_bigint(&cast, &bigints, &fw));
        assert!(arith_refs_bigint(
            &ArithAst::Cast {
                ty: IrType::UInt64,
                arg: Box::new(ArithAst::Num(1)),
            },
            &bigints,
            &fw
        ));
    }

    #[test]
    fn c_only_width_cast_alone_enables_native_mode() {
        let cast = ArithAst::Cast {
            ty: IrType::Int32,
            arg: Box::new(ArithAst::Bin {
                op: "+".into(),
                lhs: Box::new(ArithAst::Num(1)),
                rhs: Box::new(ArithAst::Num(2)),
            }),
        };
        let prog = empty_prog(vec![], vec![assign_arith("x", cast.clone())]);
        let fw = analyze(&prog);
        assert!(fw.native_c_widths);
        assert!(fw.cast_is_native(&IrType::Int64));
        assert!(!arith_refs_bigint(&cast, &BTreeSet::new(), &fw));
        // Without native mode the same Int32 cast still recurses, not bigint.
        let legacy = FixedWidth::default();
        assert!(!arith_refs_bigint(&cast, &BTreeSet::new(), &legacy));
    }

    #[test]
    fn fixed_width_type_predicate() {
        assert!(is_fixed_width_type(&IrType::Int32));
        assert!(is_fixed_width_type(&IrType::UInt32));
        assert!(is_fixed_width_type(&IrType::Int64));
        assert!(is_fixed_width_type(&IrType::UInt64));
        assert!(!is_fixed_width_type(&IrType::Int));
        assert!(!is_fixed_width_type(&IrType::Str));
        assert!(!is_fixed_width_type(&IrType::AsciiStr));
        assert!(!is_fixed_width_type(&IrType::Any));
        assert!(!is_fixed_width_type(&IrType::Float(64)));
    }

    #[test]
    fn plain_arith_has_no_bigint_refs_or_cast_evidence() {
        let a = ArithAst::Bin {
            op: "+".into(),
            lhs: Box::new(ArithAst::Var("a".into())),
            rhs: Box::new(ArithAst::Num(1)),
        };
        let prog = empty_prog(vec![], vec![assign_arith("a", a.clone())]);
        let fw = analyze(&prog);
        assert!(!fw.native_c_widths);
        let mut bigints = BTreeSet::new();
        bigints.insert("a".to_string());
        assert!(arith_refs_bigint(&a, &bigints, &fw));
        assert!(!arith_refs_bigint(&ArithAst::Num(7), &bigints, &fw));
    }
}
