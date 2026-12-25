// Standalone model of the lifetime analysis walk
// (sh2perl/src/shir_passes/lifetime.rs): `analyze_var_lifetimes` computes
// per-variable live spans (first/last access position) and the escape set.
//
// WHAT IS PROVED (the walk, not only the consumption contract):
//
//   lifetime_walk_sound (THEOREM OF RECORD)
//       For every statement list `program`:
//       (1) every variable that OCCURS anywhere in the program (a def, a
//           use, an index, a getVar/setVar literal name, ...) has a verdict
//           in the final map;
//       (2) every access the walk records (the log of `(name, position)`
//           pairs) lies inside its reported [first, last] span;
//       (3) every variable that the escape rules RETAIN (indexed-array
//           store target and RHS vars, DeclareArray name and element vars,
//           Return value vars, setArray target names, and every variable
//           accessed inside a closure body) is in the escape set.
//
// (1) and (2) are the "missed read" direction: a missed access or a span
// that does not cover an access lets a buffer be sized/freed too early.
// (3) is the "missed escape" direction: a retained value without the escape
// bit aliases two buffers.
//
// A REAL DEFECT WAS FOUND AND FIXED.  The shipped `access` used
// `first.entry(name).or_insert(pos)` / `last.insert(name, pos)` and so
// assumed positions are visited in increasing order.  They are not: an
// `If`'s elsif conditions are walked at the If's own position `p` AFTER
// the then-body advanced `pos`; a `ForInit` condition after init/step/body;
// a `Redirect` target after the inner body; and an Arrow body before an
// enclosing expression's other operand.  On
//     v=1; if $v; then echo $v; elif $v; then echo y; fi
// the read at position 3 was followed by the elsif condition at position
// 2, so the last access was overwritten to 2 and the span reported
// [1, 2].  `pre_fix_span_misses_the_elsif_read` records that witness; the
// source now takes min/max at every touch (and `mark_vars_escape` no
// longer inserts `first = 0`), and the model proves the fixed walk.
//
// Modelled vs NOT modelled (fidelity against lifetime.rs):
//   - Statements: Inert (Label/Goto/Continue/Break/Require/RawText); Expr
//     (Expr/Output/Die/Warn/SetChildError); Exprs (list of walked exprs:
//     WriteFile, Exec's cmd/args/redirects/env, Asm's outputs/inputs);
//     Assign (target, indexed flag, target indices, RHS, mark_vars_escape
//     on an indexed store); Declare; DeclareArray; If (cond, then, elsifs,
//     else); For; While; ForInit; Ret (Return); Pipeline; Case; Redirect;
//     Function; Fork (Subshell/Background/Block/Shaderize all walk their
//     body with the same flags in the source — `copied` is threaded but
//     never read).  NOT modelled: Try and Select (both add only another
//     statement-list/expr recursion of the same shape).
//   - Expressions: Var; StrLit (the literal name argument of
//     getVar/setVar/setArray); Lit (all other leaves); Index; Bin; Call
//     with the five special op classes (GetVar, SetVar, SetArray, Define,
//     FnCall, Other) mirroring the source's early returns and argument
//     windows; Arrow (closure body walked with in_closure = true and its
//     own position cursor); Array (Array/Object/Interpolate parts);
//     Ternary; Splice; Capture; ArithAssign (ArithAst::Assign, a def).
//     The define arm's SECOND walk of the same Arrow body at the same
//     position is omitted: with min/max touches it is a no-op.
//   - `mark_vars_escape` is modelled for its escape set (its old
//     `first.entry(...).or_insert(0)` side effect was removed in the fix;
//     it was a spurious early start, not a soundness problem).
//   - `Ext` nodes (ExtNode children) are not modelled.
//
// Negative controls / counterexample theorem: `pre_fix_span_misses_the_elsif_read`
// shows the pre-fix overwrite touch loses the position-3 access.
//
// MUTANT rows: see harness/model-mutants.tsv.
use vstd::prelude::*;

verus! {

pub type Name = nat;

pub enum Op { GetVar, SetVar, SetArray, Define, FnCall, Other }

pub enum E {
    Var(Name),
    StrLit(Name),
    Lit,
    Index { var: Name, key: Box<E> },
    Bin(Box<E>, Box<E>),
    Call(Op, Seq<E>),
    Arrow(Seq<S>),
    Array(Seq<E>),
    Ternary(Box<E>, Box<E>, Box<E>),
    Splice(Box<E>),
    Capture(Box<E>),
    ArithAssign(Name),
}

#[allow(inconsistent_fields)]
pub enum S {
    Inert,
    Expr(E),
    Exprs(Seq<E>),
    Assign { target: Name, indexed: bool, index: Seq<E>, rhs: E },
    Declare { name: Name, init: Option<E> },
    DeclareArray { name: Name, elems: Seq<E> },
    If { cond: E, then: Seq<S>, elsifs: Seq<(E, Seq<S>)>, els: Seq<S> },
    For { var: Name, iter: E, body: Seq<S> },
    While { cond: E, body: Seq<S> },
    ForInit { init: Seq<S>, cond: E, step: Seq<S>, body: Seq<S> },
    Ret(Option<E>),
    Pipeline(Seq<Seq<S>>),
    Case { disc: E, bodies: Seq<Seq<S>> },
    Redirect { inner: Seq<S>, targets: Seq<E> },
    Function { name: Name, body: Seq<S> },
    Fork(Seq<S>),
}

// ---- Verdict state ----

pub struct V { pub first: nat, pub last: nat }
pub struct St {
    pub m: Map<Name, V>,
    pub esc: Set<Name>,
    pub log: Set<(Name, nat)>,
}

pub open spec fn empty_st() -> St {
    St { m: Map::empty(), esc: Set::empty(), log: Set::empty() }
}

// The shipped `access`: record a touch at position p, take min/max of the
// span (positions are NOT visited in increasing order), and mark escape
// when inside a closure.
pub open spec fn touch(st: St, n: Name, p: nat, ic: bool) -> St {
    St {
        m: if st.m.contains_key(n) {
            let v = st.m[n];
            st.m.insert(n, V {
                first: if p < v.first { p } else { v.first },
                last: if p > v.last { p } else { v.last },
            })
        } else {
            st.m.insert(n, V { first: p, last: p })
        },
        esc: if ic { st.esc.insert(n) } else { st.esc },
        log: st.log.insert((n, p)),
    }
}

pub open spec fn mark_esc(st: St, n: Name) -> St {
    St { m: st.m, esc: st.esc.insert(n), log: st.log }
}

// The pre-fix touch: insert-only first, overwrite last.
pub open spec fn pre_touch(st: St, n: Name, p: nat, ic: bool) -> St {
    St {
        m: if st.m.contains_key(n) {
            let v = st.m[n];
            st.m.insert(n, V { first: v.first, last: p })
        } else {
            st.m.insert(n, V { first: p, last: p })
        },
        esc: if ic { st.esc.insert(n) } else { st.esc },
        log: st.log.insert((n, p)),
    }
}

// Witness trace of the elsif program: touches at 1, 2, 3, then 2 again.
pub open spec fn pre_fix_witness() -> St {
    let s1 = pre_touch(empty_st(), 7nat, 1nat, false);
    let s2 = pre_touch(s1, 7nat, 2nat, false);
    let s3 = pre_touch(s2, 7nat, 3nat, false);
    pre_touch(s3, 7nat, 2nat, false)
}

pub open spec fn log_ok(st: St) -> bool {
    forall|n: Name, q: nat| st.log.contains((n, q)) ==>
        st.m.contains_key(n) && st.m[n].first <= q && q <= st.m[n].last
}

pub open spec fn keeps(st: St, s2: St) -> bool {
    (forall|n: Name| st.m.contains_key(n) ==> s2.m.contains_key(n))
        && (forall|n: Name| st.esc.contains(n) ==> s2.esc.contains(n))
}

pub open spec fn first_name(args: Seq<E>) -> Option<Name> {
    if args.len() == 0 {
        None
    } else {
        match args[0] {
            E::StrLit(m) => Some(m),
            _ => None,
        }
    }
}

// ---- Occurrence census (what the walk must TOUCH) ----

pub open spec fn occ_e(e: E, n: Name) -> bool
    decreases e,
{
    match e {
        E::Var(m) => n == m,
        E::StrLit(_) | E::Lit => false,
        E::Index { var, key } => n == var || occ_e(*key, n),
        E::Bin(a, b) => occ_e(*a, n) || occ_e(*b, n),
        E::Call(op, args) => match op {
            Op::GetVar => match first_name(args) {
                Some(m) => n == m,
                None => occ_es(args, n),
            },
            Op::SetVar => match first_name(args) {
                Some(m) => n == m || (args.len() > 1 && occ_e(args[1], n)),
                None => occ_es(args, n),
            },
            Op::SetArray => match first_name(args) {
                Some(m) => n == m || (args.len() > 1 && occ_es(args.drop_first(), n)),
                None => occ_es(args, n),
            },
            Op::Define | Op::FnCall | Op::Other => occ_es(args, n),
        },
        E::Arrow(body) => occ_list(body, n),
        E::Array(items) => occ_es(items, n),
        E::Ternary(c, t, f) => occ_e(*c, n) || occ_e(*t, n) || occ_e(*f, n),
        E::Splice(x) => occ_e(*x, n),
        E::Capture(x) => occ_e(*x, n),
        E::ArithAssign(v) => n == v,
    }
}

pub open spec fn occ_es(es: Seq<E>, n: Name) -> bool
    decreases es,
{
    if es.len() == 0 {
        false
    } else {
        occ_e(es[0], n) || occ_es(es.drop_first(), n)
    }
}

pub open spec fn occ_eifs(eifs: Seq<(E, Seq<S>)>, n: Name) -> bool
    decreases eifs,
{
    if eifs.len() == 0 {
        false
    } else {
        occ_e(eifs[0].0, n) || occ_list(eifs[0].1, n) || occ_eifs(eifs.drop_first(), n)
    }
}

pub open spec fn occ_stages(stages: Seq<Seq<S>>, n: Name) -> bool
    decreases stages,
{
    if stages.len() == 0 {
        false
    } else {
        occ_list(stages[0], n) || occ_stages(stages.drop_first(), n)
    }
}

pub open spec fn occ_s(s: S, n: Name) -> bool
    decreases s,
{
    match s {
        S::Inert => false,
        S::Expr(e) => occ_e(e, n),
        S::Exprs(es) => occ_es(es, n),
        S::Assign { target, indexed, index, rhs } => {
            n == target || (indexed && occ_es(index, n)) || occ_e(rhs, n)
        },
        S::Declare { name, init } => {
            n == name || match init {
                Some(e) => occ_e(e, n),
                None => false,
            }
        },
        S::DeclareArray { name, elems } => n == name || occ_es(elems, n),
        S::If { cond, then, elsifs, els } => {
            occ_e(cond, n) || occ_list(then, n) || occ_eifs(elsifs, n) || occ_list(els, n)
        },
        S::For { var, iter, body } => n == var || occ_e(iter, n) || occ_list(body, n),
        S::While { cond, body } => occ_e(cond, n) || occ_list(body, n),
        S::ForInit { init, cond, step, body } => {
            occ_list(init, n) || occ_e(cond, n) || occ_list(step, n) || occ_list(body, n)
        },
        S::Ret(o) => match o {
            Some(e) => occ_e(e, n),
            None => false,
        },
        S::Pipeline(stages) => occ_stages(stages, n),
        S::Case { disc, bodies } => occ_e(disc, n) || occ_stages(bodies, n),
        S::Redirect { inner, targets } => occ_list(inner, n) || occ_es(targets, n),
        S::Function { name, body } => n == name || occ_list(body, n),
        S::Fork(body) => occ_list(body, n),
    }
}

pub open spec fn occ_list(list: Seq<S>, n: Name) -> bool
    decreases list,
{
    if list.len() == 0 {
        false
    } else {
        occ_s(list[0], n) || occ_list(list.drop_first(), n)
    }
}

// ---- Closure occurrence (variables inside any Arrow body) ----

pub open spec fn cl_e(e: E, n: Name) -> bool
    decreases e,
{
    match e {
        E::Var(_) | E::StrLit(_) | E::Lit | E::ArithAssign(_) => false,
        E::Index { key, .. } => cl_e(*key, n),
        E::Bin(a, b) => cl_e(*a, n) || cl_e(*b, n),
        E::Call(op, args) => match op {
            Op::GetVar => match first_name(args) {
                Some(_) => false,
                None => cl_es(args, n),
            },
            Op::SetVar => match first_name(args) {
                Some(_) => args.len() > 1 && cl_e(args[1], n),
                None => cl_es(args, n),
            },
            Op::SetArray => match first_name(args) {
                Some(_) => args.len() > 1 && cl_es(args.drop_first(), n),
                None => cl_es(args, n),
            },
            Op::Define | Op::FnCall | Op::Other => cl_es(args, n),
        },
        E::Arrow(body) => occ_list(body, n),
        E::Array(items) => cl_es(items, n),
        E::Ternary(c, t, f) => cl_e(*c, n) || cl_e(*t, n) || cl_e(*f, n),
        E::Splice(x) => cl_e(*x, n),
        E::Capture(x) => cl_e(*x, n),
    }
}

pub open spec fn cl_es(es: Seq<E>, n: Name) -> bool
    decreases es,
{
    if es.len() == 0 {
        false
    } else {
        cl_e(es[0], n) || cl_es(es.drop_first(), n)
    }
}

pub open spec fn cl_eifs(eifs: Seq<(E, Seq<S>)>, n: Name) -> bool
    decreases eifs,
{
    if eifs.len() == 0 {
        false
    } else {
        cl_e(eifs[0].0, n) || cl_list(eifs[0].1, n) || cl_eifs(eifs.drop_first(), n)
    }
}

pub open spec fn cl_stages(stages: Seq<Seq<S>>, n: Name) -> bool
    decreases stages,
{
    if stages.len() == 0 {
        false
    } else {
        cl_list(stages[0], n) || cl_stages(stages.drop_first(), n)
    }
}

pub open spec fn cl_s(s: S, n: Name) -> bool
    decreases s,
{
    match s {
        S::Inert => false,
        S::Expr(e) => cl_e(e, n),
        S::Exprs(es) => cl_es(es, n),
        S::Assign { indexed, index, rhs, .. } => {
            (indexed && cl_es(index, n)) || cl_e(rhs, n)
        },
        S::Declare { init, .. } => match init {
            Some(e) => cl_e(e, n),
            None => false,
        },
        S::DeclareArray { elems, .. } => cl_es(elems, n),
        S::If { cond, then, elsifs, els } => {
            cl_e(cond, n) || cl_list(then, n) || cl_eifs(elsifs, n) || cl_list(els, n)
        },
        S::For { iter, body, .. } => cl_e(iter, n) || cl_list(body, n),
        S::While { cond, body } => cl_e(cond, n) || cl_list(body, n),
        S::ForInit { init, cond, step, body } => {
            cl_list(init, n) || cl_e(cond, n) || cl_list(step, n) || cl_list(body, n)
        },
        S::Ret(o) => match o {
            Some(e) => cl_e(e, n),
            None => false,
        },
        S::Pipeline(stages) => cl_stages(stages, n),
        S::Case { disc, bodies } => cl_e(disc, n) || cl_stages(bodies, n),
        S::Redirect { inner, targets } => cl_list(inner, n) || cl_es(targets, n),
        S::Function { body, .. } => cl_list(body, n),
        S::Fork(body) => cl_list(body, n),
    }
}

pub open spec fn cl_list(list: Seq<S>, n: Name) -> bool
    decreases list,
{
    if list.len() == 0 {
        false
    } else {
        cl_s(list[0], n) || cl_list(list.drop_first(), n)
    }
}

// ---- setArray target names (a direct escape rule) ----

pub open spec fn sa_e(e: E, n: Name) -> bool
    decreases e,
{
    match e {
        E::Var(_) | E::StrLit(_) | E::Lit | E::ArithAssign(_) => false,
        E::Index { key, .. } => sa_e(*key, n),
        E::Bin(a, b) => sa_e(*a, n) || sa_e(*b, n),
        E::Call(op, args) => match op {
            Op::GetVar => match first_name(args) {
                Some(_) => false,
                None => sa_es(args, n),
            },
            Op::SetVar => match first_name(args) {
                Some(_) => args.len() > 1 && sa_e(args[1], n),
                None => sa_es(args, n),
            },
            Op::SetArray => match first_name(args) {
                Some(m) => n == m || (args.len() > 1 && sa_es(args.drop_first(), n)),
                None => sa_es(args, n),
            },
            Op::Define | Op::FnCall | Op::Other => sa_es(args, n),
        },
        E::Arrow(_) => false,
        E::Array(items) => sa_es(items, n),
        E::Ternary(c, t, f) => sa_e(*c, n) || sa_e(*t, n) || sa_e(*f, n),
        E::Splice(x) => sa_e(*x, n),
        E::Capture(x) => sa_e(*x, n),
    }
}

pub open spec fn sa_es(es: Seq<E>, n: Name) -> bool
    decreases es,
{
    if es.len() == 0 {
        false
    } else {
        sa_e(es[0], n) || sa_es(es.drop_first(), n)
    }
}

pub open spec fn sa_eifs(eifs: Seq<(E, Seq<S>)>, n: Name) -> bool
    decreases eifs,
{
    if eifs.len() == 0 {
        false
    } else {
        sa_e(eifs[0].0, n) || sa_list(eifs[0].1, n) || sa_eifs(eifs.drop_first(), n)
    }
}

pub open spec fn sa_stages(stages: Seq<Seq<S>>, n: Name) -> bool
    decreases stages,
{
    if stages.len() == 0 {
        false
    } else {
        sa_list(stages[0], n) || sa_stages(stages.drop_first(), n)
    }
}

pub open spec fn sa_s(s: S, n: Name) -> bool
    decreases s,
{
    match s {
        S::Inert => false,
        S::Expr(e) => sa_e(e, n),
        S::Exprs(es) => sa_es(es, n),
        S::Assign { indexed, index, rhs, .. } => {
            (indexed && sa_es(index, n)) || sa_e(rhs, n)
        },
        S::Declare { init, .. } => match init {
            Some(e) => sa_e(e, n),
            None => false,
        },
        S::DeclareArray { elems, .. } => sa_es(elems, n),
        S::If { cond, then, elsifs, els } => {
            sa_e(cond, n) || sa_list(then, n) || sa_eifs(elsifs, n) || sa_list(els, n)
        },
        S::For { iter, body, .. } => sa_e(iter, n) || sa_list(body, n),
        S::While { cond, body } => sa_e(cond, n) || sa_list(body, n),
        S::ForInit { init, cond, step, body } => {
            sa_list(init, n) || sa_e(cond, n) || sa_list(step, n) || sa_list(body, n)
        },
        S::Ret(o) => match o {
            Some(e) => sa_e(e, n),
            None => false,
        },
        S::Pipeline(stages) => sa_stages(stages, n),
        S::Case { disc, bodies } => sa_e(disc, n) || sa_stages(bodies, n),
        S::Redirect { inner, targets } => sa_list(inner, n) || sa_es(targets, n),
        S::Function { body, .. } => sa_list(body, n),
        S::Fork(body) => sa_list(body, n),
    }
}

pub open spec fn sa_list(list: Seq<S>, n: Name) -> bool
    decreases list,
{
    if list.len() == 0 {
        false
    } else {
        sa_s(list[0], n) || sa_list(list.drop_first(), n)
    }
}

// ---- mark_vars_escape's variable census (its own syntax walk) ----

pub open spec fn mv_e(e: E, n: Name) -> bool
    decreases e,
{
    match e {
        E::Var(m) => n == m,
        E::StrLit(_) | E::Lit => false,
        E::Index { var, key } => n == var || mv_e(*key, n),
        E::Bin(a, b) => mv_e(*a, n) || mv_e(*b, n),
        E::Call(_, args) => mv_es(args, n),
        E::Arrow(body) => mv_list(body, n),
        E::Array(items) => mv_es(items, n),
        E::Ternary(c, t, f) => mv_e(*c, n) || mv_e(*t, n) || mv_e(*f, n),
        E::Splice(_) => false,
        E::Capture(x) => mv_e(*x, n),
        E::ArithAssign(v) => n == v,
    }
}

pub open spec fn mv_es(es: Seq<E>, n: Name) -> bool
    decreases es,
{
    if es.len() == 0 {
        false
    } else {
        mv_e(es[0], n) || mv_es(es.drop_first(), n)
    }
}

pub open spec fn mv_eifs(eifs: Seq<(E, Seq<S>)>, n: Name) -> bool
    decreases eifs,
{
    if eifs.len() == 0 {
        false
    } else {
        mv_e(eifs[0].0, n) || mv_list(eifs[0].1, n) || mv_eifs(eifs.drop_first(), n)
    }
}

pub open spec fn mv_stages(stages: Seq<Seq<S>>, n: Name) -> bool
    decreases stages,
{
    if stages.len() == 0 {
        false
    } else {
        mv_list(stages[0], n) || mv_stages(stages.drop_first(), n)
    }
}

pub open spec fn mv_s(s: S, n: Name) -> bool
    decreases s,
{
    match s {
        S::Inert => false,
        S::Expr(e) => mv_e(e, n),
        S::Exprs(es) => mv_es(es, n),
        S::Assign { target, rhs, .. } => n == target || mv_e(rhs, n),
        S::Declare { name, init } => {
            n == name || match init {
                Some(e) => mv_e(e, n),
                None => false,
            }
        },
        S::DeclareArray { name, elems } => n == name || mv_es(elems, n),
        S::If { cond, then, elsifs, els } => {
            mv_e(cond, n) || mv_list(then, n) || mv_eifs(elsifs, n) || mv_list(els, n)
        },
        S::For { var, iter, body } => n == var || mv_e(iter, n) || mv_list(body, n),
        S::While { cond, body } => mv_e(cond, n) || mv_list(body, n),
        S::ForInit { init, cond, step, body } => {
            mv_list(init, n) || mv_e(cond, n) || mv_list(step, n) || mv_list(body, n)
        },
        S::Ret(o) => match o {
            Some(e) => mv_e(e, n),
            None => false,
        },
        S::Pipeline(stages) => mv_stages(stages, n),
        S::Case { disc, bodies } => mv_e(disc, n) || mv_stages(bodies, n),
        S::Redirect { inner, targets } => mv_list(inner, n) || mv_es(targets, n),
        S::Function { name, body } => n == name || mv_list(body, n),
        S::Fork(body) => mv_list(body, n),
    }
}

pub open spec fn mv_list(list: Seq<S>, n: Name) -> bool
    decreases list,
{
    if list.len() == 0 {
        false
    } else {
        mv_s(list[0], n) || mv_list(list.drop_first(), n)
    }
}

// ---- Escape requirements ----

pub open spec fn esc_e(e: E, n: Name, ic: bool) -> bool {
    if ic { occ_e(e, n) } else { cl_e(e, n) || sa_e(e, n) }
}

pub open spec fn esc_es(es: Seq<E>, n: Name, ic: bool) -> bool {
    if ic { occ_es(es, n) } else { cl_es(es, n) || sa_es(es, n) }
}

pub open spec fn esc_eifs(eifs: Seq<(E, Seq<S>)>, n: Name, ic: bool) -> bool {
    if ic { occ_eifs(eifs, n) } else { cl_eifs(eifs, n) || sa_eifs(eifs, n) }
}

pub open spec fn esc_stages(stages: Seq<Seq<S>>, n: Name, ic: bool) -> bool {
    if ic { occ_stages(stages, n) } else { cl_stages(stages, n) || sa_stages(stages, n) }
}

pub open spec fn static_s(s: S, n: Name) -> bool {
    match s {
        S::Assign { target, indexed, rhs, .. } => indexed && (n == target || mv_e(rhs, n)),
        S::DeclareArray { name, elems } => n == name || mv_es(elems, n),
        S::Ret(Some(e)) => mv_e(e, n),
        _ => false,
    }
}

pub open spec fn esc_s(s: S, n: Name, ic: bool) -> bool {
    if ic { occ_s(s, n) } else { static_s(s, n) || cl_s(s, n) || sa_s(s, n) }
}

pub open spec fn esc_list(list: Seq<S>, n: Name, ic: bool) -> bool
    decreases list,
{
    if list.len() == 0 {
        false
    } else {
        esc_s(list[0], n, ic) || esc_list(list.drop_first(), n, ic)
    }
}

// ---- The shipped escape-marking walk (mark_vars_escape) ----

pub open spec fn mark_esc_e(e: E, st: St) -> St
    decreases e,
{
    match e {
        E::Var(m) => mark_esc(st, m),
        E::StrLit(_) | E::Lit => st,
        E::Index { var, key } => mark_esc(mark_esc_e(*key, st), var),
        E::Bin(a, b) => mark_esc_e(*b, mark_esc_e(*a, st)),
        E::Call(_, args) => mark_esc_es(args, st),
        E::Arrow(body) => mark_esc_list(body, st),
        E::Array(items) => mark_esc_es(items, st),
        E::Ternary(c, t, f) => mark_esc_e(*f, mark_esc_e(*t, mark_esc_e(*c, st))),
        E::Splice(_) => st,
        E::Capture(x) => mark_esc_e(*x, st),
        E::ArithAssign(v) => mark_esc(st, v),
    }
}

pub open spec fn mark_esc_es(es: Seq<E>, st: St) -> St
    decreases es,
{
    if es.len() == 0 {
        st
    } else {
        mark_esc_es(es.drop_first(), mark_esc_e(es[0], st))
    }
}

pub open spec fn mark_esc_eifs(eifs: Seq<(E, Seq<S>)>, st: St) -> St
    decreases eifs,
{
    if eifs.len() == 0 {
        st
    } else {
        let st1 = mark_esc_list(eifs[0].1, mark_esc_e(eifs[0].0, st));
        mark_esc_eifs(eifs.drop_first(), st1)
    }
}

pub open spec fn mark_esc_stages(stages: Seq<Seq<S>>, st: St) -> St
    decreases stages,
{
    if stages.len() == 0 {
        st
    } else {
        mark_esc_stages(stages.drop_first(), mark_esc_list(stages[0], st))
    }
}

pub open spec fn mark_esc_s(s: S, st: St) -> St
    decreases s,
{
    match s {
        S::Inert => st,
        S::Expr(e) => mark_esc_e(e, st),
        S::Exprs(es) => mark_esc_es(es, st),
        S::Assign { target, rhs, .. } => mark_esc(mark_esc_e(rhs, st), target),
        S::Declare { name, init } => {
            let st1 = match init {
                Some(e) => mark_esc_e(e, st),
                None => st,
            };
            mark_esc(st1, name)
        },
        S::DeclareArray { name, elems } => mark_esc(mark_esc_es(elems, st), name),
        S::If { cond, then, elsifs, els } => {
            let st1 = mark_esc_e(cond, st);
            let st2 = mark_esc_eifs(elsifs, mark_esc_list(then, st1));
            mark_esc_list(els, st2)
        },
        S::For { var, iter, body } => {
            mark_esc_list(body, mark_esc_e(iter, mark_esc(st, var)))
        },
        S::While { cond, body } => mark_esc_list(body, mark_esc_e(cond, st)),
        S::ForInit { init, cond, step, body } => {
            let st1 = mark_esc_list(init, st);
            let st2 = mark_esc_e(cond, st1);
            let st3 = mark_esc_list(step, st2);
            mark_esc_list(body, st3)
        },
        S::Ret(o) => match o {
            Some(e) => mark_esc_e(e, st),
            None => st,
        },
        S::Pipeline(stages) => mark_esc_stages(stages, st),
        S::Case { disc, bodies } => mark_esc_stages(bodies, mark_esc_e(disc, st)),
        S::Redirect { inner, targets } => {
            mark_esc_es(targets, mark_esc_list(inner, st))
        },
        S::Function { name, body } => mark_esc_list(body, mark_esc(st, name)),
        S::Fork(body) => mark_esc_list(body, st),
    }
}

pub open spec fn mark_esc_list(list: Seq<S>, st: St) -> St
    decreases list,
{
    if list.len() == 0 {
        st
    } else {
        mark_esc_list(list.drop_first(), mark_esc_s(list[0], st))
    }
}

// ---- The shipped walk (walk_stmt / walk_expr / walk_stmts) ----

pub struct W { pub st: St, pub pos: nat }

pub open spec fn walk_es(es: Seq<E>, st: St, p: nat, ic: bool) -> St
    decreases es,
{
    if es.len() == 0 {
        st
    } else {
        walk_es(es.drop_first(), walk_expr(es[0], st, p, ic), p, ic)
    }
}

pub open spec fn walk_expr(e: E, st: St, p: nat, ic: bool) -> St
    decreases e,
{
    match e {
        E::Var(m) => touch(st, m, p, ic),
        E::StrLit(_) | E::Lit => st,
        E::Index { var, key } => walk_expr(*key, touch(st, var, p, ic), p, ic),
        E::Bin(a, b) => walk_expr(*b, walk_expr(*a, st, p, ic), p, ic),
        E::Call(op, args) => match op {
            Op::GetVar => match first_name(args) {
                Some(m) => touch(st, m, p, ic),
                None => walk_es(args, st, p, ic),
            },
            Op::SetVar => match first_name(args) {
                Some(m) => {
                    let s1 = touch(st, m, p, ic);
                    if args.len() > 1 { walk_expr(args[1], s1, p, ic) } else { s1 }
                }
                None => walk_es(args, st, p, ic),
            },
            Op::SetArray => match first_name(args) {
                Some(m) => {
                    let s1 = mark_esc(touch(st, m, p, ic), m);
                    if args.len() > 1 { walk_es(args.drop_first(), s1, p, ic) } else { s1 }
                }
                None => walk_es(args, st, p, ic),
            },
            Op::Define | Op::FnCall | Op::Other => walk_es(args, st, p, ic),
        },
        E::Arrow(body) => walk_stmts(body, st, p, true).st,
        E::Array(items) => walk_es(items, st, p, ic),
        E::Ternary(c, t, f) => {
            walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic)
        },
        E::Splice(x) => walk_expr(*x, st, p, ic),
        E::Capture(x) => walk_expr(*x, st, p, ic),
        E::ArithAssign(v) => touch(st, v, p, ic),
    }
}

pub open spec fn walk_stmts(list: Seq<S>, st: St, pos: nat, ic: bool) -> W
    decreases list,
{
    if list.len() == 0 {
        W { st, pos }
    } else {
        let p = pos + 1;
        let w1 = walk_stmt(list[0], st, p, ic);
        walk_stmts(list.drop_first(), w1.st, w1.pos, ic)
    }
}

pub open spec fn walk_elsifs(eifs: Seq<(E, Seq<S>)>, prev: W, p: nat, ic: bool) -> W
    decreases eifs,
{
    if eifs.len() == 0 {
        prev
    } else {
        let s1 = walk_expr(eifs[0].0, prev.st, p, ic);
        let w1 = walk_stmts(eifs[0].1, s1, prev.pos, ic);
        walk_elsifs(eifs.drop_first(), w1, p, ic)
    }
}

pub open spec fn walk_stages(stages: Seq<Seq<S>>, prev: W, ic: bool) -> W
    decreases stages,
{
    if stages.len() == 0 {
        prev
    } else {
        let w1 = walk_stmts(stages[0], prev.st, prev.pos, ic);
        walk_stages(stages.drop_first(), w1, ic)
    }
}

pub open spec fn walk_stmt(s: S, st: St, p: nat, ic: bool) -> W
    decreases s,
{
    match s {
        S::Inert => W { st, pos: p },
        S::Expr(e) => W { st: walk_expr(e, st, p, ic), pos: p },
        S::Exprs(es) => W { st: walk_es(es, st, p, ic), pos: p },
        S::Assign { target, indexed, index, rhs } => {
            let s1 = touch(st, target, p, ic);
            let s2 = if indexed {
                let s2a = mark_esc(s1, target);
                let s2b = walk_es(index, s2a, p, ic);
                mark_esc_e(rhs, s2b)
            } else {
                s1
            };
            W { st: walk_expr(rhs, s2, p, ic), pos: p }
        },
        S::Declare { name, init } => {
            let s1 = touch(st, name, p, ic);
            let s2 = match init {
                Some(e) => walk_expr(e, s1, p, ic),
                None => s1,
            };
            W { st: s2, pos: p }
        },
        S::DeclareArray { name, elems } => {
            let s1 = mark_esc(touch(st, name, p, ic), name);
            let s2 = walk_es(elems, s1, p, ic);
            W { st: mark_esc_es(elems, s2), pos: p }
        },
        S::If { cond, then, elsifs, els } => {
            let s1 = walk_expr(cond, st, p, ic);
            let w1 = walk_stmts(then, s1, p, ic);
            let w2 = walk_elsifs(elsifs, w1, p, ic);
            let w3 = walk_stmts(els, w2.st, w2.pos, ic);
            W { st: w3.st, pos: w3.pos }
        },
        S::For { var, iter, body } => {
            let s1 = touch(st, var, p, ic);
            let s2 = walk_expr(iter, s1, p, ic);
            let w = walk_stmts(body, s2, p, ic);
            W { st: w.st, pos: w.pos }
        },
        S::While { cond, body } => {
            let s1 = walk_expr(cond, st, p, ic);
            let w = walk_stmts(body, s1, p, ic);
            W { st: w.st, pos: w.pos }
        },
        S::ForInit { init, cond, step, body } => {
            let w1 = walk_stmts(init, st, p, ic);
            let s1 = walk_expr(cond, w1.st, p, ic);
            let w2 = walk_stmts(step, s1, w1.pos, ic);
            let w3 = walk_stmts(body, w2.st, w2.pos, ic);
            W { st: w3.st, pos: w3.pos }
        },
        S::Ret(o) => match o {
            Some(e) => {
                let s1 = walk_expr(e, st, p, ic);
                W { st: mark_esc_e(e, s1), pos: p }
            }
            None => W { st, pos: p },
        },
        S::Pipeline(stages) => walk_stages(stages, W { st, pos: p }, ic),
        S::Case { disc, bodies } => {
            let s1 = walk_expr(disc, st, p, ic);
            walk_stages(bodies, W { st: s1, pos: p }, ic)
        },
        S::Redirect { inner, targets } => {
            let w = walk_stmts(inner, st, p, ic);
            let s1 = walk_es(targets, w.st, p, ic);
            W { st: s1, pos: w.pos }
        },
        S::Function { name, body } => {
            let s1 = touch(st, name, p, ic);
            let w = walk_stmts(body, s1, p, ic);
            W { st: w.st, pos: w.pos }
        },
        S::Fork(body) => walk_stmts(body, st, p, ic),
    }
}

pub open spec fn analyze(list: Seq<S>) -> St {
    walk_stmts(list, empty_st(), 0, false).st
}

// ================= Leak/coverage lemmas =================

proof fn touch_ok(st: St, n: Name, p: nat, ic: bool)
    requires log_ok(st),
    ensures
        log_ok(touch(st, n, p, ic)),
        touch(st, n, p, ic).m.contains_key(n),
        ic ==> touch(st, n, p, ic).esc.contains(n),
        keeps(st, touch(st, n, p, ic)),
{
    assert forall|m: Name, q: nat|
        touch(st, n, p, ic).log.contains((m, q)) implies
        touch(st, n, p, ic).m.contains_key(m)
            && touch(st, n, p, ic).m[m].first <= q
            && q <= touch(st, n, p, ic).m[m].last
    by {
        if m == n && q == p {
        } else {
            assert(st.log.contains((m, q)));
        }
    };
    assert forall|m: Name| st.m.contains_key(m) implies
        touch(st, n, p, ic).m.contains_key(m) by {
    };
    assert forall|m: Name| st.esc.contains(m) implies
        touch(st, n, p, ic).esc.contains(m) by {
    };
}

proof fn mark_esc_ok(st: St, n: Name)
    requires log_ok(st),
    ensures
        log_ok(mark_esc(st, n)),
        mark_esc(st, n).esc.contains(n),
        keeps(st, mark_esc(st, n)),
{
    assert forall|m: Name, q: nat|
        mark_esc(st, n).log.contains((m, q)) implies
        mark_esc(st, n).m.contains_key(m)
            && mark_esc(st, n).m[m].first <= q
            && q <= mark_esc(st, n).m[m].last
    by {
        assert(st.log.contains((m, q)));
    };
    assert forall|m: Name| st.m.contains_key(m) implies
        mark_esc(st, n).m.contains_key(m) by {
    };
    assert forall|m: Name| st.esc.contains(m) implies
        mark_esc(st, n).esc.contains(m) by {
    };
}

proof fn keeps_trans(a: St, b: St, c: St)
    requires keeps(a, b), keeps(b, c),
    ensures keeps(a, c),
{
}

proof fn esc_keeps_contains(a: St, b: St, n: Name)
    requires keeps(a, b), a.esc.contains(n),
    ensures b.esc.contains(n),
{
}

proof fn m_keeps_contains(a: St, b: St, n: Name)
    requires keeps(a, b), a.m.contains_key(n),
    ensures b.m.contains_key(n),
{
}

proof fn mark_esc_e_ok(e: E, st: St)
    requires log_ok(st),
    ensures
        log_ok(mark_esc_e(e, st)),
        forall|n: Name| mv_e(e, n) ==> mark_esc_e(e, st).esc.contains(n),
        keeps(st, mark_esc_e(e, st)),
    decreases e,
{
    match e {
        E::Var(m) => {
            mark_esc_ok(st, m);
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                assert(n == m);
            };
        }
        E::StrLit(_) | E::Lit => {
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
            };
        }
        E::Index { var, key } => {
            mark_esc_e_ok(*key, st);
            mark_esc_ok(mark_esc_e(*key, st), var);
            keeps_trans(st, mark_esc_e(*key, st), mark_esc(mark_esc_e(*key, st), var));
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                if n == var {
                } else {
                    assert(mv_e(*key, n));
                    assert(mark_esc_e(*key, st).esc.contains(n));
                }
            };
        }
        E::Bin(a, b) => {
            mark_esc_e_ok(*a, st);
            mark_esc_e_ok(*b, mark_esc_e(*a, st));
            keeps_trans(st, mark_esc_e(*a, st), mark_esc_e(*b, mark_esc_e(*a, st)));
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                if mv_e(*a, n) {
                    assert(mark_esc_e(*a, st).esc.contains(n));
                } else {
                    assert(mv_e(*b, n));
                    assert(mark_esc_e(*b, mark_esc_e(*a, st)).esc.contains(n));
                }
            };
        }
        E::Call(_, args) => {
            mark_esc_es_ok(args, st);
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                assert(mv_es(args, n));
            };
        }
        E::Arrow(body) => {
            mark_esc_list_ok(body, st);
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                assert(mv_list(body, n));
            };
        }
        E::Array(items) => {
            mark_esc_es_ok(items, st);
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                assert(mv_es(items, n));
            };
        }
        E::Ternary(c, t, f) => {
            mark_esc_e_ok(*c, st);
            mark_esc_e_ok(*t, mark_esc_e(*c, st));
            mark_esc_e_ok(*f, mark_esc_e(*t, mark_esc_e(*c, st)));
            keeps_trans(st, mark_esc_e(*c, st), mark_esc_e(*t, mark_esc_e(*c, st)));
            keeps_trans(st, mark_esc_e(*t, mark_esc_e(*c, st)),
                mark_esc_e(*f, mark_esc_e(*t, mark_esc_e(*c, st))));
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                if mv_e(*c, n) {
                    assert(mark_esc_e(*c, st).esc.contains(n));
                    assert(mark_esc_e(*t, mark_esc_e(*c, st)).esc.contains(n));
                } else if mv_e(*t, n) {
                    assert(mark_esc_e(*t, mark_esc_e(*c, st)).esc.contains(n));
                } else {
                    assert(mv_e(*f, n));
                    assert(mark_esc_e(*f, mark_esc_e(*t, mark_esc_e(*c, st))).esc.contains(n));
                }
            };
        }
        E::Splice(_) => {
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
            };
        }
        E::Capture(x) => {
            mark_esc_e_ok(*x, st);
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                assert(mv_e(*x, n));
            };
        }
        E::ArithAssign(v) => {
            mark_esc_ok(st, v);
            assert forall|n: Name| mv_e(e, n) implies mark_esc_e(e, st).esc.contains(n) by {
                assert(n == v);
            };
        }
    }
}

proof fn mark_esc_es_ok(es: Seq<E>, st: St)
    requires log_ok(st),
    ensures
        log_ok(mark_esc_es(es, st)),
        forall|n: Name| mv_es(es, n) ==> mark_esc_es(es, st).esc.contains(n),
        keeps(st, mark_esc_es(es, st)),
    decreases es,
{
    if es.len() == 0 {
        assert forall|n: Name| mv_es(es, n) implies mark_esc_es(es, st).esc.contains(n) by {
        };
    } else {
        mark_esc_e_ok(es[0], st);
        mark_esc_es_ok(es.drop_first(), mark_esc_e(es[0], st));
        keeps_trans(st, mark_esc_e(es[0], st),
            mark_esc_es(es.drop_first(), mark_esc_e(es[0], st)));
        assert forall|n: Name| mv_es(es, n) implies mark_esc_es(es, st).esc.contains(n) by {
            if mv_e(es[0], n) {
                assert(mark_esc_e(es[0], st).esc.contains(n));
                esc_keeps_contains(mark_esc_e(es[0], st),
                    mark_esc_es(es.drop_first(), mark_esc_e(es[0], st)), n);
            } else {
                assert(mv_es(es.drop_first(), n));
            }
        };
    }
}

proof fn mark_esc_eifs_ok(eifs: Seq<(E, Seq<S>)>, st: St)
    requires log_ok(st),
    ensures
        log_ok(mark_esc_eifs(eifs, st)),
        forall|n: Name| mv_eifs(eifs, n) ==> mark_esc_eifs(eifs, st).esc.contains(n),
        keeps(st, mark_esc_eifs(eifs, st)),
    decreases eifs,
{
    if eifs.len() == 0 {
        assert forall|n: Name| mv_eifs(eifs, n) implies mark_esc_eifs(eifs, st).esc.contains(n) by {
        };
    } else {
        let sa = mark_esc_e(eifs[0].0, st);
        let sb = mark_esc_list(eifs[0].1, sa);
        let sc = mark_esc_eifs(eifs.drop_first(), sb);
        mark_esc_e_ok(eifs[0].0, st);
        mark_esc_list_ok(eifs[0].1, sa);
        mark_esc_eifs_ok(eifs.drop_first(), sb);
        keeps_trans(st, sa, sb);
        keeps_trans(st, sb, sc);
        assert forall|n: Name| mv_eifs(eifs, n) implies mark_esc_eifs(eifs, st).esc.contains(n) by {
            if mv_e(eifs[0].0, n) {
                assert(sa.esc.contains(n));
                esc_keeps_contains(sa, sb, n);
                esc_keeps_contains(sb, sc, n);
            } else if mv_list(eifs[0].1, n) {
                assert(sb.esc.contains(n));
                esc_keeps_contains(sb, sc, n);
            } else {
                assert(mv_eifs(eifs.drop_first(), n));
            }
        };
    }
}

proof fn mark_esc_stages_ok(stages: Seq<Seq<S>>, st: St)
    requires log_ok(st),
    ensures
        log_ok(mark_esc_stages(stages, st)),
        forall|n: Name| mv_stages(stages, n) ==> mark_esc_stages(stages, st).esc.contains(n),
        keeps(st, mark_esc_stages(stages, st)),
    decreases stages,
{
    if stages.len() == 0 {
        assert forall|n: Name| mv_stages(stages, n) implies mark_esc_stages(stages, st).esc.contains(n) by {
        };
    } else {
        let sa = mark_esc_list(stages[0], st);
        let sb = mark_esc_stages(stages.drop_first(), sa);
        mark_esc_list_ok(stages[0], st);
        mark_esc_stages_ok(stages.drop_first(), sa);
        keeps_trans(st, sa, sb);
        assert forall|n: Name| mv_stages(stages, n) implies mark_esc_stages(stages, st).esc.contains(n) by {
            if mv_list(stages[0], n) {
                assert(sa.esc.contains(n));
                esc_keeps_contains(sa, sb, n);
            } else {
                assert(mv_stages(stages.drop_first(), n));
            }
        };
    }
}

proof fn mark_esc_s_ok(s: S, st: St)
    requires log_ok(st),
    ensures
        log_ok(mark_esc_s(s, st)),
        forall|n: Name| mv_s(s, n) ==> mark_esc_s(s, st).esc.contains(n),
        keeps(st, mark_esc_s(s, st)),
    decreases s,
{
    match s {
        S::Inert => {
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
            };
        }
        S::Expr(e) => {
            mark_esc_e_ok(e, st);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                assert(mv_e(e, n));
            };
        }
        S::Exprs(es) => {
            mark_esc_es_ok(es, st);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                assert(mv_es(es, n));
            };
        }
        S::Assign { target, rhs, .. } => {
            let sa = mark_esc_e(rhs, st);
            let sb = mark_esc(sa, target);
            mark_esc_e_ok(rhs, st);
            mark_esc_ok(sa, target);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if n == target {
                    assert(sb.esc.contains(n));
                } else {
                    assert(mv_e(rhs, n));
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                }
            };
        }
        S::Declare { name, init } => {
            match init {
                Some(e) => {
                    let sa = mark_esc_e(e, st);
                    let sb = mark_esc(sa, name);
                    mark_esc_e_ok(e, st);
                    mark_esc_ok(sa, name);
                    keeps_trans(st, sa, sb);
                    assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                        if n == name {
                            assert(sb.esc.contains(n));
                        } else {
                            assert(mv_e(e, n));
                            assert(sa.esc.contains(n));
                            esc_keeps_contains(sa, sb, n);
                        }
                    };
                }
                None => {
                    let sb = mark_esc(st, name);
                    mark_esc_ok(st, name);
                    assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                        assert(n == name);
                        assert(sb.esc.contains(n));
                    };
                }
            }
        }
        S::DeclareArray { name, elems } => {
            let sa = mark_esc_es(elems, st);
            let sb = mark_esc(sa, name);
            mark_esc_es_ok(elems, st);
            mark_esc_ok(sa, name);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if n == name {
                    assert(sb.esc.contains(n));
                } else {
                    assert(mv_es(elems, n));
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                }
            };
        }
        S::If { cond, then, elsifs, els } => {
            let sa = mark_esc_e(cond, st);
            let sb = mark_esc_list(then, sa);
            let sc = mark_esc_eifs(elsifs, sb);
            let sd = mark_esc_list(els, sc);
            mark_esc_e_ok(cond, st);
            mark_esc_list_ok(then, sa);
            mark_esc_eifs_ok(elsifs, sb);
            mark_esc_list_ok(els, sc);
            keeps_trans(st, sa, sb);
            keeps_trans(st, sb, sc);
            keeps_trans(st, sc, sd);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if mv_e(cond, n) {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                    esc_keeps_contains(sb, sc, n);
                    esc_keeps_contains(sc, sd, n);
                } else if mv_list(then, n) {
                    assert(sb.esc.contains(n));
                    esc_keeps_contains(sb, sc, n);
                    esc_keeps_contains(sc, sd, n);
                } else if mv_eifs(elsifs, n) {
                    assert(sc.esc.contains(n));
                    esc_keeps_contains(sc, sd, n);
                } else {
                    assert(mv_list(els, n));
                    assert(sd.esc.contains(n));
                }
            };
        }
        S::For { var, iter, body } => {
            let s0 = mark_esc(st, var);
            let sa = mark_esc_e(iter, s0);
            let sb = mark_esc_list(body, sa);
            mark_esc_ok(st, var);
            mark_esc_e_ok(iter, s0);
            mark_esc_list_ok(body, sa);
            keeps_trans(st, s0, sa);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if n == var {
                    assert(s0.esc.contains(n));
                    esc_keeps_contains(s0, sa, n);
                    esc_keeps_contains(sa, sb, n);
                } else if mv_e(iter, n) {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                } else {
                    assert(mv_list(body, n));
                    assert(sb.esc.contains(n));
                }
            };
        }
        S::While { cond, body } => {
            let sa = mark_esc_e(cond, st);
            let sb = mark_esc_list(body, sa);
            mark_esc_e_ok(cond, st);
            mark_esc_list_ok(body, sa);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if mv_e(cond, n) {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                } else {
                    assert(mv_list(body, n));
                    assert(sb.esc.contains(n));
                }
            };
        }
        S::ForInit { init, cond, step, body } => {
            let sa = mark_esc_list(init, st);
            let sb = mark_esc_e(cond, sa);
            let sc = mark_esc_list(step, sb);
            let sd = mark_esc_list(body, sc);
            mark_esc_list_ok(init, st);
            mark_esc_e_ok(cond, sa);
            mark_esc_list_ok(step, sb);
            mark_esc_list_ok(body, sc);
            keeps_trans(st, sa, sb);
            keeps_trans(st, sb, sc);
            keeps_trans(st, sc, sd);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if mv_list(init, n) {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                    esc_keeps_contains(sb, sc, n);
                    esc_keeps_contains(sc, sd, n);
                } else if mv_e(cond, n) {
                    assert(sb.esc.contains(n));
                    esc_keeps_contains(sb, sc, n);
                    esc_keeps_contains(sc, sd, n);
                } else if mv_list(step, n) {
                    assert(sc.esc.contains(n));
                    esc_keeps_contains(sc, sd, n);
                } else {
                    assert(mv_list(body, n));
                    assert(sd.esc.contains(n));
                }
            };
        }
        S::Ret(o) => {
            match o {
                Some(e) => {
                    mark_esc_e_ok(e, st);
                    assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                        assert(mv_e(e, n));
                    };
                }
                None => {
                    assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                    };
                }
            }
        }
        S::Pipeline(stages) => {
            mark_esc_stages_ok(stages, st);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                assert(mv_stages(stages, n));
            };
        }
        S::Case { disc, bodies } => {
            let sa = mark_esc_e(disc, st);
            let sb = mark_esc_stages(bodies, sa);
            mark_esc_e_ok(disc, st);
            mark_esc_stages_ok(bodies, sa);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if mv_e(disc, n) {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                } else {
                    assert(mv_stages(bodies, n));
                    assert(sb.esc.contains(n));
                }
            };
        }
        S::Redirect { inner, targets } => {
            let sa = mark_esc_list(inner, st);
            let sb = mark_esc_es(targets, sa);
            mark_esc_list_ok(inner, st);
            mark_esc_es_ok(targets, sa);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if mv_list(inner, n) {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                } else {
                    assert(mv_es(targets, n));
                    assert(sb.esc.contains(n));
                }
            };
        }
        S::Function { name, body } => {
            let sa = mark_esc(st, name);
            let sb = mark_esc_list(body, sa);
            mark_esc_ok(st, name);
            mark_esc_list_ok(body, sa);
            keeps_trans(st, sa, sb);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                if n == name {
                    assert(sa.esc.contains(n));
                    esc_keeps_contains(sa, sb, n);
                } else {
                    assert(mv_list(body, n));
                    assert(sb.esc.contains(n));
                }
            };
        }
        S::Fork(body) => {
            mark_esc_list_ok(body, st);
            assert forall|n: Name| mv_s(s, n) implies mark_esc_s(s, st).esc.contains(n) by {
                assert(mv_list(body, n));
            };
        }
    }
}

proof fn mark_esc_list_ok(list: Seq<S>, st: St)
    requires log_ok(st),
    ensures
        log_ok(mark_esc_list(list, st)),
        forall|n: Name| mv_list(list, n) ==> mark_esc_list(list, st).esc.contains(n),
        keeps(st, mark_esc_list(list, st)),
    decreases list,
{
    if list.len() == 0 {
        assert forall|n: Name| mv_list(list, n) implies mark_esc_list(list, st).esc.contains(n) by {
        };
    } else {
        let sa = mark_esc_s(list[0], st);
        let sb = mark_esc_list(list.drop_first(), sa);
        mark_esc_s_ok(list[0], st);
        mark_esc_list_ok(list.drop_first(), sa);
        keeps_trans(st, sa, sb);
        assert forall|n: Name| mv_list(list, n) implies mark_esc_list(list, st).esc.contains(n) by {
            if mv_s(list[0], n) {
                assert(sa.esc.contains(n));
                esc_keeps_contains(sa, sb, n);
            } else {
                assert(mv_list(list.drop_first(), n));
            }
        };
    }
}

proof fn esc_list_true_eq_occ(list: Seq<S>, n: Name)
    ensures esc_list(list, n, true) == occ_list(list, n),
    decreases list,
{
    if list.len() == 0 {
        assert(esc_list(list, n, true) == false);
        assert(occ_list(list, n) == false);
    } else {
        assert(esc_s(list[0], n, true) == occ_s(list[0], n));
        esc_list_true_eq_occ(list.drop_first(), n);
        assert(esc_list(list, n, true) == (esc_s(list[0], n, true) || esc_list(list.drop_first(), n, true)));
        assert(occ_list(list, n) == (occ_s(list[0], n) || occ_list(list.drop_first(), n)));
    }
}

proof fn cl_sa_list_implies_esc_list_false(list: Seq<S>, n: Name)
    ensures (cl_list(list, n) || sa_list(list, n)) ==> esc_list(list, n, false),
    decreases list,
{
    if cl_list(list, n) || sa_list(list, n) {
        if list.len() == 0 {
        } else if cl_s(list[0], n) || sa_s(list[0], n) {
            assert(esc_s(list[0], n, false));
            assert(esc_list(list, n, false));
        } else {
            assert(cl_list(list.drop_first(), n) || sa_list(list.drop_first(), n));
            cl_sa_list_implies_esc_list_false(list.drop_first(), n);
            assert(esc_list(list.drop_first(), n, false));
            assert(esc_list(list, n, false));
        }
    }
}

proof fn occ_list_esc_list_true(list: Seq<S>, n: Name)
    ensures occ_list(list, n) ==> esc_list(list, n, true),
    decreases list,
{
    if occ_list(list, n) {
        if list.len() == 0 {
        } else {
            if occ_s(list[0], n) {
                assert(esc_s(list[0], n, true));
                assert(esc_list(list, n, true));
            } else {
                assert(occ_list(list.drop_first(), n));
                occ_list_esc_list_true(list.drop_first(), n);
                assert(esc_list(list.drop_first(), n, true));
                assert(esc_list(list, n, true));
            }
        }
    }
}

proof fn walk_expr_ok(e: E, st: St, p: nat, ic: bool)
    requires log_ok(st),
    ensures
        log_ok(walk_expr(e, st, p, ic)),
        forall|n: Name| occ_e(e, n) ==> walk_expr(e, st, p, ic).m.contains_key(n),
        forall|n: Name| esc_e(e, n, ic) ==> walk_expr(e, st, p, ic).esc.contains(n),
        keeps(st, walk_expr(e, st, p, ic)),
    decreases e,
{
    match e {
        E::Var(m) => {
            touch_ok(st, m, p, ic);
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                assert(n == m);
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                if ic {
                    assert(n == m);
                }
            };
        }
        E::StrLit(_) | E::Lit => {
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
            };
        }
        E::Index { var, key } => {
            touch_ok(st, var, p, ic);
            walk_expr_ok(*key, touch(st, var, p, ic), p, ic);
            keeps_trans(st, touch(st, var, p, ic),
                walk_expr(*key, touch(st, var, p, ic), p, ic));
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                if n == var {
                    assert(touch(st, var, p, ic).m.contains_key(n));
                    m_keeps_contains(touch(st, var, p, ic),
                        walk_expr(*key, touch(st, var, p, ic), p, ic), n);
                } else {
                    assert(occ_e(*key, n));
                    assert(walk_expr(*key, touch(st, var, p, ic), p, ic).m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                if ic {
                    if n == var {
                        assert(touch(st, var, p, ic).esc.contains(n));
                        esc_keeps_contains(touch(st, var, p, ic),
                            walk_expr(*key, touch(st, var, p, ic), p, ic), n);
                    } else {
                        assert(occ_e(*key, n));
                        assert(esc_e(*key, n, ic));
                        assert(walk_expr(*key, touch(st, var, p, ic), p, ic).esc.contains(n));
                    }
                } else {
                    assert(esc_e(*key, n, ic));
                    assert(walk_expr(*key, touch(st, var, p, ic), p, ic).esc.contains(n));
                }
            };
        }
        E::Bin(a, b) => {
            walk_expr_ok(*a, st, p, ic);
            walk_expr_ok(*b, walk_expr(*a, st, p, ic), p, ic);
            keeps_trans(st, walk_expr(*a, st, p, ic),
                walk_expr(*b, walk_expr(*a, st, p, ic), p, ic));
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                if occ_e(*a, n) {
                    assert(walk_expr(*a, st, p, ic).m.contains_key(n));
                    m_keeps_contains(walk_expr(*a, st, p, ic),
                        walk_expr(*b, walk_expr(*a, st, p, ic), p, ic), n);
                } else {
                    assert(occ_e(*b, n));
                    assert(walk_expr(*b, walk_expr(*a, st, p, ic), p, ic).m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                if esc_e(*a, n, ic) {
                    assert(walk_expr(*a, st, p, ic).esc.contains(n));
                    esc_keeps_contains(walk_expr(*a, st, p, ic),
                        walk_expr(*b, walk_expr(*a, st, p, ic), p, ic), n);
                } else {
                    assert(esc_e(*b, n, ic));
                    assert(walk_expr(*b, walk_expr(*a, st, p, ic), p, ic).esc.contains(n));
                }
            };
        }
        E::Call(op, args) => {
            match op {
                Op::GetVar => {
                    match first_name(args) {
                        Some(m) => {
                            touch_ok(st, m, p, ic);
                            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                                assert(n == m);
                            };
                            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                                if ic {
                                    assert(n == m);
                                }
                            };
                        }
                        None => {
                            walk_es_ok(args, st, p, ic);
                            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                                assert(occ_es(args, n));
                            };
                            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                                assert(esc_es(args, n, ic));
                            };
                        }
                    }
                }
                Op::SetVar => {
                    match first_name(args) {
                        Some(m) => {
                            touch_ok(st, m, p, ic);
                            if args.len() > 1 {
                                walk_expr_ok(args[1], touch(st, m, p, ic), p, ic);
                                keeps_trans(st, touch(st, m, p, ic),
                                    walk_expr(args[1], touch(st, m, p, ic), p, ic));
                            }
                            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                                if n == m {
                                    assert(touch(st, m, p, ic).m.contains_key(n));
                                    if args.len() > 1 {
                                        m_keeps_contains(touch(st, m, p, ic),
                                            walk_expr(args[1], touch(st, m, p, ic), p, ic), n);
                                    }
                                } else {
                                    assert(args.len() > 1 && occ_e(args[1], n));
                                    assert(walk_expr(args[1], touch(st, m, p, ic), p, ic).m.contains_key(n));
                                }
                            };
                            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                                if ic && n == m {
                                    assert(touch(st, m, p, ic).esc.contains(n));
                                    if args.len() > 1 {
                                        esc_keeps_contains(touch(st, m, p, ic),
                                            walk_expr(args[1], touch(st, m, p, ic), p, ic), n);
                                    }
                                } else {
                                    assert(args.len() > 1 && esc_e(args[1], n, ic));
                                    assert(walk_expr(args[1], touch(st, m, p, ic), p, ic).esc.contains(n));
                                }
                            };
                        }
                        None => {
                            walk_es_ok(args, st, p, ic);
                            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                                assert(occ_es(args, n));
                            };
                            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                                assert(esc_es(args, n, ic));
                            };
                        }
                    }
                }
                Op::SetArray => {
                    match first_name(args) {
                        Some(m) => {
                            let s1 = touch(st, m, p, ic);
                            let s2 = mark_esc(s1, m);
                            touch_ok(st, m, p, ic);
                            mark_esc_ok(s1, m);
                            if args.len() > 1 {
                                walk_es_ok(args.drop_first(), s2, p, ic);
                                keeps_trans(st, s1, s2);
                                keeps_trans(st, s2,
                                    walk_es(args.drop_first(), s2, p, ic));
                            }
                            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                                if n == m {
                                    assert(s1.m.contains_key(n));
                                    if args.len() > 1 {
                                        m_keeps_contains(s1, s2, n);
                                        m_keeps_contains(s2, walk_es(args.drop_first(), s2, p, ic), n);
                                    }
                                } else {
                                    assert(args.len() > 1 && occ_es(args.drop_first(), n));
                                    assert(walk_es(args.drop_first(), s2, p, ic).m.contains_key(n));
                                }
                            };
                            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                                if n == m {
                                    assert(s2.esc.contains(n));
                                    if args.len() > 1 {
                                        esc_keeps_contains(s2, walk_es(args.drop_first(), s2, p, ic), n);
                                    }
                                } else {
                                    assert(args.len() > 1 && esc_es(args.drop_first(), n, ic));
                                    assert(walk_es(args.drop_first(), s2, p, ic).esc.contains(n));
                                }
                            };
                        }
                        None => {
                            walk_es_ok(args, st, p, ic);
                            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                                assert(occ_es(args, n));
                            };
                            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                                assert(esc_es(args, n, ic));
                            };
                        }
                    }
                }
                Op::Define | Op::FnCall | Op::Other => {
                    walk_es_ok(args, st, p, ic);
                    assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                        assert(occ_es(args, n));
                    };
                    assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                        assert(esc_es(args, n, ic));
                    };
                }
            }
        }
        E::Arrow(body) => {
            walk_stmts_ok(body, st, p, true);
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                assert(occ_list(body, n));
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                assert(occ_list(body, n));
                occ_list_esc_list_true(body, n);
                assert(esc_list(body, n, true));
            };
        }
        E::Array(items) => {
            walk_es_ok(items, st, p, ic);
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                assert(occ_es(items, n));
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                assert(esc_es(items, n, ic));
            };
        }
        E::Ternary(c, t, f) => {
            walk_expr_ok(*c, st, p, ic);
            walk_expr_ok(*t, walk_expr(*c, st, p, ic), p, ic);
            walk_expr_ok(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic);
            keeps_trans(st, walk_expr(*c, st, p, ic),
                walk_expr(*t, walk_expr(*c, st, p, ic), p, ic));
            keeps_trans(st, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic),
                walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic));
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                if occ_e(*c, n) {
                    assert(walk_expr(*c, st, p, ic).m.contains_key(n));
                    m_keeps_contains(walk_expr(*c, st, p, ic),
                        walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), n);
                    m_keeps_contains(walk_expr(*t, walk_expr(*c, st, p, ic), p, ic),
                        walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic), n);
                } else if occ_e(*t, n) {
                    assert(walk_expr(*t, walk_expr(*c, st, p, ic), p, ic).m.contains_key(n));
                    m_keeps_contains(walk_expr(*t, walk_expr(*c, st, p, ic), p, ic),
                        walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic), n);
                } else {
                    assert(occ_e(*f, n));
                    assert(walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic).m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                if esc_e(*c, n, ic) {
                    assert(walk_expr(*c, st, p, ic).esc.contains(n));
                    esc_keeps_contains(walk_expr(*c, st, p, ic),
                        walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), n);
                    esc_keeps_contains(walk_expr(*t, walk_expr(*c, st, p, ic), p, ic),
                        walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic), n);
                } else if esc_e(*t, n, ic) {
                    assert(walk_expr(*t, walk_expr(*c, st, p, ic), p, ic).esc.contains(n));
                    esc_keeps_contains(walk_expr(*t, walk_expr(*c, st, p, ic), p, ic),
                        walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic), n);
                } else {
                    assert(esc_e(*f, n, ic));
                    assert(walk_expr(*f, walk_expr(*t, walk_expr(*c, st, p, ic), p, ic), p, ic).esc.contains(n));
                }
            };
        }
        E::Splice(x) => {
            walk_expr_ok(*x, st, p, ic);
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                assert(occ_e(*x, n));
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                assert(esc_e(*x, n, ic));
            };
        }
        E::Capture(x) => {
            walk_expr_ok(*x, st, p, ic);
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                assert(occ_e(*x, n));
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                assert(esc_e(*x, n, ic));
            };
        }
        E::ArithAssign(v) => {
            touch_ok(st, v, p, ic);
            assert forall|n: Name| occ_e(e, n) implies walk_expr(e, st, p, ic).m.contains_key(n) by {
                assert(n == v);
            };
            assert forall|n: Name| esc_e(e, n, ic) implies walk_expr(e, st, p, ic).esc.contains(n) by {
                if ic {
                    assert(n == v);
                }
            };
        }
    }
}

proof fn walk_es_ok(es: Seq<E>, st: St, p: nat, ic: bool)
    requires log_ok(st),
    ensures
        log_ok(walk_es(es, st, p, ic)),
        forall|n: Name| occ_es(es, n) ==> walk_es(es, st, p, ic).m.contains_key(n),
        forall|n: Name| esc_es(es, n, ic) ==> walk_es(es, st, p, ic).esc.contains(n),
        keeps(st, walk_es(es, st, p, ic)),
    decreases es,
{
    if es.len() == 0 {
        assert forall|n: Name| occ_es(es, n) implies walk_es(es, st, p, ic).m.contains_key(n) by {
        };
        assert forall|n: Name| esc_es(es, n, ic) implies walk_es(es, st, p, ic).esc.contains(n) by {
        };
    } else {
        walk_expr_ok(es[0], st, p, ic);
        let sA = walk_expr(es[0], st, p, ic);
        walk_es_ok(es.drop_first(), sA, p, ic);
        keeps_trans(st, sA, walk_es(es.drop_first(), sA, p, ic));
        assert forall|n: Name| occ_es(es, n) implies walk_es(es, st, p, ic).m.contains_key(n) by {
            if occ_e(es[0], n) {
                assert(sA.m.contains_key(n));
                m_keeps_contains(sA, walk_es(es.drop_first(), sA, p, ic), n);
            } else {
                assert(occ_es(es.drop_first(), n));
                assert(walk_es(es.drop_first(), sA, p, ic).m.contains_key(n));
            }
        };
        assert forall|n: Name| esc_es(es, n, ic) implies walk_es(es, st, p, ic).esc.contains(n) by {
            if esc_e(es[0], n, ic) {
                assert(sA.esc.contains(n));
                esc_keeps_contains(sA, walk_es(es.drop_first(), sA, p, ic), n);
            } else {
                assert(esc_es(es.drop_first(), n, ic));
                assert(walk_es(es.drop_first(), sA, p, ic).esc.contains(n));
            }
        };
    }
}


proof fn walk_elsifs_ok(eifs: Seq<(E, Seq<S>)>, prev: W, p: nat, ic: bool)
    requires log_ok(prev.st),
    ensures
        log_ok(walk_elsifs(eifs, prev, p, ic).st),
        forall|n: Name| occ_eifs(eifs, n) ==> walk_elsifs(eifs, prev, p, ic).st.m.contains_key(n),
        forall|n: Name| esc_eifs(eifs, n, ic) ==> walk_elsifs(eifs, prev, p, ic).st.esc.contains(n),
        keeps(prev.st, walk_elsifs(eifs, prev, p, ic).st),
        walk_elsifs(eifs, prev, p, ic).pos >= prev.pos,
    decreases eifs,
{
    if eifs.len() == 0 {
        assert forall|n: Name| occ_eifs(eifs, n) implies walk_elsifs(eifs, prev, p, ic).st.m.contains_key(n) by {
        };
        assert forall|n: Name| esc_eifs(eifs, n, ic) implies walk_elsifs(eifs, prev, p, ic).st.esc.contains(n) by {
        };
    } else {
        walk_expr_ok(eifs[0].0, prev.st, p, ic);
        let sA = walk_expr(eifs[0].0, prev.st, p, ic);
        walk_stmts_ok(eifs[0].1, sA, prev.pos, ic);
        let w1 = walk_stmts(eifs[0].1, sA, prev.pos, ic);
        walk_elsifs_ok(eifs.drop_first(), w1, p, ic);
        let r = walk_elsifs(eifs.drop_first(), w1, p, ic);
        keeps_trans(prev.st, sA, w1.st);
        keeps_trans(prev.st, w1.st, r.st);
        assert forall|n: Name| occ_eifs(eifs, n) implies r.st.m.contains_key(n) by {
            if occ_e(eifs[0].0, n) {
                assert(sA.m.contains_key(n));
                m_keeps_contains(sA, w1.st, n);
                m_keeps_contains(w1.st, r.st, n);
            } else if occ_list(eifs[0].1, n) {
                assert(w1.st.m.contains_key(n));
                m_keeps_contains(w1.st, r.st, n);
            } else {
                assert(occ_eifs(eifs.drop_first(), n));
                assert(r.st.m.contains_key(n));
            }
        };
        assert forall|n: Name| esc_eifs(eifs, n, ic) implies r.st.esc.contains(n) by {
            if esc_e(eifs[0].0, n, ic) {
                assert(sA.esc.contains(n));
                esc_keeps_contains(sA, w1.st, n);
                esc_keeps_contains(w1.st, r.st, n);
            } else if esc_list(eifs[0].1, n, ic) {
                assert(w1.st.esc.contains(n));
                esc_keeps_contains(w1.st, r.st, n);
            } else {
                if ic {
                    assert(ic == true);
                    assert(esc_e(eifs[0].0, n, ic) == occ_e(eifs[0].0, n));
                    esc_list_true_eq_occ(eifs[0].1, n);
                    assert(esc_list(eifs[0].1, n, ic) == occ_list(eifs[0].1, n));
                    assert(!occ_e(eifs[0].0, n));
                    assert(!occ_list(eifs[0].1, n));
                    assert(occ_eifs(eifs, n));
                    assert(occ_eifs(eifs, n) == (occ_e(eifs[0].0, n) || occ_list(eifs[0].1, n) || occ_eifs(eifs.drop_first(), n)));
                    assert(occ_eifs(eifs.drop_first(), n));
                    assert(esc_eifs(eifs.drop_first(), n, ic));
                } else {
                    assert(ic == false);
                    assert(esc_e(eifs[0].0, n, ic) == (cl_e(eifs[0].0, n) || sa_e(eifs[0].0, n)));
                    cl_sa_list_implies_esc_list_false(eifs[0].1, n);
                    assert(esc_list(eifs[0].1, n, ic) == esc_list(eifs[0].1, n, false));
                    assert(!cl_list(eifs[0].1, n) && !sa_list(eifs[0].1, n));
                    assert(esc_eifs(eifs, n, ic) == (cl_eifs(eifs, n) || sa_eifs(eifs, n)));
                    assert(cl_eifs(eifs, n) == (cl_e(eifs[0].0, n) || cl_list(eifs[0].1, n) || cl_eifs(eifs.drop_first(), n)));
                    assert(sa_eifs(eifs, n) == (sa_e(eifs[0].0, n) || sa_list(eifs[0].1, n) || sa_eifs(eifs.drop_first(), n)));
                    assert(cl_eifs(eifs.drop_first(), n) || sa_eifs(eifs.drop_first(), n));
                    assert(esc_eifs(eifs.drop_first(), n, ic));
                }
                assert(r.st.esc.contains(n));
            }
        };
    }
}


proof fn walk_stages_ok(stages: Seq<Seq<S>>, prev: W, ic: bool)
    requires log_ok(prev.st),
    ensures
        log_ok(walk_stages(stages, prev, ic).st),
        forall|n: Name| occ_stages(stages, n) ==> walk_stages(stages, prev, ic).st.m.contains_key(n),
        forall|n: Name| esc_stages(stages, n, ic) ==> walk_stages(stages, prev, ic).st.esc.contains(n),
        keeps(prev.st, walk_stages(stages, prev, ic).st),
        walk_stages(stages, prev, ic).pos >= prev.pos,
    decreases stages,
{
    if stages.len() == 0 {
        assert forall|n: Name| occ_stages(stages, n) implies walk_stages(stages, prev, ic).st.m.contains_key(n) by {
        };
        assert forall|n: Name| esc_stages(stages, n, ic) implies walk_stages(stages, prev, ic).st.esc.contains(n) by {
        };
    } else {
        walk_stmts_ok(stages[0], prev.st, prev.pos, ic);
        let w1 = walk_stmts(stages[0], prev.st, prev.pos, ic);
        walk_stages_ok(stages.drop_first(), w1, ic);
        let r = walk_stages(stages.drop_first(), w1, ic);
        keeps_trans(prev.st, w1.st, r.st);
        assert forall|n: Name| occ_stages(stages, n) implies r.st.m.contains_key(n) by {
            if occ_list(stages[0], n) {
                assert(w1.st.m.contains_key(n));
                m_keeps_contains(w1.st, r.st, n);
            } else {
                assert(occ_stages(stages.drop_first(), n));
                assert(r.st.m.contains_key(n));
            }
        };
        assert forall|n: Name| esc_stages(stages, n, ic) implies r.st.esc.contains(n) by {
            if esc_list(stages[0], n, ic) {
                assert(w1.st.esc.contains(n));
                esc_keeps_contains(w1.st, r.st, n);
            } else {
                if ic {
                    assert(ic == true);
                    esc_list_true_eq_occ(stages[0], n);
                    assert(esc_list(stages[0], n, ic) == occ_list(stages[0], n));
                    assert(!occ_list(stages[0], n));
                    assert(occ_stages(stages, n));
                    assert(occ_stages(stages, n) == (occ_list(stages[0], n) || occ_stages(stages.drop_first(), n)));
                    assert(occ_stages(stages.drop_first(), n));
                    assert(esc_stages(stages.drop_first(), n, ic));
                } else {
                    assert(ic == false);
                    cl_sa_list_implies_esc_list_false(stages[0], n);
                    assert(esc_list(stages[0], n, ic) == esc_list(stages[0], n, false));
                    assert(!cl_list(stages[0], n) && !sa_list(stages[0], n));
                    assert(esc_stages(stages, n, ic) == (cl_stages(stages, n) || sa_stages(stages, n)));
                    assert(cl_stages(stages, n) == (cl_list(stages[0], n) || cl_stages(stages.drop_first(), n)));
                    assert(sa_stages(stages, n) == (sa_list(stages[0], n) || sa_stages(stages.drop_first(), n)));
                    assert(cl_stages(stages.drop_first(), n) || sa_stages(stages.drop_first(), n));
                    assert(esc_stages(stages.drop_first(), n, ic));
                }
                assert(r.st.esc.contains(n));
            }
        };
    }
}


proof fn walk_stmt_ok(s: S, st: St, p: nat, ic: bool)
    requires log_ok(st),
    ensures
        log_ok(walk_stmt(s, st, p, ic).st),
        forall|n: Name| occ_s(s, n) ==> walk_stmt(s, st, p, ic).st.m.contains_key(n),
        forall|n: Name| esc_s(s, n, ic) ==> walk_stmt(s, st, p, ic).st.esc.contains(n),
        keeps(st, walk_stmt(s, st, p, ic).st),
        walk_stmt(s, st, p, ic).pos >= p,
    decreases s,
{
    match s {
        S::Inert => {
            assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
            };
            assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
            };
        }
        S::Expr(e) => {
            walk_expr_ok(e, st, p, ic);
            assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
                assert(occ_e(e, n));
            };
            assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
                assert(esc_e(e, n, ic));
            };
        }
        S::Exprs(es) => {
            walk_es_ok(es, st, p, ic);
            assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
                assert(occ_es(es, n));
            };
            assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
                assert(esc_es(es, n, ic));
            };
        }
        S::Assign { target, indexed, index, rhs } => {
            let s1 = touch(st, target, p, ic);
            touch_ok(st, target, p, ic);
            if indexed {
                let s2a = mark_esc(s1, target);
                mark_esc_ok(s1, target);
                walk_es_ok(index, s2a, p, ic);
                let s2b = walk_es(index, s2a, p, ic);
                mark_esc_e_ok(rhs, s2b);
                let s2c = mark_esc_e(rhs, s2b);
                walk_expr_ok(rhs, s2c, p, ic);
                let s3 = walk_expr(rhs, s2c, p, ic);
                keeps_trans(st, s1, s2a);
                keeps_trans(st, s2a, s2b);
                keeps_trans(st, s2b, s2c);
                keeps_trans(st, s2c, s3);
                assert forall|n: Name| occ_s(s, n) implies s3.m.contains_key(n) by {
                    if n == target {
                        assert(s1.m.contains_key(n));
                        m_keeps_contains(s1, s2a, n);
                        m_keeps_contains(s2a, s2b, n);
                        m_keeps_contains(s2b, s2c, n);
                        m_keeps_contains(s2c, s3, n);
                    } else if occ_es(index, n) {
                        assert(s2b.m.contains_key(n));
                        m_keeps_contains(s2b, s2c, n);
                        m_keeps_contains(s2c, s3, n);
                    } else {
                        assert(occ_e(rhs, n));
                        assert(s3.m.contains_key(n));
                    }
                };
                assert forall|n: Name| esc_s(s, n, ic) implies s3.esc.contains(n) by {
                    if ic {
                        if n == target {
                            assert(s1.esc.contains(n));
                            esc_keeps_contains(s1, s2a, n);
                            esc_keeps_contains(s2a, s2b, n);
                            esc_keeps_contains(s2b, s2c, n);
                            esc_keeps_contains(s2c, s3, n);
                        } else if occ_es(index, n) {
                            assert(esc_es(index, n, ic));
                            assert(s2b.esc.contains(n));
                            esc_keeps_contains(s2b, s2c, n);
                            esc_keeps_contains(s2c, s3, n);
                        } else {
                            assert(occ_e(rhs, n));
                            assert(esc_e(rhs, n, ic));
                            assert(s3.esc.contains(n));
                        }
                    } else {
                        if n == target {
                            assert(s2a.esc.contains(n));
                            esc_keeps_contains(s2a, s2b, n);
                            esc_keeps_contains(s2b, s2c, n);
                            esc_keeps_contains(s2c, s3, n);
                        } else if mv_e(rhs, n) {
                            assert(s2c.esc.contains(n));
                            esc_keeps_contains(s2c, s3, n);
                        } else if esc_es(index, n, ic) {
                            assert(s2b.esc.contains(n));
                            esc_keeps_contains(s2b, s2c, n);
                            esc_keeps_contains(s2c, s3, n);
                        } else {
                            assert(esc_e(rhs, n, ic));
                            assert(s3.esc.contains(n));
                        }
                    }
                };
            } else {
                walk_expr_ok(rhs, s1, p, ic);
                let s3 = walk_expr(rhs, s1, p, ic);
                keeps_trans(st, s1, s3);
                assert forall|n: Name| occ_s(s, n) implies s3.m.contains_key(n) by {
                    if n == target {
                        assert(s1.m.contains_key(n));
                        m_keeps_contains(s1, s3, n);
                    } else {
                        assert(occ_e(rhs, n));
                        assert(s3.m.contains_key(n));
                    }
                };
                assert forall|n: Name| esc_s(s, n, ic) implies s3.esc.contains(n) by {
                    if ic && n == target {
                        assert(s1.esc.contains(n));
                        esc_keeps_contains(s1, s3, n);
                    } else {
                        assert(esc_e(rhs, n, ic));
                        assert(s3.esc.contains(n));
                    }
                };
            }
        }
        S::Declare { name, init } => {
            let s1 = touch(st, name, p, ic);
            touch_ok(st, name, p, ic);
            match init {
                Some(e) => {
                    walk_expr_ok(e, s1, p, ic);
                    let s2 = walk_expr(e, s1, p, ic);
                    keeps_trans(st, s1, s2);
                    assert forall|n: Name| occ_s(s, n) implies s2.m.contains_key(n) by {
                        if n == name {
                            assert(s1.m.contains_key(n));
                            m_keeps_contains(s1, s2, n);
                        } else {
                            assert(occ_e(e, n));
                            assert(s2.m.contains_key(n));
                        }
                    };
                    assert forall|n: Name| esc_s(s, n, ic) implies s2.esc.contains(n) by {
                        if ic && n == name {
                            assert(s1.esc.contains(n));
                            esc_keeps_contains(s1, s2, n);
                        } else {
                            assert(esc_e(e, n, ic));
                            assert(s2.esc.contains(n));
                        }
                    };
                }
                None => {
                    assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
                        assert(n == name);
                        assert(s1.m.contains_key(n));
                    };
                    assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
                        assert(ic);
                        assert(n == name);
                        assert(s1.esc.contains(n));
                    };
                }
            }
        }
        S::DeclareArray { name, elems } => {
            let s1 = mark_esc(touch(st, name, p, ic), name);
            touch_ok(st, name, p, ic);
            mark_esc_ok(touch(st, name, p, ic), name);
            walk_es_ok(elems, s1, p, ic);
            let s2 = walk_es(elems, s1, p, ic);
            mark_esc_es_ok(elems, s2);
            let s3 = mark_esc_es(elems, s2);
            keeps_trans(st, touch(st, name, p, ic), s1);
            keeps_trans(st, s1, s2);
            keeps_trans(st, s2, s3);
            assert forall|n: Name| occ_s(s, n) implies s3.m.contains_key(n) by {
                if n == name {
                    assert(touch(st, name, p, ic).m.contains_key(n));
                    m_keeps_contains(touch(st, name, p, ic), s1, n);
                    m_keeps_contains(s1, s2, n);
                    m_keeps_contains(s2, s3, n);
                } else {
                    assert(occ_es(elems, n));
                    assert(s2.m.contains_key(n));
                    m_keeps_contains(s2, s3, n);
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies s3.esc.contains(n) by {
                if n == name {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, s2, n);
                    esc_keeps_contains(s2, s3, n);
                } else if !ic && mv_es(elems, n) {
                    assert(s3.esc.contains(n));
                } else {
                    assert(esc_es(elems, n, ic));
                    assert(s2.esc.contains(n));
                    esc_keeps_contains(s2, s3, n);
                }
            };
        }
        S::If { cond, then, elsifs, els } => {
            walk_expr_ok(cond, st, p, ic);
            let s1 = walk_expr(cond, st, p, ic);
            walk_stmts_ok(then, s1, p, ic);
            let w1 = walk_stmts(then, s1, p, ic);
            walk_elsifs_ok(elsifs, w1, p, ic);
            let w2 = walk_elsifs(elsifs, w1, p, ic);
            walk_stmts_ok(els, w2.st, w2.pos, ic);
            let w3 = walk_stmts(els, w2.st, w2.pos, ic);
            keeps_trans(st, s1, w1.st);
            keeps_trans(st, w1.st, w2.st);
            keeps_trans(st, w2.st, w3.st);
            assert forall|n: Name| occ_s(s, n) implies w3.st.m.contains_key(n) by {
                if occ_e(cond, n) {
                    assert(s1.m.contains_key(n));
                    m_keeps_contains(s1, w1.st, n);
                    m_keeps_contains(w1.st, w2.st, n);
                    m_keeps_contains(w2.st, w3.st, n);
                } else if occ_list(then, n) {
                    assert(w1.st.m.contains_key(n));
                    m_keeps_contains(w1.st, w2.st, n);
                    m_keeps_contains(w2.st, w3.st, n);
                } else if occ_eifs(elsifs, n) {
                    assert(w2.st.m.contains_key(n));
                    m_keeps_contains(w2.st, w3.st, n);
                } else {
                    assert(occ_list(els, n));
                    assert(w3.st.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies w3.st.esc.contains(n) by {
                if esc_e(cond, n, ic) {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, w1.st, n);
                    esc_keeps_contains(w1.st, w2.st, n);
                    esc_keeps_contains(w2.st, w3.st, n);
                } else if esc_list(then, n, ic) {
                    assert(w1.st.esc.contains(n));
                    esc_keeps_contains(w1.st, w2.st, n);
                    esc_keeps_contains(w2.st, w3.st, n);
                } else if esc_eifs(elsifs, n, ic) {
                    assert(w2.st.esc.contains(n));
                    esc_keeps_contains(w2.st, w3.st, n);
                } else {
                    if ic {
                        assert(ic == true);
                        assert(esc_e(cond, n, ic) == occ_e(cond, n));
                        assert(esc_eifs(elsifs, n, ic) == occ_eifs(elsifs, n));
                        assert(esc_s(s, n, ic) == occ_s(s, n));
                        esc_list_true_eq_occ(then, n);
                        assert(esc_list(then, n, ic) == occ_list(then, n));
                        assert(!occ_e(cond, n));
                        assert(!occ_list(then, n));
                        assert(!occ_eifs(elsifs, n));
                        assert(occ_s(s, n));
                        assert(occ_list(els, n));
                        occ_list_esc_list_true(els, n);
                        assert(esc_list(els, n, ic));
                    } else {
                        assert(ic == false);
                        assert(static_s(s, n) == false);
                        assert(esc_e(cond, n, ic) == (cl_e(cond, n) || sa_e(cond, n)));
                        assert(esc_eifs(elsifs, n, ic) == (cl_eifs(elsifs, n) || sa_eifs(elsifs, n)));
                        assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                        cl_sa_list_implies_esc_list_false(then, n);
                        assert(esc_list(then, n, ic) == esc_list(then, n, false));
                        assert(!cl_list(then, n) && !sa_list(then, n));
                        assert(cl_s(s, n) == (cl_e(cond, n) || cl_list(then, n) || cl_eifs(elsifs, n) || cl_list(els, n)));
                        assert(sa_s(s, n) == (sa_e(cond, n) || sa_list(then, n) || sa_eifs(elsifs, n) || sa_list(els, n)));
                        assert(cl_list(els, n) || sa_list(els, n));
                        cl_sa_list_implies_esc_list_false(els, n);
                        assert(esc_list(els, n, ic) == esc_list(els, n, false));
                        assert(esc_list(els, n, ic));
                    }
                    assert(w3.st.esc.contains(n));
                }
            };
        }
        S::For { var, iter, body } => {
            let s1 = touch(st, var, p, ic);
            touch_ok(st, var, p, ic);
            walk_expr_ok(iter, s1, p, ic);
            let s2 = walk_expr(iter, s1, p, ic);
            walk_stmts_ok(body, s2, p, ic);
            let w = walk_stmts(body, s2, p, ic);
            keeps_trans(st, s1, s2);
            keeps_trans(st, s2, w.st);
            assert forall|n: Name| occ_s(s, n) implies w.st.m.contains_key(n) by {
                if n == var {
                    assert(s1.m.contains_key(n));
                    m_keeps_contains(s1, s2, n);
                    m_keeps_contains(s2, w.st, n);
                } else if occ_e(iter, n) {
                    assert(s2.m.contains_key(n));
                    m_keeps_contains(s2, w.st, n);
                } else {
                    assert(occ_list(body, n));
                    assert(w.st.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies w.st.esc.contains(n) by {
                if ic && n == var {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, s2, n);
                    esc_keeps_contains(s2, w.st, n);
                } else if esc_e(iter, n, ic) {
                    assert(s2.esc.contains(n));
                    esc_keeps_contains(s2, w.st, n);
                } else {
                    if ic {
                        assert(ic == true);
                        assert(esc_e(iter, n, ic) == occ_e(iter, n));
                        assert(esc_s(s, n, ic) == occ_s(s, n));
                        assert(!occ_e(iter, n));
                        assert(occ_s(s, n));
                        assert(occ_list(body, n));
                        occ_list_esc_list_true(body, n);
                        assert(esc_list(body, n, ic));
                    } else {
                        assert(ic == false);
                        assert(static_s(s, n) == false);
                        assert(esc_e(iter, n, ic) == (cl_e(iter, n) || sa_e(iter, n)));
                        assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                        assert(cl_s(s, n) == (cl_e(iter, n) || cl_list(body, n)));
                        assert(sa_s(s, n) == (sa_e(iter, n) || sa_list(body, n)));
                        assert(cl_list(body, n) || sa_list(body, n));
                        cl_sa_list_implies_esc_list_false(body, n);
                        assert(esc_list(body, n, ic) == esc_list(body, n, false));
                        assert(esc_list(body, n, ic));
                    }
                    assert(w.st.esc.contains(n));
                }
            };
        }
        S::While { cond, body } => {
            walk_expr_ok(cond, st, p, ic);
            let s1 = walk_expr(cond, st, p, ic);
            walk_stmts_ok(body, s1, p, ic);
            let w = walk_stmts(body, s1, p, ic);
            keeps_trans(st, s1, w.st);
            assert forall|n: Name| occ_s(s, n) implies w.st.m.contains_key(n) by {
                if occ_e(cond, n) {
                    assert(s1.m.contains_key(n));
                    m_keeps_contains(s1, w.st, n);
                } else {
                    assert(occ_list(body, n));
                    assert(w.st.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies w.st.esc.contains(n) by {
                if esc_e(cond, n, ic) {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, w.st, n);
                } else {
                    if ic {
                        assert(ic == true);
                        assert(esc_e(cond, n, ic) == occ_e(cond, n));
                        assert(esc_s(s, n, ic) == occ_s(s, n));
                        assert(!occ_e(cond, n));
                        assert(occ_s(s, n));
                        assert(occ_list(body, n));
                        occ_list_esc_list_true(body, n);
                        assert(esc_list(body, n, ic));
                    } else {
                        assert(ic == false);
                        assert(static_s(s, n) == false);
                        assert(esc_e(cond, n, ic) == (cl_e(cond, n) || sa_e(cond, n)));
                        assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                        assert(cl_s(s, n) == (cl_e(cond, n) || cl_list(body, n)));
                        assert(sa_s(s, n) == (sa_e(cond, n) || sa_list(body, n)));
                        assert(cl_list(body, n) || sa_list(body, n));
                        cl_sa_list_implies_esc_list_false(body, n);
                        assert(esc_list(body, n, ic) == esc_list(body, n, false));
                        assert(esc_list(body, n, ic));
                    }
                    assert(w.st.esc.contains(n));
                }
            };
        }
        S::ForInit { init, cond, step, body } => {
            walk_stmts_ok(init, st, p, ic);
            let w1 = walk_stmts(init, st, p, ic);
            walk_expr_ok(cond, w1.st, p, ic);
            let s1 = walk_expr(cond, w1.st, p, ic);
            walk_stmts_ok(step, s1, w1.pos, ic);
            let w2 = walk_stmts(step, s1, w1.pos, ic);
            walk_stmts_ok(body, w2.st, w2.pos, ic);
            let w3 = walk_stmts(body, w2.st, w2.pos, ic);
            keeps_trans(st, w1.st, s1);
            keeps_trans(st, s1, w2.st);
            keeps_trans(st, w2.st, w3.st);
            assert forall|n: Name| occ_s(s, n) implies w3.st.m.contains_key(n) by {
                if occ_list(init, n) {
                    assert(w1.st.m.contains_key(n));
                    m_keeps_contains(w1.st, s1, n);
                    m_keeps_contains(s1, w2.st, n);
                    m_keeps_contains(w2.st, w3.st, n);
                } else if occ_e(cond, n) {
                    assert(s1.m.contains_key(n));
                    m_keeps_contains(s1, w2.st, n);
                    m_keeps_contains(w2.st, w3.st, n);
                } else if occ_list(step, n) {
                    assert(w2.st.m.contains_key(n));
                    m_keeps_contains(w2.st, w3.st, n);
                } else {
                    assert(occ_list(body, n));
                    assert(w3.st.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies w3.st.esc.contains(n) by {
                if esc_list(init, n, ic) {
                    assert(w1.st.esc.contains(n));
                    esc_keeps_contains(w1.st, s1, n);
                    esc_keeps_contains(s1, w2.st, n);
                    esc_keeps_contains(w2.st, w3.st, n);
                } else if esc_e(cond, n, ic) {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, w2.st, n);
                    esc_keeps_contains(w2.st, w3.st, n);
                } else if esc_list(step, n, ic) {
                    assert(w2.st.esc.contains(n));
                    esc_keeps_contains(w2.st, w3.st, n);
                } else {
                    if ic {
                        assert(ic == true);
                        assert(esc_e(cond, n, ic) == occ_e(cond, n));
                        assert(esc_s(s, n, ic) == occ_s(s, n));
                        esc_list_true_eq_occ(init, n);
                        esc_list_true_eq_occ(step, n);
                        assert(esc_list(init, n, ic) == occ_list(init, n));
                        assert(esc_list(step, n, ic) == occ_list(step, n));
                        assert(!occ_list(init, n));
                        assert(!occ_e(cond, n));
                        assert(!occ_list(step, n));
                        assert(occ_s(s, n));
                        assert(occ_list(body, n));
                        occ_list_esc_list_true(body, n);
                        assert(esc_list(body, n, ic));
                    } else {
                        assert(ic == false);
                        assert(static_s(s, n) == false);
                        assert(esc_e(cond, n, ic) == (cl_e(cond, n) || sa_e(cond, n)));
                        assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                        cl_sa_list_implies_esc_list_false(init, n);
                        cl_sa_list_implies_esc_list_false(step, n);
                        assert(esc_list(init, n, ic) == esc_list(init, n, false));
                        assert(esc_list(step, n, ic) == esc_list(step, n, false));
                        assert(!cl_list(init, n) && !sa_list(init, n));
                        assert(!cl_list(step, n) && !sa_list(step, n));
                        assert(cl_s(s, n) == (cl_list(init, n) || cl_e(cond, n) || cl_list(step, n) || cl_list(body, n)));
                        assert(sa_s(s, n) == (sa_list(init, n) || sa_e(cond, n) || sa_list(step, n) || sa_list(body, n)));
                        assert(cl_list(body, n) || sa_list(body, n));
                        cl_sa_list_implies_esc_list_false(body, n);
                        assert(esc_list(body, n, ic) == esc_list(body, n, false));
                        assert(esc_list(body, n, ic));
                    }
                    assert(w3.st.esc.contains(n));
                }
            };
        }
        S::Ret(o) => {
            match o {
                Some(e) => {
                    walk_expr_ok(e, st, p, ic);
                    let s1 = walk_expr(e, st, p, ic);
                    mark_esc_e_ok(e, s1);
                    let s2 = mark_esc_e(e, s1);
                    keeps_trans(st, s1, s2);
                    assert forall|n: Name| occ_s(s, n) implies s2.m.contains_key(n) by {
                        assert(occ_e(e, n));
                        assert(s1.m.contains_key(n));
                        m_keeps_contains(s1, s2, n);
                    };
                    assert forall|n: Name| esc_s(s, n, ic) implies s2.esc.contains(n) by {
                        if esc_e(e, n, ic) {
                            assert(s1.esc.contains(n));
                            esc_keeps_contains(s1, s2, n);
                        } else {
                            assert(mv_e(e, n));
                            assert(s2.esc.contains(n));
                        }
                    };
                }
                None => {
                    assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
                    };
                    assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
                    };
                }
            }
        }
        S::Pipeline(stages) => {
            walk_stages_ok(stages, W { st, pos: p }, ic);
            assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
                assert(occ_stages(stages, n));
            };
            assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
                assert(esc_stages(stages, n, ic));
            };
        }
        S::Case { disc, bodies } => {
            walk_expr_ok(disc, st, p, ic);
            let s1 = walk_expr(disc, st, p, ic);
            walk_stages_ok(bodies, W { st: s1, pos: p }, ic);
            let w = walk_stages(bodies, W { st: s1, pos: p }, ic);
            keeps_trans(st, s1, w.st);
            assert forall|n: Name| occ_s(s, n) implies w.st.m.contains_key(n) by {
                if occ_e(disc, n) {
                    assert(s1.m.contains_key(n));
                    m_keeps_contains(s1, w.st, n);
                } else {
                    assert(occ_stages(bodies, n));
                    assert(w.st.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies w.st.esc.contains(n) by {
                if esc_e(disc, n, ic) {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, w.st, n);
                } else {
                    assert(esc_stages(bodies, n, ic));
                    assert(w.st.esc.contains(n));
                }
            };
        }
        S::Redirect { inner, targets } => {
            walk_stmts_ok(inner, st, p, ic);
            let w = walk_stmts(inner, st, p, ic);
            walk_es_ok(targets, w.st, p, ic);
            let s1 = walk_es(targets, w.st, p, ic);
            keeps_trans(st, w.st, s1);
            assert forall|n: Name| occ_s(s, n) implies s1.m.contains_key(n) by {
                if occ_list(inner, n) {
                    assert(w.st.m.contains_key(n));
                    m_keeps_contains(w.st, s1, n);
                } else {
                    assert(occ_es(targets, n));
                    assert(s1.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies s1.esc.contains(n) by {
                if esc_list(inner, n, ic) {
                    assert(w.st.esc.contains(n));
                    esc_keeps_contains(w.st, s1, n);
                } else {
                    if ic {
                        assert(ic == true);
                        esc_list_true_eq_occ(inner, n);
                        assert(esc_list(inner, n, ic) == occ_list(inner, n));
                        assert(!occ_list(inner, n));
                        assert(esc_s(s, n, ic) == occ_s(s, n));
                        assert(occ_s(s, n));
                        assert(occ_es(targets, n));
                        assert(esc_es(targets, n, ic) == occ_es(targets, n));
                        assert(esc_es(targets, n, ic));
                    } else {
                        assert(ic == false);
                        assert(static_s(s, n) == false);
                        cl_sa_list_implies_esc_list_false(inner, n);
                        assert(esc_list(inner, n, ic) == esc_list(inner, n, false));
                        assert(!cl_list(inner, n) && !sa_list(inner, n));
                        assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                        assert(cl_s(s, n) == (cl_list(inner, n) || cl_es(targets, n)));
                        assert(sa_s(s, n) == (sa_list(inner, n) || sa_es(targets, n)));
                        assert(cl_es(targets, n) || sa_es(targets, n));
                        assert(esc_es(targets, n, ic) == (cl_es(targets, n) || sa_es(targets, n)));
                        assert(esc_es(targets, n, ic));
                    }
                    assert(s1.esc.contains(n));
                }
            };
        }
        S::Function { name, body } => {
            let s1 = touch(st, name, p, ic);
            touch_ok(st, name, p, ic);
            walk_stmts_ok(body, s1, p, ic);
            let w = walk_stmts(body, s1, p, ic);
            keeps_trans(st, s1, w.st);
            assert forall|n: Name| occ_s(s, n) implies w.st.m.contains_key(n) by {
                if n == name {
                    assert(s1.m.contains_key(n));
                    m_keeps_contains(s1, w.st, n);
                } else {
                    assert(occ_list(body, n));
                    assert(w.st.m.contains_key(n));
                }
            };
            assert forall|n: Name| esc_s(s, n, ic) implies w.st.esc.contains(n) by {
                if ic && n == name {
                    assert(s1.esc.contains(n));
                    esc_keeps_contains(s1, w.st, n);
                } else {
                    if ic {
                        assert(ic == true);
                        esc_list_true_eq_occ(body, n);
                        assert(esc_s(s, n, ic) == occ_s(s, n));
                        assert(occ_s(s, n));
                        assert(occ_list(body, n));
                        occ_list_esc_list_true(body, n);
                        assert(esc_list(body, n, ic));
                    } else {
                        assert(ic == false);
                        assert(static_s(s, n) == false);
                        assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                        assert(cl_s(s, n) == cl_list(body, n));
                        assert(sa_s(s, n) == sa_list(body, n));
                        assert(cl_list(body, n) || sa_list(body, n));
                        cl_sa_list_implies_esc_list_false(body, n);
                        assert(esc_list(body, n, ic) == esc_list(body, n, false));
                        assert(esc_list(body, n, ic));
                    }
                    assert(w.st.esc.contains(n));
                }
            };
        }
        S::Fork(body) => {
            walk_stmts_ok(body, st, p, ic);
            assert forall|n: Name| occ_s(s, n) implies walk_stmt(s, st, p, ic).st.m.contains_key(n) by {
                assert(occ_list(body, n));
            };
            assert forall|n: Name| esc_s(s, n, ic) implies walk_stmt(s, st, p, ic).st.esc.contains(n) by {
                if ic {
                    assert(ic == true);
                    assert(esc_s(s, n, ic) == occ_s(s, n));
                    assert(occ_s(s, n));
                    assert(occ_list(body, n));
                    occ_list_esc_list_true(body, n);
                    assert(esc_list(body, n, ic));
                } else {
                    assert(ic == false);
                    assert(static_s(s, n) == false);
                    assert(esc_s(s, n, ic) == (cl_s(s, n) || sa_s(s, n)));
                    assert(cl_s(s, n) == cl_list(body, n));
                    assert(sa_s(s, n) == sa_list(body, n));
                    assert(cl_list(body, n) || sa_list(body, n));
                    cl_sa_list_implies_esc_list_false(body, n);
                    assert(esc_list(body, n, ic) == esc_list(body, n, false));
                    assert(esc_list(body, n, ic));
                }
            };
        }
    }
}

proof fn walk_stmts_ok(list: Seq<S>, st: St, pos: nat, ic: bool)
    requires log_ok(st),
    ensures
        log_ok(walk_stmts(list, st, pos, ic).st),
        forall|n: Name| occ_list(list, n) ==> walk_stmts(list, st, pos, ic).st.m.contains_key(n),
        forall|n: Name| esc_list(list, n, ic) ==> walk_stmts(list, st, pos, ic).st.esc.contains(n),
        keeps(st, walk_stmts(list, st, pos, ic).st),
        walk_stmts(list, st, pos, ic).pos >= pos,
    decreases list,
{
    if list.len() == 0 {
        assert forall|n: Name| occ_list(list, n) implies walk_stmts(list, st, pos, ic).st.m.contains_key(n) by {
        };
        assert forall|n: Name| esc_list(list, n, ic) implies walk_stmts(list, st, pos, ic).st.esc.contains(n) by {
        };
    } else {
        let p = pos + 1;
        walk_stmt_ok(list[0], st, p, ic);
        let w1 = walk_stmt(list[0], st, p, ic);
        walk_stmts_ok(list.drop_first(), w1.st, w1.pos, ic);
        let r = walk_stmts(list.drop_first(), w1.st, w1.pos, ic);
        keeps_trans(st, w1.st, r.st);
        assert forall|n: Name| occ_list(list, n) implies r.st.m.contains_key(n) by {
            if occ_s(list[0], n) {
                assert(w1.st.m.contains_key(n));
                m_keeps_contains(w1.st, r.st, n);
            } else {
                assert(occ_list(list.drop_first(), n));
                assert(r.st.m.contains_key(n));
            }
        };
        assert forall|n: Name| esc_list(list, n, ic) implies r.st.esc.contains(n) by {
            if esc_s(list[0], n, ic) {
                assert(w1.st.esc.contains(n));
                esc_keeps_contains(w1.st, r.st, n);
            } else {
                assert(esc_list(list.drop_first(), n, ic));
                assert(r.st.esc.contains(n));
            }
        };
    }
}


proof fn lifetime_walk_sound(program: Seq<S>)
    ensures
        forall|n: Name| occ_list(program, n) ==> analyze(program).m.contains_key(n),
        log_ok(analyze(program)),
        forall|n: Name| esc_list(program, n, false) ==> analyze(program).esc.contains(n),
{
    walk_stmts_ok(program, empty_st(), 0nat, false);
}

// Witness that the PRE-FIX overwrite touch is unsound on the elsif program:
// the position-3 read is in the log but outside the reported span [1, 2].
proof fn pre_fix_span_misses_the_elsif_read()
    ensures
        pre_fix_witness().m.contains_key(7nat),
        pre_fix_witness().log.contains((7nat, 3nat)),
        pre_fix_witness().m[7nat].first == 1nat,
        pre_fix_witness().m[7nat].last == 2nat,
        !log_ok(pre_fix_witness()),
{
    assert((7nat, 3nat) == (7nat, 3nat));
    assert(!(pre_fix_witness().m[7nat].first <= 3nat && 3nat <= pre_fix_witness().m[7nat].last));
}

// ---- Fidelity pins (mirror lifetime.rs's 12 original unit tests + the 2
// new regression tests) ----

proof fn pin_empty_program()
    ensures forall|n: Name| !analyze(Seq::empty()).m.contains_key(n),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_live_span_covers_def_to_use()
    ensures
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Expr(E::Var(7nat)),
            S::Expr(E::Var(7nat)),
        ]).m.contains_key(7nat),
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Expr(E::Var(7nat)),
            S::Expr(E::Var(7nat)),
        ]).m[7nat].first == 1nat,
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Expr(E::Var(7nat)),
            S::Expr(E::Var(7nat)),
        ]).m[7nat].last == 3nat,
        !analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Expr(E::Var(7nat)),
            S::Expr(E::Var(7nat)),
        ]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_later_def_extends_span()
    ensures
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Expr(E::Var(7nat)),
        ]).m[7nat].first == 1nat,
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::Expr(E::Var(7nat)),
        ]).m[7nat].last == 3nat,
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_escape_store()
    ensures
        analyze(seq![S::Assign {
            target: 7nat,
            indexed: true,
            index: seq![E::Lit],
            rhs: E::Var(8nat),
        }]).esc.contains(7nat),
        analyze(seq![S::Assign {
            target: 7nat,
            indexed: true,
            index: seq![E::Lit],
            rhs: E::Var(8nat),
        }]).esc.contains(8nat),
        // the fixed walk keeps the RHS var's start at its real position 1
        analyze(seq![S::Assign {
            target: 7nat,
            indexed: true,
            index: seq![E::Lit],
            rhs: E::Var(8nat),
        }]).m[8nat].first == 1nat,
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_escape_declare_array()
    ensures
        analyze(seq![S::DeclareArray { name: 7nat, elems: seq![E::Var(8nat)] }]).esc.contains(7nat),
        analyze(seq![S::DeclareArray { name: 7nat, elems: seq![E::Var(8nat)] }]).esc.contains(8nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_no_escape_exec()
    ensures
        analyze(seq![S::Exprs(seq![
            E::Lit,
            E::Call(Op::Other, seq![E::Lit, E::Var(7nat)]),
        ])]).m.contains_key(7nat),
        analyze(seq![S::Exprs(seq![
            E::Lit,
            E::Call(Op::Other, seq![E::Lit, E::Var(7nat)]),
        ])]).m[7nat].first == 1nat,
        analyze(seq![S::Exprs(seq![
            E::Lit,
            E::Call(Op::Other, seq![E::Lit, E::Var(7nat)]),
        ])]).m[7nat].last == 1nat,
        !analyze(seq![S::Exprs(seq![
            E::Lit,
            E::Call(Op::Other, seq![E::Lit, E::Var(7nat)]),
        ])]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_escape_closure()
    ensures
        analyze(seq![S::Exprs(seq![E::Call(Op::Define, seq![
            E::StrLit(0nat),
            E::Arrow(seq![S::Expr(E::Var(7nat))]),
        ])])]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_escape_return()
    ensures
        analyze(seq![S::Ret(Some(E::Var(7nat)))]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_getvar_setvar_tracked()
    ensures
        analyze(seq![
            S::Exprs(seq![E::Call(Op::SetVar, seq![E::StrLit(7nat), E::Lit])]),
            S::Exprs(seq![E::Call(Op::GetVar, seq![E::StrLit(7nat)])]),
        ]).m.contains_key(7nat),
        analyze(seq![
            S::Exprs(seq![E::Call(Op::SetVar, seq![E::StrLit(7nat), E::Lit])]),
            S::Exprs(seq![E::Call(Op::GetVar, seq![E::StrLit(7nat)])]),
        ]).m[7nat].first == 1nat,
        analyze(seq![
            S::Exprs(seq![E::Call(Op::SetVar, seq![E::StrLit(7nat), E::Lit])]),
            S::Exprs(seq![E::Call(Op::GetVar, seq![E::StrLit(7nat)])]),
        ]).m[7nat].last == 2nat,
        !analyze(seq![
            S::Exprs(seq![E::Call(Op::SetVar, seq![E::StrLit(7nat), E::Lit])]),
            S::Exprs(seq![E::Call(Op::GetVar, seq![E::StrLit(7nat)])]),
        ]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_declare_counts_as_def()
    ensures
        analyze(seq![
            S::Declare { name: 7nat, init: Some(E::Lit) },
            S::Expr(E::Var(7nat)),
        ]).m[7nat].first == 1nat,
        analyze(seq![
            S::Declare { name: 7nat, init: Some(E::Lit) },
            S::Expr(E::Var(7nat)),
        ]).m[7nat].last == 2nat,
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_arith_assign_is_def()
    ensures
        analyze(seq![S::Expr(E::ArithAssign(7nat))]).m[7nat].first == 1nat,
        analyze(seq![S::Expr(E::ArithAssign(7nat))]).m[7nat].last == 1nat,
        !analyze(seq![S::Expr(E::ArithAssign(7nat))]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_if_elsif_span_is_not_shrunk()
    ensures
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::If {
                cond: E::Var(7nat),
                then: seq![S::Expr(E::Var(7nat))],
                elsifs: seq![(E::Var(7nat), seq![S::Expr(E::Lit)])],
                els: Seq::empty(),
            },
        ]).m[7nat].first == 1nat,
        analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::If {
                cond: E::Var(7nat),
                then: seq![S::Expr(E::Var(7nat))],
                elsifs: seq![(E::Var(7nat), seq![S::Expr(E::Lit)])],
                els: Seq::empty(),
            },
        ]).m[7nat].last == 3nat,
        !analyze(seq![
            S::Assign { target: 7nat, indexed: false, index: Seq::empty(), rhs: E::Lit },
            S::If {
                cond: E::Var(7nat),
                then: seq![S::Expr(E::Var(7nat))],
                elsifs: seq![(E::Var(7nat), seq![S::Expr(E::Lit)])],
                els: Seq::empty(),
            },
        ]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

proof fn pin_arrow_rhs_span()
    ensures
        analyze(seq![S::Expr(E::Bin(
            Box::new(E::Arrow(seq![S::Expr(E::Var(7nat))])),
            Box::new(E::Var(7nat)),
        ))]).m[7nat].first == 1nat,
        analyze(seq![S::Expr(E::Bin(
            Box::new(E::Arrow(seq![S::Expr(E::Var(7nat))])),
            Box::new(E::Var(7nat)),
        ))]).m[7nat].last == 2nat,
        analyze(seq![S::Expr(E::Bin(
            Box::new(E::Arrow(seq![S::Expr(E::Var(7nat))])),
            Box::new(E::Var(7nat)),
        ))]).esc.contains(7nat),
{
    reveal_with_fuel(walk_stmts, 12);
    reveal_with_fuel(walk_stmt, 10);
    reveal_with_fuel(walk_expr, 10);
    reveal_with_fuel(walk_es, 10);
    reveal_with_fuel(mark_esc_e, 10);
    reveal_with_fuel(mark_esc_s, 10);
    reveal_with_fuel(mark_esc_list, 10);
    reveal_with_fuel(mark_esc_es, 10);
}

fn main() {}

}
