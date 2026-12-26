//! "Is this name a list EVERYWHERE it is written?" — the fact a renderer
//! needs before it may print a native list idiom (`a.append(v)`,
//! `a.extend([...])`, `a = [...]`).
//!
//! The shell has no list/scalar split at the syntax level: `a=(x)` then
//! `a=5` is legal, `a+=(v)` on an unset name starts an ARRAY while
//! `a+=(v)` on the string `""` concatenates, and `for a in …` rebinds the
//! name to a word. A renderer that prints `.append` for the unset case
//! raises `NameError` and for the re-assigned-scalar case raises
//! `AttributeError`, so "this name is only ever a list" is a whole-program
//! verdict, not a local guess. It belongs here, beside the census and the
//! structure selection it complements, so every consumer shares one rule
//! (the python renderer today; C/Rust/estree when they grow list idioms).
//!
//! The rule is the strongest simple one — **every** write of the name is a
//! LIST write — and every write form is classified, because MISSING a
//! scalar write is the unsound direction. A name only ever READ is not in
//! the set (it is unset; the shell's "empty" is `""`, not `[]`).
//!
//! ```text
//!   a=(x y)          list write      a=5             scalar write
//!   declare -a a     list write      local a         scalar write
//!   a=(x); a+=(y)    list only       z+=(a); z=$n    scalar write (z)
//!   a=(x); a=y       scalar write    for a in …      scalar write
//!   a=(x); read a    scalar write    a=$((n+1))      scalar write
//! ```
//!
//! Name-keyed, like the census (its documented scoping gap): a `local a`
//! in one function vetoes a global `a` list elsewhere. That errs toward
//! the caller's runtime-helper fallback, which handles both shapes.

use std::collections::BTreeSet;

use crate::ir::{ArithAst, IrExpr, IrProgram, IrStmt};

/// Names whose every write in the program is a list write.
pub fn list_only_names(prog: &IrProgram) -> BTreeSet<String> {
    let mut w = Writes::default();
    w.stmts(&prog.stmts);
    for sub in &prog.subs {
        w.stmts(&sub.body);
    }
    w.list.difference(&w.other).cloned().collect()
}

/// Is this assignment RHS a LIST write? An array literal is a fresh list;
/// `setArray`/`setArrayAppend` are the core's bulk define and grow calls
/// (any other call — `setVar`, a capture, `getVar` — is a scalar write).
fn list_rhs(e: &IrExpr) -> bool {
    match e {
        IrExpr::Array(_) => true,
        IrExpr::Call { func, .. } => matches!(func.as_str(), "setArray" | "setArrayAppend"),
        _ => false,
    }
}

#[derive(Default)]
struct Writes {
    list: BTreeSet<String>,
    other: BTreeSet<String>,
}

impl Writes {
    fn stmts(&mut self, stmts: &[IrStmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &IrStmt) {
        match s {
            IrStmt::Assign { targets, expr, .. } => {
                let list = list_rhs(expr);
                for t in targets {
                    if list {
                        self.list.insert(t.var.clone());
                    } else {
                        self.other.insert(t.var.clone());
                    }
                }
                self.expr(expr);
            }
            // `local a` / `declare -i n` write the empty STRING; only a
            // list-literal initializer makes the name a list.
            IrStmt::Declare { vars, init, .. } => {
                let list = matches!(init, Some(IrExpr::Array(_)));
                for d in vars {
                    if list {
                        self.list.insert(d.name.clone());
                    } else {
                        self.other.insert(d.name.clone());
                    }
                }
                if let Some(i) = init {
                    self.expr(i);
                }
            }
            IrStmt::DeclareArray { var, elements, .. } => {
                self.list.insert(var.clone());
                for e in elements {
                    self.expr(e);
                }
            }
            IrStmt::For { var, iter, body } => {
                self.other.insert(var.clone());
                self.expr(iter);
                self.stmts(body);
            }
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                self.stmts(init);
                self.expr(cond);
                self.stmts(step);
                self.stmts(body);
            }
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => {
                self.expr(cond);
                self.stmts(then);
                for (c, b) in elsifs {
                    self.expr(c);
                    self.stmts(b);
                }
                self.stmts(else_);
            }
            IrStmt::While { cond, body } => {
                self.expr(cond);
                self.stmts(body);
            }
            IrStmt::DoWhile { body, cond, .. } => {
                self.stmts(body);
                self.expr(cond);
            }
            IrStmt::Case {
                discriminant,
                clauses,
            } => {
                self.expr(discriminant);
                for c in clauses {
                    self.stmts(&c.body);
                }
            }
            IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => self.stmts(b),
            IrStmt::Function { body, .. } => self.stmts(body),
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                self.stmts(body);
                for e in excepts {
                    if let Some(n) = &e.as_name {
                        self.other.insert(n.clone());
                    }
                    self.stmts(&e.body);
                }
                self.stmts(else_body);
                self.stmts(finally_body);
            }
            IrStmt::Exec {
                cmd,
                args,
                capture,
                ..
            } => {
                // `v=$(cmd)` is a scalar (text) write.
                if let Some(v) = capture {
                    self.other.insert(v.clone());
                }
                self.expr(cmd);
                for a in args {
                    self.expr(a);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    self.stmts(st);
                }
            }
            IrStmt::Redirect { inner, .. } => self.stmts(inner),
            IrStmt::Output { value, .. } => self.expr(value),
            IrStmt::WriteFile { path, content, .. } => {
                self.expr(path);
                self.expr(content);
            }
            IrStmt::Expr(e) => self.expr(e),
            // Leaves that cannot write a name: Exit/Return/Die/Warn/
            // Break/Continue/Require/RawText/Label/Goto/Asm/SetChildError.
            _ => {}
        }
    }

    fn expr(&mut self, e: &IrExpr) {
        match e {
            IrExpr::Call { func, args } => {
                match func.as_str() {
                    // The grow/define calls take the target in the ARG
                    // TEXT; their Assign wrapper names it too, but a bare
                    // statement-position call has only this.
                    "setArray" | "setArrayAppend" => {
                        if let Some(IrExpr::Str(name, _)) = args.first() {
                            self.list.insert(name.clone());
                        }
                    }
                    // Every runtime/builtin write channel is SCALAR.
                    "setVar" | "unset" | "read" | "readarray" | "mapfile" | "getLine"
                    | "assign" | "arith" | "arithEval" => {
                        if let Some(IrExpr::Str(name, _)) = args.first() {
                            self.other.insert(name.clone());
                        }
                    }
                    _ => {}
                }
                // A redirect-wrapped command runs in THIS shell, so the
                // assignments inside its Arrow body are real writes.
                if matches!(func.as_str(), "redirect" | "run" | "exec") {
                    for a in args {
                        if let IrExpr::Arrow(body) = a {
                            self.stmts(body);
                        }
                    }
                }
                for a in args {
                    self.expr(a);
                }
            }
            IrExpr::Arith(a, _) => self.arith(a),
            IrExpr::BinOp { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            IrExpr::Ternary { cond, then, else_ } => {
                self.expr(cond);
                self.expr(then);
                self.expr(else_);
            }
            IrExpr::DefinedOr { expr, default } => {
                self.expr(expr);
                self.expr(default);
            }
            IrExpr::Index { key, .. } => self.expr(key),
            IrExpr::Interpolate(parts) => {
                for p in parts {
                    if let crate::ir::InterpPart::Expr(x) = p {
                        self.expr(x);
                    }
                }
            }
            IrExpr::MethodCall { obj, args, .. } => {
                self.expr(obj);
                for a in args {
                    self.expr(a);
                }
            }
            IrExpr::Array(items) => {
                for a in items {
                    self.expr(a);
                }
            }
            IrExpr::Object(fields) => {
                for (_, v) in fields {
                    self.expr(v);
                }
            }
            IrExpr::Arrow(body) => self.stmts(body),
            _ => {}
        }
    }

    /// Arithmetic writes `x` — an arith store on a list name is a scalar
    /// (numeric) write, the shape `z+=(a b); z+=$n` relies on.
    fn arith(&mut self, a: &ArithAst) {
        match a {
            ArithAst::Assign { var, rhs, .. } => {
                self.other.insert(var.clone());
                self.arith(rhs);
            }
            ArithAst::IncDec { var, .. } => {
                self.other.insert(var.clone());
            }
            ArithAst::Bin { lhs, rhs, .. } => {
                self.arith(lhs);
                self.arith(rhs);
            }
            ArithAst::Un { arg, .. } => self.arith(arg),
            ArithAst::Cond { test, then, else_ } => {
                self.arith(test);
                self.arith(then);
                self.arith(else_);
            }
            ArithAst::Index { key, .. } => self.arith(key),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, IrExpr, StrStyle};

    fn prog(stmts: Vec<IrStmt>) -> IrProgram {
        IrProgram {
            imports: vec![],
            requires: vec![],
            stmts,
            subs: vec![],
            var_types: vec![],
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

    fn assign(var: &str, expr: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: Vec::new(),
            }],
            expr,
            asm: None,
        }
    }

    fn set_array(name: &str, n: usize) -> IrExpr {
        IrExpr::Array((0..n).map(|i| IrExpr::Int(i as i64)).collect())
    }

    fn append(name: &str, v: IrExpr) -> IrExpr {
        IrExpr::Call {
            func: "setArrayAppend".to_string(),
            args: vec![
                IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![v]),
            ],
        }
    }

    #[test]
    fn bulk_define_then_append_is_list_only() {
        let p = prog(vec![
            assign("xs", set_array("xs", 2)),
            assign("xs", append("xs", IrExpr::Str("v".into(), StrStyle::DoubleQuoted))),
        ]);
        let names = list_only_names(&p);
        assert!(names.contains("xs"), "xs is only ever a list: {names:?}");
    }

    #[test]
    fn a_later_scalar_write_vetoes_the_name() {
        // `z+=(a b); z+=$n` — the shell uses z as BOTH; the helper keeps it.
        let p = prog(vec![
            assign("z", append("z", IrExpr::Str("a".into(), StrStyle::DoubleQuoted))),
            assign("z", IrExpr::Call {
                func: "assign".to_string(),
                args: vec![
                    IrExpr::Str("z".to_string(), StrStyle::DoubleQuoted),
                    IrExpr::Str("+=".to_string(), StrStyle::DoubleQuoted),
                    IrExpr::Int(2),
                ],
            }),
        ]);
        let names = list_only_names(&p);
        assert!(!names.contains("z"), "a scalar write vetoes z: {names:?}");
    }

    #[test]
    fn declare_without_init_and_loop_var_are_scalar() {
        let p = prog(vec![
            IrStmt::Declare {
                vars: vec![crate::ir::Decl {
                    name: "a".to_string(),
                    sigil: None,
                }],
                init: None,
                local: true,
            },
            assign("b", set_array("b", 1)),
            IrStmt::For {
                var: "b".to_string(),
                iter: IrExpr::Array(vec![]),
                body: vec![],
            },
        ]);
        let names = list_only_names(&p);
        assert!(!names.contains("a"), "declare alone is a scalar write");
        assert!(!names.contains("b"), "a for-loop binding is a scalar write");
    }

    #[test]
    fn declare_array_and_arith_store() {
        let p = prog(vec![
            IrStmt::DeclareArray {
                var: "xs".to_string(),
                sigil: None,
                elements: vec![],
            },
            assign(
                "n",
                IrExpr::Arith(
                    Box::new(ArithAst::Assign {
                        var: "n".to_string(),
                        op: "=".to_string(),
                        rhs: Box::new(ArithAst::Num(1)),
                    }),
                    None,
                ),
            ),
            assign("n", set_array("n", 1)),
        ]);
        let names = list_only_names(&p);
        assert!(names.contains("xs"), "declare -a is a list write");
        assert!(!names.contains("n"), "an arith store is a scalar write");
    }

    #[test]
    fn subs_are_walked() {
        let p = IrProgram {
            subs: vec![crate::ir::IrSub {
                name: "f".to_string(),
                params: vec![],
                param_defaults: vec![],
                body: vec![assign("z", IrExpr::Int(0))],
            }],
            ..prog(vec![assign("z", set_array("z", 1))])
        };
        let names = list_only_names(&p);
        assert!(!names.contains("z"), "a scalar write in a sub vetoes z");
    }
}
