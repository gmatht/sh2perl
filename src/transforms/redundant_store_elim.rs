//! redundant-store-elim — drop an assignment whose value is overwritten
//! by a LATER store to the same scalar variable before anything can read
//! it (`x=A; …; x=B` with no read of x in between). The complement of
//! dead-store-elim (which needs ZERO reads anywhere) — here the var IS
//! read later, but an intermediate store is dead.
//!
//! ## Need
//! Real and generated code reassigns a scalar (`x="$a"; …; x="$b"`); each
//! write emits a store. Only the last write before a read matters.
//!
//! ## Scope — the sound rule
//! A scalar store `x=A` at index `i` is dropped iff ALL of:
//!   - `A` is PURE — no `Capture`, `Arrow`, `Call`, `MethodCall` (an
//!     impure store's side effect must not be skipped),
//!   - there is a LATER scalar store to the same `x` in the same block —
//!     an `Assign`, or a `for x in …` whose loop variable is `x` (the loop
//!     BINDS x at entry; its iteration list is evaluated first, so a read
//!     of x there still blocks the drop),
//!   - NO read of `x` and NO "indirect observer" (a function `Call`,
//!     `Capture`, `Subshell`, `Background`, `Exec`, `WriteFile`,
//!     `setVar`) occurs strictly between `i` and that later store.
//! Dropping the earlier store is then unconditionally safe: its value is
//! replaced before any possible observation, whether `x` is a local or a
//! shared-store global (the later store is what any caller observes).
//! The LAST store in a block is never dropped (it is the surviving
//! value). Trailing-stores-before-end-of-function are likewise kept — a
//! later store is REQUIRED.
//!
//! ## Placement
//! Bundle for run_core_worker.sh (register + manifest). Registered in
//! `transforms.rs` (SH2_TRANSFORMS gated). Prereq: function-purity
//! (the pure-expression gate; a local conservative fallback is used here).

use crate::ir::{
    is_mem_seam_call, mem_seam_matches, scan_mem_seam, str_arg_at, ArithAst, IrExpr, IrStmt,
    MemSeamScan,
};

/// Apply the transform. Returns whether anything changed.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let seam = scan_mem_seam(stmts);
    let mut c = false;
    // top-level list
    c |= drop_redundant(stmts, &seam);
    // function bodies (recurse)
    let mut i = 0;
    while i < stmts.len() {
        if let IrStmt::Function { name: _, body, .. } = &mut stmts[i] {
            c |= drop_redundant(body, &seam);
        }
        i += 1;
    }
    c
}

fn drop_redundant(stmts: &mut Vec<IrStmt>, addr: &MemSeamScan) -> bool {
    let n = stmts.len();
    let mut remove = vec![false; n];
    for i in 0..n {
        let var = match scalar_pure_assign(&stmts[i]) {
            Some(v) => v,
            None => continue,
        };
        // scan forward: any read/observer stops it; a later scalar store
        // to the same var makes store-i dead
        let mut j = i + 1;
        while j < n {
            // `for x in LIST`: the loop binds x before its body runs, so a
            // preceding pure store is dead — unless LIST reads x (bash
            // evaluates the iterable first).
            if let IrStmt::For { var: lv, iter, .. } = &stmts[j] {
                if lv == &var {
                    if expr_reads(iter, &var, addr) {
                        break;
                    }
                    remove[i] = true;
                    break;
                }
            }
            if stmt_reads(&stmts[j], &var, addr) || indirect_observer(&stmts[j]) {
                break;
            }
            if scalar_assign_to(&stmts[j], &var) {
                remove[i] = true;
                break;
            }
            j += 1;
        }
    }
    let changed = remove.iter().any(|&r| r);
    *stmts = stmts
        .drain(..)
        .enumerate()
        .filter_map(|(i, s)| if remove[i] { None } else { Some(s) })
        .collect();
    changed
}

/// A single scalar-target Assign whose value is pure; returns the var.
fn scalar_pure_assign(st: &IrStmt) -> Option<String> {
    match st {
        IrStmt::Assign { targets, expr, .. } if targets.len() == 1 && targets[0].indices.is_empty() => {
            if expr_pure(expr) {
                Some(targets[0].var.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// A scalar Assign to the given var (purity not required — a later
/// impure store still overwrites the value; we drop the EARLIER pure one).
fn scalar_assign_to(st: &IrStmt, var: &str) -> bool {
    match st {
        IrStmt::Assign { targets, .. } => {
            targets.len() == 1 && targets[0].indices.is_empty() && targets[0].var == var
        }
        _ => false,
    }
}

fn expr_pure(e: &IrExpr) -> bool {
    match e {
        IrExpr::Int(_) | IrExpr::Var(_, _) | IrExpr::Str(_, _) | IrExpr::Range { .. } | IrExpr::Bool(_) => true,
        IrExpr::BinOp { lhs, rhs, .. } => expr_pure(lhs) && expr_pure(rhs),
        IrExpr::Arith(_, _) => true,
        IrExpr::Interpolate(parts) => parts.iter().all(|p| match p {
            crate::ir::InterpPart::Lit(_) => true,
            crate::ir::InterpPart::Expr(x) => expr_pure(x),
        }),
        _ => false, // Call / Capture / Arrow / MethodCall / array — refuse
    }
}

fn stmt_reads(st: &IrStmt, var: &str, addr: &MemSeamScan) -> bool {
    match st {
        IrStmt::Assign { expr, .. } => expr_reads(expr, var, addr),
        IrStmt::Output { value, .. } => expr_reads(value, var, addr),
        IrStmt::WriteFile { path, content, .. } => {
            expr_reads(path, var, addr) || expr_reads(content, var, addr)
        }
        IrStmt::Declare { init, .. } => init
            .as_ref()
            .map(|i| expr_reads(i, var, addr))
            .unwrap_or(false),
        IrStmt::DeclareArray { elements, .. } => elements.iter().any(|e| expr_reads(e, var, addr)),
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            expr_reads(cond, var, addr)
                || then.iter().any(|s| stmt_reads(s, var, addr))
                || elsifs.iter().any(|(c, b)| {
                    expr_reads(c, var, addr) || b.iter().any(|s| stmt_reads(s, var, addr))
                })
                || else_.iter().any(|s| stmt_reads(s, var, addr))
        }
        IrStmt::While { cond, body } | IrStmt::For { iter: cond, body, .. } => {
            expr_reads(cond, var, addr) || body.iter().any(|s| stmt_reads(s, var, addr))
        }
        IrStmt::DoWhile { body, cond, .. } => {
            body.iter().any(|s| stmt_reads(s, var, addr)) || expr_reads(cond, var, addr)
        }
        IrStmt::Exec { cmd, args, redirects, env, .. } => {
            expr_reads(cmd, var, addr)
                || args.iter().any(|a| expr_reads(a, var, addr))
                || redirects.iter().any(|r| expr_reads(r, var, addr))
                || env.iter().any(|(_, e)| expr_reads(e, var, addr))
        }
        IrStmt::Pipeline { stages, .. } => stages
            .iter()
            .any(|s| s.iter().any(|st| stmt_reads(st, var, addr))),
        IrStmt::Return(e) => e.as_ref().map(|e| expr_reads(e, var, addr)).unwrap_or(false),
        IrStmt::Exit(e) => e.as_ref().map(|e| expr_reads(e, var, addr)).unwrap_or(false),
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => expr_reads(expr, var, addr),
        IrStmt::SetChildError(e) => expr_reads(e, var, addr),
        IrStmt::Case { discriminant, clauses, .. } => {
            expr_reads(discriminant, var, addr)
                || clauses
                    .iter()
                    .any(|c| c.body.iter().any(|s| stmt_reads(s, var, addr)))
        }
        IrStmt::Redirect { inner, redirects, .. } => {
            inner.iter().any(|s| stmt_reads(s, var, addr))
                || redirects.iter().any(|r| expr_reads(&r.target, var, addr))
        }
        IrStmt::Function { body, .. } => {
            body.iter().any(|s| stmt_reads(s, var, addr))
        }
        IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
            b.iter().any(|s| stmt_reads(s, var, addr))
        }
        IrStmt::Expr(e) => expr_reads(e, var, addr),
        _ => false,
    }
}

fn expr_reads(e: &IrExpr, var: &str, addr: &MemSeamScan) -> bool {
    match e {
        IrExpr::Var(v, _) | IrExpr::Ident(v) => v == var,
        IrExpr::Index { var: v, key, .. } => v == var || expr_reads(key, var, addr),
        IrExpr::BinOp { lhs, rhs, .. } => expr_reads(lhs, var, addr) || expr_reads(rhs, var, addr),
        IrExpr::Arith(a, _) => arith_reads(a, var),
        IrExpr::Call { func, args, .. } => {
            call_reads_var(func, args, var, addr)
                || assign_rmw_reads(func, args, var)
                || args.iter().any(|a| expr_reads(a, var, addr))
        }
        IrExpr::MethodCall { obj, args, .. } => {
            expr_reads(obj, var, addr) || args.iter().any(|a| expr_reads(a, var, addr))
        }
        IrExpr::Ternary { cond, then, else_, .. } => {
            expr_reads(cond, var, addr)
                || expr_reads(then, var, addr)
                || expr_reads(else_, var, addr)
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            expr_reads(expr, var, addr) || expr_reads(default, var, addr)
        }
        IrExpr::Interpolate(parts) => parts.iter().any(|p| match p {
            crate::ir::InterpPart::Expr(x) => expr_reads(x, var, addr),
            _ => false,
        }),
        IrExpr::Capture { expr, .. } => expr_reads(expr, var, addr),
        IrExpr::Arrow(body) => body.iter().any(|s| stmt_reads(s, var, addr)),
        IrExpr::Array(elems) => elems.iter().any(|e| expr_reads(e, var, addr)),
        IrExpr::Object(fields) => fields.iter().any(|(_, e)| expr_reads(e, var, addr)),
        // A read BURIED in a transform-declared (Ext) node's field is a
        // read — the same arm dead_store_elim's census carries (its
        // ext_node_read_keeps_store). Without it here,
        // str-chop-cursor's `off = "0"` init looked like a store
        // overwritten by the later `off = FieldStrip(…)` with nothing
        // in between (the FieldGrab/FieldStrip nodes read `off` as
        // their offset field) and was dropped — a re-entered converted
        // function then started from the previous run's cursor.
        IrExpr::Ext(n) => crate::shir_nodes::ExtExpr::children(&**n)
            .into_iter()
            .any(|c| expr_reads(c, var, addr)),
        _ => false,
    }
}

fn arith_reads(a: &ArithAst, var: &str) -> bool {
    match a {
        ArithAst::Var(v) | ArithAst::Ident(v) => v == var,
        ArithAst::Index { var: v, key, .. } => v == var || arith_reads(key, var),
        ArithAst::Bin { lhs, rhs, .. } => arith_reads(lhs, var) || arith_reads(rhs, var),
        ArithAst::Un { arg, .. } => arith_reads(arg, var),
        ArithAst::Cond { test, then, else_, .. } => {
            arith_reads(test, var) || arith_reads(then, var) || arith_reads(else_, var)
        }
        ArithAst::Assign { var: v, op, rhs } => {
            arith_reads(rhs, var) || (op != "=" && v == var)
        }
        ArithAst::IncDec { var: v, .. } => v == var,
        ArithAst::Cast { arg, .. } => arith_reads(arg, var),
        _ => false,
    }
}

/// `assign(V, OP, …)` with a compound `OP` is a read-modify-write of `V`
/// (bash's scalar `+=` string-appends, the arithmetic ops combine with the
/// current value). Without counting it as a read, `n=1; n+=2` looked like
/// two plain stores with nothing in between, so this pass dropped the base
/// write (zig-20261021-param-lowering-gaps §3).
fn assign_rmw_reads(func: &str, args: &[IrExpr], var: &str) -> bool {
    if func != "assign" {
        return false;
    }
    match (args.first(), args.get(1)) {
        (Some(IrExpr::Str(v, _)), Some(IrExpr::Str(op, _))) => v == var && op != "=",
        _ => false,
    }
}

/// Runtime-call variable access: `getVar`/`arrayIndex` read their name
/// arg, `param` reads its second arg, and the string-eval calls
/// (`arith`/`test`/`caseMatch`) may reference vars by name inside their
/// string payloads.
fn call_reads_var(func: &str, args: &[IrExpr], var: &str, addr: &MemSeamScan) -> bool {
    if matches!(func, "getVar" | "arrayIndex") {
        if let Some(IrExpr::Str(n, _)) = args.first() {
            return n == var;
        }
    }
    // The address/memory seam resolves its first argument through the
    // store at runtime. A LITERAL name observes only its own target (and
    // the base of a nested handle); a non-literal handle can alias only
    // variables whose address has been taken. A dynamic `addrOf` target
    // marks every variable as taken.
    if is_mem_seam_call(func) {
        return match str_arg_at(args, 0) {
            Some(n) => mem_seam_matches(n, var),
            None => addr.is_addr_taken(var),
        };
    }
    if func == "param" {
        if let Some(IrExpr::Str(n, _)) = args.get(1) {
            let clean = n.trim_start_matches(['!', '#']);
            let base = clean.split(['[', '*']).next().unwrap_or(clean).trim();
            return base == var;
        }
    }
    if matches!(func, "arith" | "test" | "caseMatch" | "let" | "arithEval" | "cstyleFor") {
        return args.iter().any(|a| match a {
            IrExpr::Str(s, _) => str_maybe_reads(s, var),
            _ => false,
        });
    }
    // `(( x > 1 ))` is an EXEC of the `let` builtin: the arithmetic text lives
    // in the arg-list Array, not in a `Var` node. Without this scan the store
    // that feeds the condition looked redundant (`x=3; if (( x > 1 )); … ;
    // x=9` dropped the FIRST store, so the condition compared an undef and
    // took the else branch while bash took the then branch). Over-marking only
    // shrinks the elimination set.
    if matches!(func, "exec" | "builtin") {
        return args.iter().any(|a| match a {
            IrExpr::Str(s, _) => str_maybe_reads(s, var),
            IrExpr::Array(items) => items.iter().any(|it| match it {
                IrExpr::Str(s, _) => str_maybe_reads(s, var),
                _ => false,
            }),
            _ => false,
        });
    }
    false
}

/// Does the string reference `var` as a standalone token?
fn str_maybe_reads(s: &str, var: &str) -> bool {
    if var.is_empty() {
        return false;
    }
    let mut rest = s;
    while let Some(pos) = rest.find(var) {
        let before = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .map(|c| c.is_alphanumeric())
                .unwrap_or(false);
        let after = pos + var.len() >= rest.len()
            || !rest[pos + var.len()..]
                .chars()
                .next()
                .map(|c| c.is_alphanumeric())
                .unwrap_or(false);
        if before && after {
            return true;
        }
        rest = &rest[pos + var.len()..];
    }
    false
}

/// A statement that could read `x` indirectly (a call/capture/subshell/
/// exec/write) — conservatively stops the drop-scan.
fn indirect_observer(st: &IrStmt) -> bool {
    match st {
        // Memory seam calls are judged per variable in `stmt_reads`:
        // a literal name observes its target, and a non-literal handle
        // observes only address-taken variables.
        IrStmt::Expr(IrExpr::Call { func, .. }) if is_mem_seam_call(func) => false,
        IrStmt::Exec { .. }
        | IrStmt::Subshell(_)
        | IrStmt::Background(_)
        | IrStmt::WriteFile { .. }
        | IrStmt::Expr(
            IrExpr::Call { .. }
                | IrExpr::Capture { .. }
                | IrExpr::MethodCall { .. }
                | IrExpr::Arrow(_),
        )
        | IrStmt::Return(_)
        | IrStmt::Exit(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, StrStyle};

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

    fn str_lit(s: &str) -> IrExpr {
        IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
    }

    fn int_lit(n: i64) -> IrExpr {
        IrExpr::Int(n)
    }

    fn getvar(var: &str) -> IrExpr {
        IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![str_lit(var)],
        }
    }

    fn expr_stmt(e: IrExpr) -> IrStmt {
        IrStmt::Expr(e)
    }

    /// `x=A; y="v$x"; x=B` — the intermediate `y="v$x"` READS x via a
    /// getVar call inside an interpolation; the scan must stop there and
    /// keep the `x=A` store (its value is observed).
    #[test]
    fn keeps_store_read_via_getvar_in_assign_rhs() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            assign(
                "y",
                IrExpr::Interpolate(vec![
                    crate::ir::InterpPart::Lit("v".to_string()),
                    crate::ir::InterpPart::Expr(Box::new(getvar("x"))),
                ]),
            ),
            assign("x", int_lit(6)),
        ];
        // the first store must survive: y observes x=5
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[0], assign("x", int_lit(5)));
        assert_eq!(stmts.len(), 3);
    }

    /// A read inside a transform-declared (Ext) node's field keeps the
    /// store: str-chop-cursor emits `cur = "0"` (the cursor init), then
    /// FieldGrab/FieldStrip nodes that read `cur` as their offset field,
    /// then later `cur = FieldStrip(…)` stores. With no `IrExpr::Ext`
    /// arm in `expr_reads`, the field reads were invisible and the init
    /// was judged redundant and dropped.
    #[test]
    fn keeps_store_read_via_ext_node_field() {
        use crate::shir_nodes::{FieldGrab, FieldStrip};
        let grab = IrExpr::Ext(Box::new(FieldGrab {
            text: str_lit("s"),
            off: IrExpr::Var("cur".to_string(), None),
            delim: "|".to_string(),
        }));
        let strip = IrExpr::Ext(Box::new(FieldStrip {
            text: str_lit("s"),
            off: IrExpr::Var("cur".to_string(), None),
            delim: "|".to_string(),
        }));
        let mut stmts = vec![
            assign("cur", str_lit("0")),
            assign("x", grab),
            assign("cur", strip),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts.len(), 3, "the init store must survive");
        assert_eq!(stmts[0], assign("cur", str_lit("0")));
    }

    /// `x=A; x=B` with NO read between — the intermediate store drops.
    #[test]
    fn drops_store_with_no_read_between() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            assign("x", int_lit(6)),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts.len(), 1);
        if let IrStmt::Assign { expr, .. } = &stmts[0] {
            assert_eq!(expr, &int_lit(6));
        } else {
            panic!("expected Assign");
        }
    }

    /// `x=A; echo $y` where the echo reads x via getVar inside an exec
    /// arg — the store must survive.
    #[test]
    fn keeps_store_read_via_exec_arg() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            expr_stmt(IrExpr::Call {
                func: "exec".to_string(),
                args: vec![
                    str_lit("echo"),
                    IrExpr::Array(vec![IrExpr::Interpolate(vec![
                        crate::ir::InterpPart::Lit("v".to_string()),
                        crate::ir::InterpPart::Expr(Box::new(getvar("x"))),
                    ])]),
                ],
            }),
            assign("x", int_lit(6)),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[0], assign("x", int_lit(5)));
    }

    /// `x=A; if cond; then echo $x; fi; x=B` — the conditional read of x
    /// must stop the scan.
    #[test]
    fn keeps_store_read_inside_if() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            IrStmt::If {
                cond: getvar("c"),
                then: vec![expr_stmt(getvar("x"))],
                elsifs: vec![],
                else_: vec![],
            },
            assign("x", int_lit(6)),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[0], assign("x", int_lit(5)));
    }

    /// `x=A; y=$((x+1)); x=B` — the RHS reads x via native arith.
    #[test]
    fn keeps_store_read_via_arith() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            assign(
                "y",
                IrExpr::Arith(Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("x".to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                }), None),
            ),
            assign("x", int_lit(6)),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[0], assign("x", int_lit(5)));
    }

    /// `n=1; n+=2` — a compound assignment is a READ-MODIFY-WRITE: the
    /// base store feeds it, so it must NOT be treated as an overwritten
    /// dead store. Before the RMW read was counted, this dropped `n=1`
    /// and every backend computed from an unset variable
    /// (zig-20261021-param-lowering-gaps §3).
    #[test]
    fn keeps_base_store_for_compound_assignment() {
        let plus_assign = |var: &str, rhs: &str| IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: IrExpr::Call {
                func: "assign".to_string(),
                args: vec![str_lit(var), str_lit("+="), str_lit(rhs)],
            },
            asm: None,
        };
        let mut stmts = vec![assign("n", str_lit("1")), plus_assign("n", "2")];
        assert!(!transform(&mut stmts), "the base write must survive");
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0], assign("n", str_lit("1")));

        // Control: a plain `=` overwrite still makes the earlier store dead.
        let mut plain = vec![assign("n", str_lit("1")), assign("n", str_lit("2"))];
        assert!(transform(&mut plain));
        assert_eq!(plain.len(), 1);
    }

    /// `i=0; for i in 1 2` — the loop BINDS i at entry, so the store is
    /// redundant (the Python renderer's dead `i = 0` before `for i in …`).
    #[test]
    fn drops_store_overwritten_by_for_var() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::For {
                var: "i".to_string(),
                iter: IrExpr::Array(vec![int_lit(1), int_lit(2)]),
                body: vec![],
            },
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts.len(), 1);
        assert!(matches!(stmts[0], IrStmt::For { .. }));
    }

    /// `i=0; for i in $i` — the iterable is evaluated FIRST and reads i, so
    /// the store must survive.
    #[test]
    fn keeps_store_read_by_for_iterable() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::For {
                var: "i".to_string(),
                iter: getvar("i"),
                body: vec![],
            },
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts.len(), 2);
    }

    #[test]
    fn addr_of_and_mem_ops_block_drop() {
        let mut stmts = vec![
            assign("x", int_lit(1)),
            assign(
                "p",
                IrExpr::Call {
                    func: "addrOf".to_string(),
                    args: vec![str_lit("x")],
                },
            ),
            assign(
                "y",
                IrExpr::Call {
                    func: "memLoad".to_string(),
                    args: vec![getvar("p")],
                },
            ),
            assign("x", int_lit(2)),
        ];
        assert!(!transform(&mut stmts), "addrOf/memLoad must block the drop");
        assert_eq!(stmts.len(), 4);
        assert_eq!(stmts[0], assign("x", int_lit(1)));
    }

    const MEM_OPS: &[&str] = &[
        "addrOf", "memLoad", "memStore", "memAdvance", "memFree", "memTest", "arrayStore",
    ];

    fn call(func: &str, args: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args,
        }
    }

    #[test]
    fn literal_mem_seam_call_only_observes_its_named_target() {
        for func in MEM_OPS {
            // Non-matching literal: does not observe x.
            let mut stmts = vec![
                assign("x", int_lit(1)),
                assign("y", call(func, vec![str_lit("q")])),
                assign("x", int_lit(2)),
            ];
            assert!(
                transform(&mut stmts),
                "{func}(\"q\") must not block dropping x=1"
            );
            assert_eq!(stmts.len(), 2);
            assert!(matches!(&stmts[0], IrStmt::Assign { targets, .. } if targets[0].var == "y"));
            assert_eq!(stmts[1], assign("x", int_lit(2)));

            // Matching literal observes x.
            let mut stmts = vec![
                assign("x", int_lit(1)),
                assign("y", call(func, vec![str_lit("x")])),
                assign("x", int_lit(2)),
            ];
            assert!(!transform(&mut stmts), "{func}(\"x\") must block dropping x=1");
            assert_eq!(stmts.len(), 3);

            // Nested handle observes its base variable.
            let mut stmts = vec![
                assign("x", int_lit(1)),
                assign("y", call(func, vec![str_lit("x.tail")])),
                assign("x", int_lit(2)),
            ];
            assert!(
                !transform(&mut stmts),
                "{func}(\"x.tail\") must block dropping x=1 via its base name"
            );
            assert_eq!(stmts.len(), 3);
        }
    }

    #[test]
    fn handle_mem_call_observes_only_address_taken_vars() {
        // No address-taken variable: the handle cannot alias x.
        for func in [
            "memLoad", "memStore", "memAdvance", "memFree", "memTest", "arrayStore",
        ] {
            let mut stmts = vec![
                assign("x", int_lit(1)),
                assign("y", call(func, vec![getvar("p")])),
                assign("x", int_lit(2)),
            ];
            assert!(
                transform(&mut stmts),
                "{func}(handle) must not block dropping non-address-taken x"
            );
            assert_eq!(stmts.len(), 2);
            assert!(matches!(&stmts[0], IrStmt::Assign { targets, .. } if targets[0].var == "y"));
            assert_eq!(stmts[1], assign("x", int_lit(2)));
        }

        // q is address-taken, x is not: a handle may observe q, not x.
        let mut stmts = vec![
            assign("x", int_lit(1)),
            assign("p", call("addrOf", vec![str_lit("q")])),
            assign("y", call("memLoad", vec![getvar("p")])),
            assign("x", int_lit(2)),
        ];
        assert!(
            transform(&mut stmts),
            "handle aliasing q must not block dropping x=1"
        );
        assert_eq!(stmts.len(), 3);
        assert_eq!(stmts[2], assign("x", int_lit(2)));

        // x is address-taken: the handle may observe x, so x=1 stays.
        for func in [
            "memLoad", "memStore", "memAdvance", "memFree", "memTest", "arrayStore",
        ] {
            let mut stmts = vec![
                assign("x", int_lit(1)),
                assign("p", call("addrOf", vec![str_lit("x")])),
                assign("y", call(func, vec![getvar("p")])),
                assign("x", int_lit(2)),
            ];
            assert!(
                !transform(&mut stmts),
                "{func}(handle) must block dropping address-taken x"
            );
            assert_eq!(stmts.len(), 4);
        }
    }

    #[test]
    fn address_taken_anywhere_protects_var_from_later_handle() {
        // `addrOf("x")` appears after the memory read, but the scanner
        // sees the whole program, so x is still treated as address-taken.
        let mut stmts = vec![
            assign("x", int_lit(1)),
            assign("y", call("memLoad", vec![getvar("p")])),
            assign("x", int_lit(2)),
            assign("p", call("addrOf", vec![str_lit("x")])),
        ];
        assert!(!transform(&mut stmts), "x is address-taken later in the list");
        assert_eq!(stmts.len(), 4);
    }

    #[test]
    fn dynamic_addr_of_keeps_all_variables_protected() {
        let mut stmts = vec![
            assign("x", int_lit(1)),
            assign("p", call("addrOf", vec![getvar("h")])),
            assign("y", call("memLoad", vec![getvar("p")])),
            assign("x", int_lit(2)),
        ];
        assert!(
            !transform(&mut stmts),
            "dynamic addrOf makes every variable address-taken"
        );
        assert_eq!(stmts.len(), 4);
    }

    #[test]
    fn bare_mem_call_only_blocks_its_observed_targets() {
        for func in MEM_OPS {
            let mut stmts = vec![
                assign("x", int_lit(1)),
                expr_stmt(call(func, vec![str_lit("q")])),
                assign("x", int_lit(2)),
            ];
            assert!(
                transform(&mut stmts),
                "bare {func}(\"q\") must not block dropping x=1"
            );
            assert_eq!(stmts.len(), 2);
            assert_eq!(stmts[0], expr_stmt(call(func, vec![str_lit("q")])));
            assert_eq!(stmts[1], assign("x", int_lit(2)));

            let mut stmts = vec![
                assign("x", int_lit(1)),
                expr_stmt(call(func, vec![str_lit("x")])),
                assign("x", int_lit(2)),
            ];
            assert!(
                !transform(&mut stmts),
                "bare {func}(\"x\") must block dropping x=1"
            );
            assert_eq!(stmts.len(), 3);
        }

        // A bare non-literal handle follows the same address-taken rule.
        let mut stmts = vec![
            assign("x", int_lit(1)),
            expr_stmt(call("memLoad", vec![getvar("p")])),
            assign("x", int_lit(2)),
        ];
        assert!(transform(&mut stmts), "unrelated handle does not observe x");
        assert_eq!(stmts.len(), 2);
    }
}
