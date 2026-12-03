//! Program-level default bindings — which names a renderer must bind, and
//! which it may leave unbound.
//!
//! Python needs no declaration, so a prologue of `name = ""` / `name = 0`
//! lines is only idiomatic where a read can actually observe the shell's
//! empty value. The authority for "a read can precede every definition" is
//! the shared [`crate::shir_passes::used_before_decl`] must-defined
//! dataflow: a variable it reports is read on a control-flow path that has
//! no prior definition.
//!
//! The lint's answer is not *quite* the binding answer, and this module
//! supplies the two missing edges:
//!
//! 1. **Deferred regions.** The lint deliberately enters a function /
//!    closure body with the program-wide top-level-assigned set unioned in
//!    (its documented false-positive policy), so `x=5; f(){ echo $x; }`
//!    stays silent. That is safe for a warning, but a binding decision made
//!    from it is not: `f; x=1` calls `f` before the assignment, where bash
//!    prints `""` and an unbound Python name would raise. Each deferred body
//!    is therefore analyzed on its own — an unset read *inside* the body is
//!    kept, while `local n=$1; …; echo $n` (a local written before its read)
//!    needs no module-level binding at all.
//! 2. **Text operands.** A read can be encoded as TEXT rather than as an
//!    `IrExpr::Var`: `arith("$j+1")`, `param(OP, "v", …)`, the target name
//!    of a read-modify-write call (`setArrayAppend("z", …)`, `assign("y",
//!    "+=", …)`) and `${a[@]}` slices. The dataflow walks expressions and
//!    never sees those, so every call's string arguments are scanned for a
//!    `$name` / `${name` reference or a bare identifier (`name`, or
//!    `name[subscript]`) operand, and every such name keeps its default.
//!
//! The `definedor_hoist` transform needs no third edge: its `__sh2_dor_<n>`
//! temp is an ordinary single assignment that always runs before the
//! `DefinedOr` that reads it, so the dataflow sees the binding. What it does
//! *not* license is dropping the subject's own default (`${x:-d}` renders
//! `(x or d)`, which still reads `x`), and it does not — the subject is a
//! `Var` read like any other.
//!
//! A consumer emits a default only for the names in this set:
//!
//! ```text
//! for v in vars { if !decl_defaults::names(prog).contains(v) { continue } … }
//! ```
//!
//! The set is a `BTreeSet`, so the output order is deterministic (the
//! corpus gates compare rendered text).

use std::collections::BTreeSet;

use crate::ir::{ArithAst, InterpPart, IrExpr, IrProgram, IrStmt};
use crate::shir_passes::used_before_decl::analyze_use_before_decl;

/// Names for which a renderer must bind the shell's empty default: the
/// dataflow reports an uninitialized read (on the main path or inside a
/// deferred body), or the name is only read through a text operand. See the
/// module docs.
pub fn names(prog: &IrProgram) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = analyze_use_before_decl(prog)
        .into_iter()
        .map(|f| f.var)
        .collect();
    // Deferred bodies, analyzed as programs of their own: the lint's
    // globals-union is a warning policy, not a binding proof.
    let mut regions: Vec<Vec<IrStmt>> = Vec::new();
    for sub in &prog.subs {
        regions.push(sub.body.clone());
    }
    survey(&prog.stmts, &mut regions, &mut out);
    for body in regions {
        let region = IrProgram {
            stmts: body,
            ..empty_program()
        };
        out.extend(analyze_use_before_decl(&region).into_iter().map(|f| f.var));
    }
    out
}

fn empty_program() -> IrProgram {
    IrProgram {
        imports: vec![],
        requires: vec![],
        stmts: vec![],
        subs: vec![],
        var_types: vec![],
        stmt_lines: vec![],
        var_lengths: vec![],
        var_const: vec![],
        var_lifetimes: vec![],
        var_nospace: vec![],
        var_storage: vec![],
        var_bash_env: vec![],
    }
}

/// Find the deferred bodies (function / arrow / lambda) that need their own
/// dataflow, and harvest the text-encoded reads anywhere in the program
/// (including inside a body — that channel is invisible to the dataflow of
/// every region).
fn survey(stmts: &[IrStmt], regions: &mut Vec<Vec<IrStmt>>, text: &mut BTreeSet<String>) {
    for st in stmts {
        survey_stmt(st, regions, text);
    }
}

fn survey_stmt(st: &IrStmt, regions: &mut Vec<Vec<IrStmt>>, text: &mut BTreeSet<String>) {
    match st {
        IrStmt::Function { body, named_blocks, .. } => {
            // The body's own analysis recurses into nested functions and
            // closures, so there is no need to enumerate them again here.
            regions.push(body.clone());
            for (_, b) in named_blocks {
                regions.push(b.clone());
            }
        }
        IrStmt::Assign { targets, expr, asm } => {
            survey_expr(expr, regions, text);
            for t in targets {
                for k in &t.indices {
                    survey_expr(k, regions, text);
                }
            }
            if let Some(spec) = asm {
                for (_, e) in &spec.outputs {
                    survey_expr(e, regions, text);
                }
                for (_, e) in &spec.inputs {
                    survey_expr(e, regions, text);
                }
            }
        }
        IrStmt::Declare { init, .. } => {
            if let Some(e) = init {
                survey_expr(e, regions, text);
            }
        }
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                survey_expr(e, regions, text);
            }
        }
        IrStmt::Expr(e) | IrStmt::Output { value: e, .. } => survey_expr(e, regions, text),
        IrStmt::WriteFile { path, content, .. } => {
            survey_expr(path, regions, text);
            survey_expr(content, regions, text);
        }
        IrStmt::If { cond, then, elsifs, else_ } => {
            survey_expr(cond, regions, text);
            survey(then, regions, text);
            for (c, b) in elsifs {
                survey_expr(c, regions, text);
                survey(b, regions, text);
            }
            survey(else_, regions, text);
        }
        IrStmt::Case { discriminant, clauses } => {
            survey_expr(discriminant, regions, text);
            for cl in clauses {
                survey(&cl.body, regions, text);
            }
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            survey(body, regions, text);
            for ex in excepts {
                if let Some(m) = &ex.match_expr {
                    survey_expr(m, regions, text);
                }
                survey(&ex.body, regions, text);
            }
            survey(else_body, regions, text);
            survey(finally_body, regions, text);
        }
        IrStmt::Select { clauses } => {
            for cl in clauses {
                if let Some(c) = &cl.ch {
                    survey_expr(c, regions, text);
                }
                if let Some(v) = &cl.value {
                    survey_expr(v, regions, text);
                }
                survey(&cl.body, regions, text);
            }
        }
        IrStmt::While { cond, body } | IrStmt::DoWhile { cond, body, .. } => {
            survey_expr(cond, regions, text);
            survey(body, regions, text);
        }
        IrStmt::For { iter, body, .. } => {
            survey_expr(iter, regions, text);
            survey(body, regions, text);
        }
        IrStmt::ForInit { init, cond, step, body } => {
            survey(init, regions, text);
            survey_expr(cond, regions, text);
            survey(step, regions, text);
            survey(body, regions, text);
        }
        IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => survey(b, regions, text),
        IrStmt::Pipeline { stages, .. } => {
            for s in stages {
                survey(s, regions, text);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            for r in redirects {
                survey_expr(&r.target, regions, text);
            }
            survey(inner, regions, text);
        }
        IrStmt::Exec { cmd, args, redirects, env, .. } => {
            survey_expr(cmd, regions, text);
            for a in args {
                survey_expr(a, regions, text);
            }
            for r in redirects {
                survey_expr(r, regions, text);
            }
            for (_, v) in env {
                survey_expr(v, regions, text);
            }
        }
        IrStmt::SetChildError(e) | IrStmt::Warn { expr: e, .. } | IrStmt::Die { expr: e, .. } => {
            survey_expr(e, regions, text)
        }
        IrStmt::Return(Some(e)) | IrStmt::Exit(Some(e)) => survey_expr(e, regions, text),
        IrStmt::Asm { outputs, inputs, .. } => {
            for (_, e) in outputs {
                survey_expr(e, regions, text);
            }
            for (_, e) in inputs {
                survey_expr(e, regions, text);
            }
        }
        IrStmt::Shaderize { body, .. } => survey(body, regions, text),
        IrStmt::Ext(n) => {
            for c in crate::shir_nodes::ExtNode::children(&**n) {
                survey_stmt(c, regions, text);
            }
        }
        IrStmt::Require(_)
        | IrStmt::RawText(_)
        | IrStmt::Label(_)
        | IrStmt::Goto(_)
        | IrStmt::Continue
        | IrStmt::Break
        | IrStmt::Return(None)
        | IrStmt::Exit(None) => {}
    }
}

fn survey_expr(e: &IrExpr, regions: &mut Vec<Vec<IrStmt>>, text: &mut BTreeSet<String>) {
    match e {
        IrExpr::Arrow(body) => regions.push(body.clone()),
        IrExpr::Lambda { body, .. } => regions.push(body.clone()),
        IrExpr::Call { args, .. } | IrExpr::MethodCall { args, .. } => {
            for a in args {
                text_reads(a, text);
                survey_expr(a, regions, text);
            }
            if let IrExpr::MethodCall { obj, .. } = e {
                survey_expr(obj, regions, text);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            survey_expr(lhs, regions, text);
            survey_expr(rhs, regions, text);
        }
        IrExpr::Ternary { cond, then, else_ } => {
            survey_expr(cond, regions, text);
            survey_expr(then, regions, text);
            survey_expr(else_, regions, text);
        }
        IrExpr::DefinedOr { expr, default } => {
            survey_expr(expr, regions, text);
            survey_expr(default, regions, text);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    survey_expr(x, regions, text);
                }
            }
        }
        IrExpr::Capture { expr, .. } | IrExpr::Splice(expr) => survey_expr(expr, regions, text),
        IrExpr::Index { key, .. } => survey_expr(key, regions, text),
        IrExpr::Array(items) => {
            for i in items {
                survey_expr(i, regions, text);
            }
        }
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            survey_expr(iter, regions, text);
            survey_expr(elem, regions, text);
            if let Some(c) = cond {
                survey_expr(c, regions, text);
            }
        }
        IrExpr::Object(props) => {
            for (_, v) in props {
                survey_expr(v, regions, text);
            }
        }
        IrExpr::Arith(a, _) => survey_arith(a, regions, text),
        IrExpr::Ext(n) => {
            for c in n.children() {
                survey_expr(c, regions, text);
            }
        }
        IrExpr::Str(_, _)
        | IrExpr::Int(_)
        | IrExpr::Bool(_)
        | IrExpr::Json(_)
        | IrExpr::Regex { .. }
        | IrExpr::Range { .. }
        | IrExpr::Var(_, _)
        | IrExpr::Ident(_)
        | IrExpr::RawExpr(_) => {}
    }
}

fn survey_arith(a: &ArithAst, regions: &mut Vec<Vec<IrStmt>>, text: &mut BTreeSet<String>) {
    match a {
        ArithAst::Bin { lhs, rhs, .. } => {
            survey_arith(lhs, regions, text);
            survey_arith(rhs, regions, text);
        }
        ArithAst::Un { arg, .. } => survey_arith(arg, regions, text),
        ArithAst::Cond { test, then, else_ } => {
            survey_arith(test, regions, text);
            survey_arith(then, regions, text);
            survey_arith(else_, regions, text);
        }
        ArithAst::Assign { rhs, .. } => survey_arith(rhs, regions, text),
        ArithAst::Index { key, .. } => survey_arith(key, regions, text),
        ArithAst::Cast { arg, .. } => survey_arith(arg, regions, text),
        ArithAst::Var(_)
        | ArithAst::Ident(_)
        | ArithAst::IncDec { .. }
        | ArithAst::Num(_)
        | ArithAst::Sizeof(_) => {}
    }
}

/// A `$name` / `${name` reference in a string literal, or a bare identifier
/// (optionally with a subscript) operand — the read channels the expression
/// dataflow cannot see. See the module docs, point 2.
fn text_reads(e: &IrExpr, out: &mut BTreeSet<String>) {
    let s = match e {
        IrExpr::Str(s, _) => s,
        _ => return,
    };
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' {
            let mut j = i + 1;
            if j < b.len() && b[j] == b'{' {
                j += 1;
            }
            let start = j;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            if j > start {
                out.insert(s[start..j].to_string());
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    // A name operand: `z`, `primes[@]`, `a[1]`. Only the base is a binding.
    let base: String = s
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let rest = &s[base.len()..];
    let ident = !base.is_empty()
        && !base.as_bytes()[0].is_ascii_digit()
        && (rest.is_empty() || (rest.starts_with('[') && rest.ends_with(']')));
    if ident {
        out.insert(base);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, IrSub, StrStyle};

    fn empty_prog() -> IrProgram {
        empty_program()
    }

    fn assign(var: &str, expr: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr,
            asm: None,
        }
    }

    fn read(var: &str) -> IrExpr {
        IrExpr::Var(var.to_string(), None)
    }

    fn echo(var: &str) -> IrStmt {
        IrStmt::Output {
            value: read(var),
            newline: true,
            target: None,
        }
    }

    fn declare(var: &str, init: Option<IrExpr>) -> IrStmt {
        IrStmt::Declare {
            vars: vec![crate::ir::Decl {
                name: var.to_string(),
                sigil: None,
            }],
            init,
            local: true,
        }
    }

    fn func(body: Vec<IrStmt>) -> IrStmt {
        IrStmt::Function {
            name: "f".to_string(),
            params: vec![],
            body,
            named_blocks: vec![],
        }
    }

    #[test]
    fn empty_program_needs_no_default() {
        assert!(names(&empty_prog()).is_empty());
    }

    #[test]
    fn read_before_write_keeps_its_default() {
        let prog = IrProgram {
            stmts: vec![echo("x"), assign("x", IrExpr::Int(1))],
            ..empty_prog()
        };
        assert!(names(&prog).contains("x"));
    }

    #[test]
    fn write_before_read_needs_no_default() {
        let prog = IrProgram {
            stmts: vec![assign("x", IrExpr::Int(1)), echo("x")],
            ..empty_prog()
        };
        assert!(!names(&prog).contains("x"));
    }

    #[test]
    fn conditional_write_keeps_its_default() {
        // `if c; then x=1; fi; echo $x` — x is unset when the branch is
        // skipped, so the binding is observable.
        let prog = IrProgram {
            stmts: vec![
                IrStmt::If {
                    cond: IrExpr::Bool(true),
                    then: vec![assign("x", IrExpr::Int(1))],
                    elsifs: vec![],
                    else_: vec![],
                },
                echo("x"),
            ],
            ..empty_prog()
        };
        assert!(names(&prog).contains("x"));
    }

    #[test]
    fn function_local_written_before_its_read_needs_no_default() {
        // `local n=$1; …; echo $n` — the body's own dataflow proves the
        // local is bound before every read, so no module-level line.
        let prog = IrProgram {
            stmts: vec![func(vec![declare("n", Some(IrExpr::Int(1))), echo("n")])],
            ..empty_prog()
        };
        assert!(!names(&prog).contains("n"));
    }

    #[test]
    fn function_local_read_before_its_write_keeps_its_default() {
        let prog = IrProgram {
            stmts: vec![func(vec![echo("m"), declare("m", Some(IrExpr::Int(1)))])],
            ..empty_prog()
        };
        assert!(names(&prog).contains("m"));
    }

    #[test]
    fn function_body_read_keeps_its_default_even_when_the_lint_is_silent() {
        // `f(){ echo $x; }; f; x=1` — the lint unions the top-level
        // assignments into the body's entry set (documented false-positive
        // policy), but the call can precede the assignment.
        let prog = IrProgram {
            stmts: vec![func(vec![echo("x")]), assign("x", IrExpr::Int(1))],
            ..empty_prog()
        };
        assert!(names(&prog).contains("x"));
    }

    #[test]
    fn sub_body_read_keeps_its_default() {
        let prog = IrProgram {
            subs: vec![IrSub {
                name: "f".to_string(),
                params: vec![],
                param_defaults: vec![],
                body: vec![echo("x")],
            }],
            stmts: vec![assign("x", IrExpr::Int(1))],
            ..empty_prog()
        };
        assert!(names(&prog).contains("x"));
    }

    #[test]
    fn param_text_read_keeps_its_default() {
        // `${v%/*}` arrives as a `param` call carrying the name as TEXT.
        let suffix = IrExpr::Call {
            func: "param".to_string(),
            args: vec![
                IrExpr::Str("%".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Str("v".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Str("/*".to_string(), StrStyle::DoubleQuoted),
            ],
        };
        let prog = IrProgram {
            stmts: vec![assign("x", suffix)],
            ..empty_prog()
        };
        assert!(names(&prog).contains("v"));
    }

    #[test]
    fn arith_text_read_keeps_its_default() {
        // `j=$[$j+1]` arrives as `arith("$j+1")`; the read is TEXT.
        let prog = IrProgram {
            stmts: vec![assign(
                "j",
                IrExpr::Call {
                    func: "arith".to_string(),
                    args: vec![IrExpr::Str("$j+1".to_string(), StrStyle::DoubleQuoted)],
                },
            )],
            ..empty_prog()
        };
        assert!(names(&prog).contains("j"));
    }

    #[test]
    fn read_modify_write_name_operand_keeps_its_default() {
        // `z+=(a b)` arrives as `setArrayAppend("z", …)`: appending reads
        // the current value, so an unset z must still be bound.
        let prog = IrProgram {
            stmts: vec![assign(
                "z",
                IrExpr::Call {
                    func: "setArrayAppend".to_string(),
                    args: vec![
                        IrExpr::Str("z".to_string(), StrStyle::DoubleQuoted),
                        IrExpr::Array(vec![]),
                    ],
                },
            )],
            ..empty_prog()
        };
        assert!(names(&prog).contains("z"));
    }

    #[test]
    fn arrow_body_read_keeps_its_default() {
        let prog = IrProgram {
            stmts: vec![assign(
                "r",
                IrExpr::Arrow(vec![IrStmt::Output {
                    value: read("y"),
                    newline: true,
                    target: None,
                }]),
            )],
            ..empty_prog()
        };
        assert!(names(&prog).contains("y"));
    }

    #[test]
    fn deterministic_sorted_output() {
        let prog = IrProgram {
            stmts: vec![echo("b"), echo("a")],
            ..empty_prog()
        };
        let got: Vec<String> = names(&prog).into_iter().collect();
        assert_eq!(got, vec!["a".to_string(), "b".to_string()]);
    }
}
