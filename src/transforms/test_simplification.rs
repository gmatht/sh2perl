//! test-simplification — fold self-comparison `test` conditions
//! (`[ "$a" -eq "$a" ]` → true, `[ "$a" -lt "$a" ]` → false) into a
//! `Bool`, feeding const-condition-elim (which prunes the resulting
//! constant condition). Distinct from const-condition-elim's LITERAL
//! evaluation — this fires on an operand compared to ITSELF.
//!
//! ## Need
//! Generated and template code emits `[ "$x" -eq "$x" ]`/`[ "$x" = "$x" ]`
//! (e.g. a guard that always holds); every backend renders the compare.
//! A self-comparison has a deterministic truth value (a value equals
//! itself), so it can be decided at IR time.
//!
//! ## Scope — the sound rule
//! A `test` condition of the form `<op> <X> <X>` (the SAME token on both
//! sides — variable or literal) folds to a constant:
//!   `-eq  -le  -ge  =`   → true
//!   `-ne  -lt  -gt  !=`  → false
//! The two operands must be textually IDENTICAL (a self-comparison reads
//! the same value at both positions — no write intervenes in a single
//! test), and must contain no `(`/`)`/arithmetic (a compound edit).
//! `-n`/`-z` on a literal are const-condition-elim's domain, not this.
//!
//! ## Placement
//! Bundle for run_core_worker.sh (register + manifest). Registered in
//! `transforms.rs` (SH2_TRANSFORMS gated). Prereq: const-condition-
//! elim (consumes the emitted `Bool`).

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{BinOpKind, IrExpr, IrStmt};

/// Apply the transform. Returns whether anything changed.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let mut c = false;
    for st in stmts.iter_mut() {
        c |= stmt_pass(st);
    }
    c
}

fn stmt_pass(st: &mut IrStmt) -> bool {
    match st {
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            let mut c = expr_pass(cond);
            for s in then.iter_mut() {
                c |= stmt_pass(s);
            }
            for (ec, eb) in elsifs.iter_mut() {
                c |= expr_pass(ec);
                for s in eb.iter_mut() {
                    c |= stmt_pass(s);
                }
            }
            for s in else_.iter_mut() {
                c |= stmt_pass(s);
            }
            c
        }
        IrStmt::While { cond, body } | IrStmt::For { iter: cond, body, var: _ } => {
            let mut c = expr_pass(cond);
            for s in body.iter_mut() {
                c |= stmt_pass(s);
            }
            c
        }
        _ => false,
    }
}

/// Whitespace split, factored out so the proof can name the std behaviour.
/// Verus does not model `str::split_whitespace`, so its body is trusted.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r@.len() == crate::spec_split_ws(s@).len(),
        forall|j: int| 0 <= j < r@.len() ==> r@[j]@ == crate::spec_split_ws(s@)[j],
))]
fn split_ws(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for w in s.split_whitespace() {
        out.push(w);
    }
    out
}

/// Does `w` contain `ch`? (Same as `str::contains(char)`, as a char scan.)
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_has_char(w@, ch),
))]
fn has_char(w: &str, ch: char) -> bool {
    let cs: Vec<char> = w.chars().collect();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= cs@.len(),
        cs@ == w@,
        forall|j: int| 0 <= j < i ==> cs@[j] != ch,
        decreases cs@.len() - i,
    ))]
    while i < cs.len() {
        if cs[i] == ch {
            #[cfg(verus_only)]
            proof! {
                assert(cs@[i as int] == ch);
                assert(crate::spec_has_char(w@, ch));
            }
            return true;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == cs@.len());
        assert forall|j: int| 0 <= j < w@.len() implies w@[j] != ch by {
            assert(0 <= j < cs@.len());
        };
        assert(!crate::spec_has_char(w@, ch));
    }
    false
}

/// `"$a -eq $a"` / `"$a = $a"` → Some(truth); `None` if not a self-comparison.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Some(b) => crate::spec_self_compare(s@) == Some(b),
        None => crate::spec_self_compare(s@) is None,
    },
))]
fn self_compare(s: &str) -> Option<bool> {
    let words: Vec<&str> = split_ws(s);
    let (a, op, b) = match words.as_slice() {
        [a, op, b] => (*a, *op, *b),
        _ => return None,
    };
    if a != b {
        return None; // not a self-comparison
    }
    if has_char(a, '(') || has_char(a, ')') {
        return None; // a compound expression — leave it
    }
    let result = if op == "-eq" || op == "-le" || op == "-ge" || op == "=" || op == "==" {
        true
    } else if op == "-ne" || op == "-lt" || op == "-gt" || op == "!=" {
        false
    } else {
        return None;
    };
    Some(result)
}

/// Rewrite a self-comparison `test` cond to a `Bool`; recurse into And/Or.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        *final(e) == crate::spec_expr_pass(*old(e)).0,
        r == crate::spec_expr_pass(*old(e)).1,
))]
fn expr_pass(e: &mut IrExpr) -> bool {
    let (new_e, changed) = expr_pass_pure(e);
    if changed {
        *e = new_e;
    }
    changed
}

/// Pure half of `expr_pass`: return the rewritten expression and a change flag.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r.0 == crate::spec_expr_pass(*e).0,
        r.1 == crate::spec_expr_pass(*e).1,
        !r.1 ==> r.0 == *e,
    decreases *e,
))]
fn expr_pass_pure(e: &IrExpr) -> (IrExpr, bool) {
    match e {
        IrExpr::BinOp { op, lhs, rhs } => match op {
            BinOpKind::And | BinOpKind::Or => {
                let (l, cl) = expr_pass_pure(lhs);
                let (r, cr) = expr_pass_pure(rhs);
                if cl || cr {
                    let new_e = IrExpr::BinOp {
                        lhs: Box::new(l),
                        op: op.clone(),
                        rhs: Box::new(r),
                    };
                    #[cfg(verus_only)]
                    proof! {
                        assert(crate::spec_expr_pass(*e) == (new_e, true));
                    }
                    (new_e, true)
                } else {
                    let orig = e.clone();
                    #[cfg(verus_only)]
                    proof! {
                        assert(l == **lhs);
                        assert(r == **rhs);
                        assert(orig == *e);
                        assert(crate::spec_expr_pass(*e) == (orig, false));
                    }
                    (orig, false)
                }
            }
            _ => {
                let orig = e.clone();
                #[cfg(verus_only)]
                proof! {
                    assert(orig == *e);
                    assert(crate::spec_expr_pass(*e) == (orig, false));
                }
                (orig, false)
            }
        },
        IrExpr::Call { func, args } => {
            if func.as_str() == "test" && args.len() > 0 {
                match &args[0] {
                    IrExpr::Str(s, _) => {
                        if let Some(b) = self_compare(s.as_str()) {
                            #[cfg(verus_only)]
                            proof! {
                                assert(func@ == "test"@);
                                assert(args@.len() > 0);
                                assert(crate::spec_first_str(args@) == Some(s@));
                                assert(crate::spec_expr_pass(*e) == (IrExpr::Bool(b), true));
                            }
                            return (IrExpr::Bool(b), true);
                        }
                    }
                    _ => {}
                }
            }
            let orig = e.clone();
            #[cfg(verus_only)]
            proof! {
                assert(orig == *e);
                assert(crate::spec_expr_pass(*e) == (orig, false));
            }
            (orig, false)
        }
        _ => {
            let orig = e.clone();
            #[cfg(verus_only)]
            proof! {
                assert(orig == *e);
                assert(crate::spec_expr_pass(*e) == (orig, false));
            }
            (orig, false)
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrExpr, IrStmt, StrStyle};

    fn test_cond(s: &str) -> IrExpr {
        IrExpr::Call {
            func: "test".to_string(),
            args: vec![IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)],
        }
    }

    /// The condition of an If after the pass.
    fn fold(s: &str) -> IrExpr {
        let mut stmts = vec![IrStmt::If {
            cond: test_cond(s),
            then: vec![],
            elsifs: vec![],
            else_: vec![],
        }];
        assert!(transform(&mut stmts), "nothing folded for {s:?}");
        match &stmts[0] {
            IrStmt::If { cond, .. } => cond.clone(),
            other => panic!("not an If: {other:?}"),
        }
    }

    /// pin pin_true_ops — a self-comparison with an always-true op folds
    /// to `true` (`-eq`, `-le`, `-ge`, `=`, `==`).
    #[test]
    fn self_comparisons_of_true_ops_fold_true() {
        for s in ["$a -eq $a", "$a -le $a", "$a -ge $a", "$a = $a"] {
            assert!(matches!(fold(s), IrExpr::Bool(true)), "did not fold true: {s}");
        }
    }

    /// pin pin_false_ops — a self-comparison with an always-false op folds
    /// to `false` (`-ne`, `-lt`, `-gt`, `!=`).
    #[test]
    fn self_comparisons_of_false_ops_fold_false() {
        for s in ["$a -ne $a", "$a -lt $a", "$a -gt $a", "$a != $a"] {
            assert!(matches!(fold(s), IrExpr::Bool(false)), "did not fold false: {s}");
        }
    }
}
