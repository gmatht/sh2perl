//! dead-fn-elim — remove shell functions that are never referenced.
//!
//! A `Function` definition is a no-op in bash unless it is called. Every
//! backend still renders the definition (and its body) as emitted code, so
//! an uncalled function is pure dead weight: it bloats the output and can
//! trip a renderer's unhandled-arm on a body shape that never runs.
//!
//! This is a GENERIC transform — backend-agnostic (all renderers consume
//! the same shIR), and safe: removing a function whose name never appears
//! anywhere in the program cannot change behavior.
//!
//! ## Safety / refusal
//! A function is removed ONLY when its name does not occur as a string
//! literal anywhere in the IR outside its own definition. That means no
//! `exec`/`fnCall` targets it by name, and no variable/trap/eval/`$@`
//! code path can produce its name at runtime (a name can only reach those
//! via a literal string in the program — e.g. `cmd="foo"; $cmd`).
//! Anything else — a name appearing in any string literal, however
//! indirect — keeps the function (refuse > guess).
//!
//! ## Placement
//! Registered in `transforms.rs` (SH2_TRANSFORMS gated), so it runs in
//! `ast_to_ir` for every backend.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{InterpPart, IrExpr, IrStmt};
use std::collections::HashSet;

/// Apply the transform. Returns whether anything changed.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    // `KEEP_VARIABLES` (env) — debug/introspection escape hatch: when set,
    // keep every defined function (and so every shell variable it could
    // reference), even the never-called ones. Mirrors the `SH2_ASSUME_*`
    // env-flag convention; used e.g. when a program introspects its own
    // definitions (`declare -f`/`typeset -f`/`type name`).
    if std::env::var("KEEP_VARIABLES")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        return false;
    }

    // Pass 1: collect every defined function name.
    let mut defined: HashSet<String> = HashSet::new();
    collect_function_names(stmts, &mut defined);
    if defined.is_empty() {
        return false;
    }

    // Pass 2: collect every string literal in the program (excluding the
    // function names themselves — a def name is a String field, not a Str
    // literal, and must not count as a self-reference).
    let mut strs: HashSet<String> = HashSet::new();
    collect_str_literals(stmts, &mut strs);

    // Pass 3: retain a function iff its name occurs somewhere as a literal
    // (i.e. it is referenced by name — directly or via any string path).
    // Collect the dead names first (can't mutate while borrowing).
    let dead: Vec<String> = defined
        .iter()
        .filter(|n| !strs.contains(*n))
        .cloned()
        .collect();
    if dead.is_empty() {
        return false;
    }
    // Pass 4: remove the dead function definitions (and prune the same
    // names out of nested scopes / subshells / named blocks). The dead
    // names are already collected into `dead`, so membership is tested on
    // that slice directly (a `HashSet<&str>` copy is not needed).
    let before = stmts.len();
    stmts.retain(|st| !is_dead_function(st, &dead));
    let changed = stmts.len() != before;
    prune(stmts, &dead);
    changed
}

/// Is `st` a `Function` definition whose name is in `dead`?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_dead_function(st, dead@),
))]
fn is_dead_function(st: &IrStmt, dead: &[String]) -> bool {
    let IrStmt::Function { name, .. } = st else {
        return false;
    };
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= dead@.len(),
        crate::spec_is_function(st),
        crate::spec_name_of(st) == name@,
        forall|j: int| 0 <= j < i ==> dead@[j]@ != name@,
        decreases dead@.len() - i,
    ))]
    while i < dead.len() {
        if dead[i].as_str() == name.as_str() {
            #[cfg(verus_only)]
            proof! {
                assert(dead@[i as int]@ == name@);
                assert(crate::spec_is_function(st));
                assert(crate::spec_name_of(st) == name@);
                crate::lemma_dead_has_from(dead@, name@, 0, i as int);
                assert(crate::spec_is_dead_function(st, dead@));
            }
            return true;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == dead@.len());
        assert forall|j: int| 0 <= j < dead@.len() implies dead@[j]@ != name@ by {
            assert(0 <= j < dead@.len());
        };
        assert(crate::spec_is_function(st));
        assert(crate::spec_name_of(st) == name@);
        crate::lemma_dead_has_none(dead@, name@, 0);
        assert(!crate::spec_is_dead_function(st, dead@));
    }
    false
}

/// Collect the names of all defined functions (recursively — functions may
/// be defined inside bodies).
fn collect_function_names(stmts: &[IrStmt], out: &mut HashSet<String>) {
    for st in stmts {
        match st {
            IrStmt::Function { name, body, named_blocks, .. } => {
                out.insert(name.clone());
                collect_function_names(body, out);
                for (_, nb) in named_blocks {
                    collect_function_names(nb, out);
                }
            }
            _ => {
                for b in stmts_bodies(st) {
                    collect_function_names(b, out);
                }
            }
        }
    }
}

/// Collect every `IrExpr::Str` literal value reachable from `stmts`.
fn collect_str_literals(stmts: &[IrStmt], out: &mut HashSet<String>) {
    for st in stmts {
        match st {
            IrStmt::Function { body, named_blocks, .. } => {
                collect_str_literals(body, out);
                for (_, nb) in named_blocks {
                    collect_str_literals(nb, out);
                }
            }
            _ => {
                for b in stmts_bodies(st) {
                    collect_str_literals(b, out);
                }
                collect_stmt_strs(st, out);
            }
        }
    }
}

/// Recursively remove dead function definitions from nested scopes too
/// (so a dead nested function doesn't survive a recursion we'd otherwise
/// skip in pass 4, which only prunes the top level).
fn prune(stmts: &mut Vec<IrStmt>, dead: &[String]) {
    for st in stmts.iter_mut() {
        match st {
            IrStmt::Function { body, named_blocks, .. } => {
                body.retain(|s| !is_dead_function(s, dead));
                for (_, nb) in named_blocks.iter_mut() {
                    nb.retain(|s| !is_dead_function(s, dead));
                }
                prune(body, dead);
                for (_, nb) in named_blocks.iter_mut() {
                    prune(nb, dead);
                }
            }
            _ => {
                for b in stmts_bodies_mut(st) {
                    b.retain(|s| !is_dead_function(s, dead));
                    prune(b, dead);
                }
            }
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r@.len() == crate::spec_stmts_bodies(*st).len(),
        forall|j: int| 0 <= j < r@.len() ==> r@[j]@ == crate::spec_stmts_bodies(*st)[j],
))]
fn stmts_bodies(st: &IrStmt) -> Vec<&Vec<IrStmt>> {
    let mut v = Vec::new();
    match st {
        IrStmt::If { then, elsifs, else_, .. } => {
            v.push(then);
            let mut k = 0;
            #[cfg_attr(verus_only, verus_spec(invariant
                0 <= k <= elsifs@.len(),
                v@.len() == 1 + k,
                v@[0]@ == then@,
                forall|j: int| 0 <= j < k ==> v@[j + 1]@ == crate::spec_elsif_body(elsifs@[j]),
                decreases elsifs@.len() - k,
            ))]
            while k < elsifs.len() {
                #[cfg(verus_only)]
                proof! {
                    assert(v@.len() == 1 + k);
                    assert(elsifs@[k as int].1@ == crate::spec_elsif_body(elsifs@[k as int]));
                }
                v.push(&elsifs[k].1);
                k += 1;
            }
            v.push(else_);
            #[cfg(verus_only)]
            proof! {
                let rest = v@.subrange(1, v@.len() as int - 1);
                assert(rest.len() == elsifs@.len());
                assert forall|j: int| 0 <= j < rest.len()
                    implies rest[j]@ == crate::spec_elsif_body(elsifs@[j]) by {
                    assert(rest[j] == v@[j + 1]);
                    assert(v@[j + 1]@ == crate::spec_elsif_body(elsifs@[j]));
                };
                crate::lemma_elsif_bodies_prefix(elsifs@, rest);
                assert(crate::spec_stmts_bodies(*st)
                    == seq![then@].add(crate::spec_elsif_bodies(elsifs@)).push(else_@));
                assert(v@.len() == 1 + elsifs@.len() + 1);
                assert(v@[0]@ == then@);
                assert(v@[v@.len() as int - 1]@ == else_@);
                assert forall|j: int| 0 <= j < v@.len()
                    implies v@[j]@ == crate::spec_stmts_bodies(*st)[j] by {
                    if j == 0 {
                    } else if j == v@.len() as int - 1 {
                        assert(crate::spec_stmts_bodies(*st)[j] == else_@);
                    } else {
                        assert(v@[j] == rest[j - 1]);
                        assert(crate::spec_stmts_bodies(*st)[j]
                            == crate::spec_elsif_bodies(elsifs@)[j - 1]);
                    }
                };
            }
        }
        IrStmt::For { body, .. } | IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. } => {
            v.push(body)
        }
        IrStmt::ForInit { init, step, body, .. } => {
            v.push(init);
            v.push(step);
            v.push(body);
        }
        IrStmt::ForInit { init, cond: _, step, body } => {
            // the c-style-for lowering's rich node — walk init/step as
            // statements and the body; cond is an expr
            v.push(init);
            v.push(step);
            v.push(body);
        }
        IrStmt::Case { clauses, .. } => {
            let mut k = 0;
            #[cfg_attr(verus_only, verus_spec(invariant
                0 <= k <= clauses@.len(),
                v@.len() == k,
                forall|j: int| 0 <= j < k ==> v@[j]@ == crate::spec_case_body(clauses@[j]),
                decreases clauses@.len() - k,
            ))]
            while k < clauses.len() {
                v.push(&clauses[k].body);
                k += 1;
            }
            #[cfg(verus_only)]
            proof! {
                crate::lemma_case_bodies_prefix(clauses@, v@);
                assert(crate::spec_stmts_bodies(*st) == crate::spec_case_bodies(clauses@));
            }
        }
        IrStmt::Subshell(b) | IrStmt::Block(b) | IrStmt::Background(b) | IrStmt::Redirect { inner: b, .. } => {
            v.push(b);
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            v.push(body);
            let mut k = 0;
            #[cfg_attr(verus_only, verus_spec(invariant
                0 <= k <= excepts@.len(),
                v@.len() == 1 + k,
                v@[0]@ == body@,
                forall|j: int| 0 <= j < k ==> v@[j + 1]@ == crate::spec_except_body(excepts@[j]),
                decreases excepts@.len() - k,
            ))]
            while k < excepts.len() {
                v.push(&excepts[k].body);
                k += 1;
            }
            v.push(else_body);
            v.push(finally_body);
            #[cfg(verus_only)]
            proof! {
                let mid = v@.subrange(1, v@.len() as int - 2);
                assert(mid.len() == excepts@.len());
                assert forall|j: int| 0 <= j < mid.len()
                    implies mid[j]@ == crate::spec_except_body(excepts@[j]) by {
                    assert(mid[j] == v@[j + 1]);
                    assert(v@[j + 1]@ == crate::spec_except_body(excepts@[j]));
                };
                crate::lemma_except_bodies_prefix(excepts@, mid);
                assert(crate::spec_stmts_bodies(*st)
                    == seq![body@].add(crate::spec_except_bodies(excepts@)).push(else_body@).push(finally_body@));
                assert(v@.len() == 1 + excepts@.len() + 2);
                assert forall|j: int| 0 <= j < v@.len()
                    implies v@[j]@ == crate::spec_stmts_bodies(*st)[j] by {
                    if j == 0 {
                    } else if j == v@.len() as int - 2 {
                        assert(crate::spec_stmts_bodies(*st)[j] == else_body@);
                    } else if j == v@.len() as int - 1 {
                        assert(crate::spec_stmts_bodies(*st)[j] == finally_body@);
                    } else {
                        assert(v@[j] == mid[j - 1]);
                        assert(crate::spec_stmts_bodies(*st)[j]
                            == crate::spec_except_bodies(excepts@)[j - 1]);
                    }
                };
            }
        }
        _ => {}
    }
    v
}

fn stmts_bodies_mut(st: &mut IrStmt) -> Vec<&mut Vec<IrStmt>> {
    let mut v = Vec::new();
    match st {
        IrStmt::If { then, elsifs, else_, .. } => {
            v.push(then);
            for (_, b) in elsifs {
                v.push(b);
            }
            v.push(else_);
        }
        IrStmt::For { body, .. } | IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. } => {
            v.push(body)
        }
        IrStmt::Case { clauses, .. } => {
            for c in clauses {
                v.push(&mut c.body);
            }
        }
        IrStmt::Subshell(b) | IrStmt::Block(b) | IrStmt::Background(b) | IrStmt::Redirect { inner: b, .. } => {
            v.push(b);
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            v.push(body);
            for e in excepts {
                v.push(&mut e.body);
            }
            v.push(else_body);
            v.push(finally_body);
        }
        _ => {}
    }
    v
}

/// Collect string literals that appear directly in a statement's own
/// expressions (not its nested statement bodies — those are handled by the
/// caller's recursion).
fn collect_stmt_strs(st: &IrStmt, out: &mut HashSet<String>) {
    match st {
        IrStmt::Output { value, .. } => collect_expr_strs(value, out),
        IrStmt::Expr(e) => collect_expr_strs(e, out),
        IrStmt::Assign { expr, targets, .. } => {
            collect_expr_strs(expr, out);
            for t in targets {
                collect_str_from_str(&t.var, out);
            }
        }
        IrStmt::Declare { init, .. } => {
            if let Some(i) = init {
                collect_expr_strs(i, out);
            }
        }
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                collect_expr_strs(e, out);
            }
        }
        IrStmt::Return(Some(e)) | IrStmt::Exit(Some(e)) => collect_expr_strs(e, out),
        IrStmt::If { cond, .. } => collect_expr_strs(cond, out),
        IrStmt::For { iter, .. } => collect_expr_strs(iter, out),
        IrStmt::While { cond, .. } | IrStmt::DoWhile { cond, .. } => collect_expr_strs(cond, out),
        IrStmt::ForInit { cond, .. } => collect_expr_strs(cond, out),
        IrStmt::Case { discriminant, clauses } => {
            collect_expr_strs(discriminant, out);
            // Clause patterns are RAW TEXT: a `$(f)` pattern (a command
            // substitution of a shell function) hides its call, so `f`
            // looked unreferenced and was removed — the call then shelled
            // out to a child that cannot see it (the
            // parse-redirect-in-case-pattern mis-lowering). Harvest the
            // identifier runs so a pattern-referenced function is kept
            // (coarse on purpose: keeping a function is the safe side).
            for c in clauses {
                for p in &c.patterns {
                    for id in collect_identifiers(p) {
                        out.insert(id);
                    }
                }
            }
        }
        IrStmt::WriteFile { content, path, .. } => {
            collect_expr_strs(content, out);
            collect_expr_strs(path, out);
        }
        IrStmt::Exec { cmd, args, .. } => {
            collect_expr_strs(cmd, out);
            for a in args {
                collect_expr_strs(a, out);
            }
        }
        _ => {}
    }
}

fn collect_expr_strs(e: &IrExpr, out: &mut HashSet<String>) {
    match e {
        IrExpr::Str(s, _) => {
            out.insert(s.clone());
        }
        IrExpr::Index { var, key } => {
            collect_str_from_str(var, out);
            collect_expr_strs(key, out);
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            collect_expr_strs(lhs, out);
            collect_expr_strs(rhs, out);
        }
        IrExpr::Ternary { cond, then, else_ } => {
            collect_expr_strs(cond, out);
            collect_expr_strs(then, out);
            collect_expr_strs(else_, out);
        }
        IrExpr::DefinedOr { expr, default } => {
            collect_expr_strs(expr, out);
            collect_expr_strs(default, out);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    collect_expr_strs(x, out);
                }
            }
        }
        IrExpr::Capture { expr, .. } => collect_expr_strs(expr, out),
        IrExpr::Arrow(stmts) => {
            collect_stmt_list_strs(stmts, out);
        }
        IrExpr::Array(items) => {
            for i in items {
                collect_expr_strs(i, out);
            }
        }
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            collect_expr_strs(iter, out);
            collect_expr_strs(elem, out);
            if let Some(c) = cond {
                collect_expr_strs(c, out);
            }
        }
        IrExpr::Object(pairs) => {
            for (_, v) in pairs {
                collect_expr_strs(v, out);
            }
        }
        IrExpr::Call { args, .. } => {
            for a in args {
                collect_expr_strs(a, out);
            }
        }
        _ => {}
    }
}

fn collect_stmt_list_strs(stmts: &[IrStmt], out: &mut HashSet<String>) {
    for st in stmts {
        collect_stmt_strs(st, out);
        for b in stmts_bodies(st) {
            collect_stmt_list_strs(b, out);
        }
    }
}

fn collect_str_from_str(s: &str, out: &mut HashSet<String>) {
    out.insert(s.to_string());
}

/// Insert every identifier-like run (`[A-Za-z_][A-Za-z0-9_]*`) in a raw
/// `case` pattern string. A pattern such as `$(_docker_to_extglob "$x")`
/// carries the callee's name only as text; harvesting the runs makes a
/// function referenced SOLELY from a pattern count as referenced.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_views(r@) == crate::spec_identifiers(s@),
))]
fn collect_identifiers(s: &str) -> Vec<String> {
    let cs: Vec<char> = s.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= cs@.len(),
        cs@ == s@,
        crate::spec_views(out@).add(crate::spec_ident_go(s@, i as int, word@))
            == crate::spec_identifiers(s@),
        decreases cs@.len() - i,
    ))]
    while i < cs.len() {
        let c = cs[i];
        if c.is_ascii_alphabetic() || c == '_' {
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_ident_go(s@, i as int, word@)
                    == crate::spec_ident_go(s@, i as int + 1, word@.push(c)));
            }
            word.push(c);
        } else if !word.is_empty() && (c.is_ascii_alphanumeric() || c == '_') {
            #[cfg(verus_only)]
            proof! {
                assert(word@.len() > 0);
                assert(crate::spec_ident_go(s@, i as int, word@)
                    == crate::spec_ident_go(s@, i as int + 1, word@.push(c)));
            }
            word.push(c);
        } else {
            if !word.is_empty() {
                #[cfg(verus_only)]
                proof! {
                    assert(word@.len() > 0);
                    assert(crate::spec_ident_go(s@, i as int, word@)
                        == seq![word@].add(crate::spec_ident_go(s@, i as int + 1, Seq::empty())));
                }
                #[cfg(verus_only)]
                proof! {
                    crate::lemma_views_push(out@, word);
                }
                out.push(word);
                word = String::new();
                #[cfg(verus_only)]
                proof! {
                    assert(word@.len() == 0);
                }
            } else {
                #[cfg(verus_only)]
                proof! {
                    assert(word@.len() == 0);
                    assert(crate::spec_ident_go(s@, i as int, word@)
                        == crate::spec_ident_go(s@, i as int + 1, word@));
                }
            }
        }
        i += 1;
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_views(out@).add(crate::spec_ident_go(s@, i as int, word@))
                == crate::spec_identifiers(s@));
        }
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == cs@.len());
        if word@.len() > 0 {
            assert(crate::spec_ident_go(s@, i as int, word@) == seq![word@]);
            crate::lemma_views_push(out@, word);
            assert(crate::spec_views(out@.push(word)) == crate::spec_identifiers(s@));
        } else {
            assert(crate::spec_ident_go(s@, i as int, word@) == Seq::empty());
            assert(crate::spec_views(out@) == crate::spec_identifiers(s@));
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrExpr, IrStmt, StrStyle};

    fn fn_def(name: &str, body: Vec<IrStmt>) -> IrStmt {
        IrStmt::Function { name: name.to_string(), params: vec![], body, named_blocks: vec![] }
    }
    fn exec_call(name: &str) -> IrStmt {
        IrStmt::Expr(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted)],
        })
    }
    fn assign_str(name: &str) -> IrStmt {
        // `cmd="name"` — a string literal holding a function name (indirect ref)
        IrStmt::Assign {
            targets: vec![crate::ir::AssignTarget { var: "cmd".into(), sigil: None, indices: vec![] }],
            expr: IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted),
            asm: None,
        }
    }

    #[test]
    fn keeps_fn_called_inside_cstyle_for() {
        // a function called ONLY inside a `for ((...))` body (the rich
        // ForInit node) must be kept — the walkers previously missed
        // ForInit bodies, so the callee was removed and its call became
        // an external exec.
        let forinit = IrStmt::ForInit {
            init: vec![],
            cond: IrExpr::Str("0".to_string(), StrStyle::DoubleQuoted),
            step: vec![],
            body: vec![exec_call("g")],
        };
        let mut stmts = vec![
            fn_def("g", vec![exec_call("echo")]),
            IrStmt::For {
                var: "i".to_string(),
                iter: IrExpr::Array(vec![]),
                body: vec![forinit],
            },
        ];
        // g is called in the ForInit body — the transform must NOT remove
        // it (removing would return true); the keep is the assertion.
        transform(&mut stmts);
        let names: Vec<&str> = stmts
            .iter()
            .filter_map(|s| if let IrStmt::Function { name, .. } = s { Some(name.as_str()) } else { None })
            .collect();
        assert!(names.contains(&"g"), "fn called in ForInit body kept");
    }

    #[test]
    fn removes_uncalled_fn_keeps_called_and_indirect() {
        // foo() called directly -> kept; bar() never referenced -> removed;
        // baz() referenced only via a variable string -> kept.
        let mut stmts = vec![
            fn_def("foo", vec![exec_call("echo")]),
            fn_def("bar", vec![exec_call("echo")]),
            fn_def("baz", vec![exec_call("echo")]),
            exec_call("foo"),
            assign_str("baz"),
        ];
        assert!(transform(&mut stmts));
        let names: Vec<&str> = stmts
            .iter()
            .filter_map(|s| if let IrStmt::Function { name, .. } = s { Some(name.as_str()) } else { None })
            .collect();
        assert!(names.contains(&"foo"), "called fn kept");
        assert!(names.contains(&"baz"), "indirectly-referenced fn kept");
        assert!(!names.contains(&"bar"), "uncalled fn removed");
    }

    #[test]
    fn no_dead_fns_is_noop() {
        let mut stmts = vec![fn_def("f", vec![]), exec_call("f")];
        assert!(!transform(&mut stmts));
    }
}
