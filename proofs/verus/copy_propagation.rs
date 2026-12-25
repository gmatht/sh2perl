// Standalone model of copy-propagation's substitution soundness
// (sh2perl/src/transforms/copy_propagation.rs): the single-def scan, the
// def-before-read gate, and the read-site fold, over a store + observable-
// trace semantics. Proves the soundness obligation:
//
//   copy_sound: folding single-def literal reads preserves the final
//   store and the event trace, from any closed start store.
//
// Names are interned to nat (as in the sibling proofs). The observable
// effect is the event trace (prints, external calls); a folded read
// evaluates to the same value the variable holds, so the trace and the
// final store are unchanged.
//
// Verified count (measured 2026-12-14): 63 verified, 0 errors
//   verus --triggers-mode silent --rlimit 40 copy_propagation.rs
//   (28 before §C; the census added 35 obligations)
//
// §C THE CENSUS — the laws, all proved (see the section for statements):
//   census_counts_every_write              count == semantic write log
//   census_def_is_one_write                entry => exactly one write
//   census_def_site_is_top_level_literal   entry => a top-level literal site
//   not_single_write_is_refused            count != 1 => no entry
//   dynamic_refuses_all                    eval/source/. => no entry
//   two_sites_refuse                       two literal sites => no entry
//   unset_makes_it_multi_def               `x=1; unset x` => no entry
//   read_makes_it_multi_def                `ab=1; read ab` => no entry
//   arith_write_makes_it_multi_def         `i=0; i=$((i+1))` => no entry
//   cond_write_makes_it_multi_def          a condition write => no entry
//   header_write_makes_it_multi_def        a loop header write => no entry
//   index_write_makes_it_multi_def         `a=1; a[0]=2` => no entry
//   second_site_refused                    `x=1; x=2` => no entry
//   nested_write_is_counted_but_not_a_site
//   dynamic_empties_the_table
//   census_def_implies_defs_sound          entry IS the defs_sound premise
//   copy_sound_from_census                 copy_sound, census as the source
//
//   Measured mutants (§C, each on a /tmp copy, file byte-identical after):
//   M8  the Builtin arm forgets its names (unset/read dropped)   60v/3e
//       census_counts_every_write, unset_makes_it_multi_def,
//       read_makes_it_multi_def
//   M9  the Assign arm forgets `+ arith_count(rhs, n)`           60v/3e
//       census_counts_every_write, arith_write_makes_it_multi_def,
//       cond_write_makes_it_multi_def
//   M10 the Cond arm forgets its body's census                   61v/2e
//       census_counts_every_write, cond_write_makes_it_multi_def
//
// What is modelled and what is NOT (fidelity, checked against
// copy_propagation.rs):
//   - Assign (plain scalar target + Lit/Var RHS), Output, Other (opaque
//     statements that are never folded into and never define: the real
//     Subshell/Background/Capture refusal — a read inside one observes
//     out-of-order state, so the pass never folds there).
//   - The single-def table is a PARAMETER for the folding laws
//     (defs: name -> (def index, literal value)) with a soundness
//     precondition: the def site holds the literal and the write count
//     is 1. §C no longer leaves that condition to the caller: it MODELS
//     the census (collect_defs / count_assigns / count_stmt_assigns /
//     classify_builtin_writes) over a small grammar — plain and
//     array-element assigns, Declare with/without init, the writer
//     builtins (`typeset/declare/local/export/readonly/read/unset/
//     readarray/mapfile`), native-arith RHS writes, condition and loop
//     header writes, ForInit's init/step/body levels, nested bodies, and
//     eval/source/`.` — and PROVES the disqualification rule, including
//     the `unset x` and `read ab` bugs (`unset_makes_it_multi_def`,
//     `read_makes_it_multi_def`, `arith_write_makes_it_multi_def`,
//     `cond_write_makes_it_multi_def`,
//     `header_write_makes_it_multi_def`,
//     `index_write_makes_it_multi_def`).
//     STILL outside the census model: `count_expr_assigns`' setVar / Arrow-
//     body scan, `${v=word}` / `${v:=word}` parameter assigns, the
//     comprehension var, and the `let` string parsing (all counted by the
//     source, none of them a literal def); quoted-Interpolate / Capture
//     literal defs; and nesting deeper than `census_fuel` (4) levels.
//     Those are FIDELITY GAPS, and the direction matters: a write shape
//     the model does not count would leave its count at 1 where the source
//     counts 2, so an entry could be admitted that the real census refuses.
//     The laws above are therefore conditional on a program whose writes
//     all fall in the modelled shapes; the census's own tests exercise
//     those, and §C names the rest instead of assuming them away.
//     One more scope limit: the def SITE is modelled as a top-level
//     `Assign`. The source also admits a top-level `Declare v=…`
//     (`def_index`'s Declare arm); the COUNT rules are the same, but the
//     flat `Stmt` grammar has no Declare node, so that site shape is
//     outside `census_def_implies_defs_sound`.
//   - The def-before-read gate (d < i) is modelled exactly: a read at
//     position i folds only when its def executed strictly earlier. A
//     read before the def observes the unset default, never the literal.
//   - Copy defs (x=y), string-digit arith gates, param-const-fold,
//     AffixStrip folds, quoted-Interpolate defs: all out of scope (the
//     same single-def/literal core; the extensions reuse this gate).
//   - Flat statement sequences only; nested bodies are the same
//     induction presented per straight-line list.
use vstd::prelude::*;

verus! {

pub type Name = nat;
pub type Store = Map<Name, int>;

// A single-def literal entry: the unique write site and its value.
pub struct Def {
    pub idx: int,
    pub val: int,
}

pub type Defs = Map<Name, Def>;

// ---- Expressions ----

pub enum Expr {
    Lit(int),
    Var(Name),
}

pub enum Ev {
    Print(int),
    RunCall(Name),
}

pub open spec fn expr_reads(e: Expr, n: Name) -> bool {
    match e {
        Expr::Lit(_) => false,
        Expr::Var(m) => m == n,
    }
}

// Total lookup with a 0 default (the closedness precondition makes the
// default unreachable for census-visible names).
pub open spec fn lookup(s: Store, n: Name) -> int {
    if s.dom().contains(n) {
        s[n]
    } else {
        0
    }
}

pub open spec fn eval(e: Expr, s: Store) -> (int, Seq<Ev>) {
    match e {
        Expr::Lit(v) => (v, Seq::empty()),
        Expr::Var(n) => (lookup(s, n), Seq::empty()),
    }
}

// ---- Statements ----

pub enum Stmt {
    Assign { target: Name, rhs: Expr },
    Output { val: Expr },
    Other { reads: Seq<Name>, effect: Seq<Ev> },
}

pub open spec fn stmt_kind(st: Stmt) -> nat {
    match st {
        Stmt::Assign { .. } => 0,
        Stmt::Output { .. } => 1,
        Stmt::Other { .. } => 2,
    }
}

pub open spec fn assign_target(st: Stmt) -> Name {
    match st {
        Stmt::Assign { target, .. } => target,
        _ => 0,
    }
}

pub open spec fn assign_rhs(st: Stmt) -> Expr {
    match st {
        Stmt::Assign { rhs, .. } => rhs,
        _ => Expr::Lit(0),
    }
}

pub open spec fn output_val(st: Stmt) -> Expr {
    match st {
        Stmt::Output { val } => val,
        _ => Expr::Lit(0),
    }
}

pub open spec fn other_reads(st: Stmt) -> Seq<Name> {
    match st {
        Stmt::Other { reads, .. } => reads,
        _ => Seq::empty(),
    }
}

pub open spec fn other_effect(st: Stmt) -> Seq<Ev> {
    match st {
        Stmt::Other { effect, .. } => effect,
        _ => Seq::empty(),
    }
}

pub open spec fn seq_has(s: Seq<Name>, n: Name) -> bool {
    exists|k: int| 0 <= k < s.len() && s[k] == n
}

pub open spec fn stmt_reads(st: Stmt, n: Name) -> bool {
    if stmt_kind(st) == 0 {
        expr_reads(assign_rhs(st), n)
    } else if stmt_kind(st) == 1 {
        expr_reads(output_val(st), n)
    } else {
        seq_has(other_reads(st), n)
    }
}

pub open spec fn stmt_writes(st: Stmt, n: Name) -> bool {
    if stmt_kind(st) == 0 {
        assign_target(st) == n
    } else {
        false
    }
}

// A literal definition site: `n = v` with a literal RHS.
pub open spec fn is_lit_assign(st: Stmt, n: Name, v: int) -> bool {
    match st {
        Stmt::Assign { target, rhs } => target == n && rhs == Expr::Lit(v),
        _ => false,
    }
}

// ---- Single-def census ----

pub open spec fn count_writes(p: Seq<Stmt>, n: Name) -> nat
    decreases p.len(),
{
    if p.len() == 0 {
        0
    } else {
        (if stmt_writes(p[0], n) {
            1nat
        } else {
            0nat
        }) + count_writes(p.drop_first(), n)
    }
}

// The def table is sound: every entry points at the program's unique
// literal write of that name.
pub open spec fn defs_sound(p: Seq<Stmt>, defs: Defs) -> bool {
    forall|n: Name|
        defs.dom().contains(n) ==> {
            let d = defs[n];
            0 <= d.idx && d.idx < p.len() && is_lit_assign(p[d.idx], n, d.val)
                && count_writes(p, n) == 1
        }
}

// A read at position i folds iff its def executed strictly earlier.
pub open spec fn foldable(defs: Defs, i: int, n: Name) -> bool {
    defs.dom().contains(n) && defs[n].idx < i
}

// ---- The fold ----

pub open spec fn fold_expr(e: Expr, defs: Defs, i: int) -> Expr {
    match e {
        Expr::Lit(_) => e,
        Expr::Var(n) => {
            if foldable(defs, i, n) {
                Expr::Lit(defs[n].val)
            } else {
                e
            }
        },
    }
}

pub open spec fn fold_stmt(st: Stmt, defs: Defs, i: int) -> Stmt {
    if stmt_kind(st) == 0 {
        Stmt::Assign { target: assign_target(st), rhs: fold_expr(assign_rhs(st), defs, i) }
    } else if stmt_kind(st) == 1 {
        Stmt::Output { val: fold_expr(output_val(st), defs, i) }
    } else {
        st
    }
}

pub open spec fn fold_suffix(s: Seq<Stmt>, whole: Seq<Stmt>, defs: Defs, k: int) -> Seq<Stmt>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        seq![fold_stmt(s[0], defs, k)].add(fold_suffix(s.drop_first(), whole, defs, k + 1))
    }
}

pub open spec fn fold_prog(p: Seq<Stmt>, defs: Defs) -> Seq<Stmt> {
    fold_suffix(p, p, defs, 0)
}

// ---- Execution ----

pub open spec fn step(st: Stmt, s: Store) -> (Store, Seq<Ev>) {
    if stmt_kind(st) == 0 {
        let r = eval(assign_rhs(st), s);
        (s.insert(assign_target(st), r.0), r.1)
    } else if stmt_kind(st) == 1 {
        let r = eval(output_val(st), s);
        (s, r.1.add(seq![Ev::Print(r.0)]))
    } else {
        (s, other_effect(st))
    }
}

pub open spec fn run(p: Seq<Stmt>, s: Store) -> (Store, Seq<Ev>)
    decreases p.len(),
{
    if p.len() == 0 {
        (s, Seq::empty())
    } else {
        let h = step(p[0], s);
        let t = run(p.drop_first(), h.0);
        (t.0, h.1.add(t.1))
    }
}

pub open spec fn reads_some(p: Seq<Stmt>, n: Name) -> bool {
    exists|i: int| 0 <= i < p.len() && stmt_reads(p[i], n)
}

// Closed: every structurally-read name is bound.
pub open spec fn closed_for(p: Seq<Stmt>, s: Store) -> bool {
    forall|n: Name| reads_some(p, n) ==> s.dom().contains(n)
}

// Full store agreement is not needed: the induction runs both sides
// from the SAME store (the fold preserves the run exactly), so literal
// equality threads through. (Pointwise `agree` cannot prove Map `==`
// anyway: `{1: 0}` and `{}` agree everywhere but differ as Maps.)

// Every already-executed def holds its literal value.
pub open spec fn prefix_ok(whole: Seq<Stmt>, defs: Defs, k: int, cur: Store) -> bool {
    forall|n: Name|
        defs.dom().contains(n) && defs[n].idx < k ==> lookup(cur, n) == defs[n].val
}

// s is the suffix of whole starting at k.
pub open spec fn suffix_at(s: Seq<Stmt>, whole: Seq<Stmt>, k: int) -> bool {
    s.len() as int + k == whole.len() as int && (forall|i: int|
        0 <= i < s.len() ==> s[i] == whole[k + i])
}

// ---- Unfold / census lemmas ----

proof fn run_cons(h: Stmt, t: Seq<Stmt>, s: Store)
    ensures run(seq![h].add(t), s) == {
        let hh = step(h, s);
        let tt = run(t, hh.0);
        (tt.0, hh.1.add(tt.1))
    },
{
    assert(seq![h].add(t).len() == 1 + t.len());
    assert(seq![h].add(t)[0] == h);
    assert(seq![h].add(t).drop_first() == t);
}

proof fn fold_step(s: Seq<Stmt>, whole: Seq<Stmt>, defs: Defs, k: int)
    requires s.len() > 0,
    ensures fold_suffix(s, whole, defs, k) == seq![fold_stmt(s[0], defs, k)].add(
        fold_suffix(s.drop_first(), whole, defs, k + 1),
    ),
{
    reveal_with_fuel(fold_suffix, 2);
}

proof fn count_step(p: Seq<Stmt>, n: Name)
    requires p.len() > 0,
    ensures count_writes(p, n) == (if stmt_writes(p[0], n) {
        1nat
    } else {
        0nat
    }) + count_writes(p.drop_first(), n),
{
    reveal_with_fuel(count_writes, 2);
}

// One write site: count >= 1.
proof fn write_index_ge_one(p: Seq<Stmt>, n: Name, i: int)
    requires 0 <= i < p.len(), stmt_writes(p[i], n),
    ensures count_writes(p, n) >= 1,
    decreases p.len(),
{
    if i == 0 {
        count_step(p, n);
    } else {
        count_step(p, n);
        assert(p.drop_first()[i - 1] == p[i]);
        write_index_ge_one(p.drop_first(), n, i - 1);
    }
}

// Two distinct write sites: count >= 2 (so a def entry's count == 1
// rules out any second writer).
proof fn two_write_indices(p: Seq<Stmt>, n: Name, i: int, j: int)
    requires 0 <= i < j < p.len(), stmt_writes(p[i], n), stmt_writes(p[j], n),
    ensures count_writes(p, n) >= 2,
    decreases p.len(),
{
    count_step(p, n);
    if i == 0 {
        assert(p.drop_first()[j - 1] == p[j]);
        write_index_ge_one(p.drop_first(), n, j - 1);
    } else {
        assert(p.drop_first()[i - 1] == p[i]);
        assert(p.drop_first()[j - 1] == p[j]);
        two_write_indices(p.drop_first(), n, i - 1, j - 1);
    }
}

proof fn lookup_insert_self(m: Store, k: Name, v: int)
    ensures lookup(m.insert(k, v), k) == v,
{
    assert(m.insert(k, v).dom().contains(k));
    assert(m.insert(k, v)[k] == v);
}

proof fn lookup_insert_other(m: Store, k: Name, v: int, j: Name)
    requires k != j,
    ensures lookup(m.insert(k, v), j) == lookup(m, j),
{
    if m.insert(k, v).dom().contains(j) {
        assert(m.dom().contains(j));
        assert(m.insert(k, v)[j] == m[j]);
    } else {
        assert(!m.dom().contains(j));
    }
}

proof fn insert_grows(s: Store, k: Name, v: int)
    ensures s.dom().subset_of(s.insert(k, v).dom()),
{
    assert forall|x: Name| s.dom().contains(x) implies s.insert(k, v).dom().contains(x) by {
    }
}

// Stepping preserves closedness: steps only insert bindings.
proof fn step_closed(st: Stmt, whole: Seq<Stmt>, s: Store)
    requires closed_for(whole, s),
    ensures closed_for(whole, step(st, s).0),
{
    if stmt_kind(st) == 0 {
        let r = eval(assign_rhs(st), s);
        insert_grows(s, assign_target(st), r.0);
        assert(step(st, s).0 == s.insert(assign_target(st), r.0));
    } else {
    }
}

// A non-writing step preserves every binding.
proof fn step_frame(h: Stmt, cur: Store, n: Name)
    requires !stmt_writes(h, n),
    ensures lookup(step(h, cur).0, n) == lookup(cur, n),
{
    if stmt_kind(h) == 0 {
        assert(assign_target(h) != n);
        lookup_insert_other(cur, assign_target(h), eval(assign_rhs(h), cur).0, n);
        assert(step(h, cur).0 == cur.insert(assign_target(h), eval(assign_rhs(h), cur).0));
    } else {
    }
}

// The tail of a suffix is a suffix one position later.
proof fn suffix_tail(s: Seq<Stmt>, whole: Seq<Stmt>, k: int)
    requires suffix_at(s, whole, k), s.len() > 0,
    ensures suffix_at(s.drop_first(), whole, k + 1),
{
    assert forall|i: int| 0 <= i < s.drop_first().len() implies s.drop_first()[i] == whole[k + 1 + i] by {
        assert(s[i + 1] == whole[k + (i + 1)]);
    };
}

// A folded expression evaluates to the same value from the same
// store: a folded Var reads the def's literal, which prefix_ok says
// the store holds.
proof fn eval_fold_same(e: Expr, whole: Seq<Stmt>, defs: Defs, k: int, cur: Store)
    requires prefix_ok(whole, defs, k, cur),
    ensures eval(fold_expr(e, defs, k), cur) == eval(e, cur),
{
    match e {
        Expr::Lit(_) => {},
        Expr::Var(n) => {
            if foldable(defs, k, n) {
                assert(lookup(cur, n) == defs[n].val);
            } else {
            }
        },
    }
}

// A literal-assign witness pins the statement kind and parts. (Lets
// later proofs invert `is_lit_assign` without re-matching.)
proof fn lit_assign_parts(st: Stmt, n: Name, v: int)
    requires is_lit_assign(st, n, v),
    ensures stmt_kind(st) == 0 && assign_target(st) == n && assign_rhs(st) == Expr::Lit(v),
{
}

// A folded head step IS the original head step from the same store
// with executed defs in place — and the result preserves the prefix
// property one position later.
proof fn step_same(
    h: Stmt,
    whole: Seq<Stmt>,
    defs: Defs,
    k: int,
    cur: Store,
)
    requires
        defs_sound(whole, defs),
        prefix_ok(whole, defs, k, cur),
        0 <= k < whole.len(),
        h == whole[k],
    ensures
        step(fold_stmt(h, defs, k), cur) == step(h, cur),
        prefix_ok(whole, defs, k + 1, step(fold_stmt(h, defs, k), cur).0),
{
    // The original head always preserves the prefix.
    prefix_step(whole, defs, k, cur, h);
    let f = fold_stmt(h, defs, k);
    if stmt_kind(h) == 0 {
        let t = assign_target(h);
        let r = assign_rhs(h);
        assert(f == Stmt::Assign { target: t, rhs: fold_expr(r, defs, k) });
        assert(stmt_kind(f) == 0);
        assert(assign_target(f) == t && assign_rhs(f) == fold_expr(r, defs, k));
        eval_fold_same(r, whole, defs, k, cur);
        assert(step(f, cur) == step(h, cur));
        // The folded head preserves the prefix: any earlier def is
        // untouched (a second writer would contradict count == 1),
        // and the head itself establishes its own def.
        assert forall|n: Name|
            defs.dom().contains(n) && defs[n].idx < k + 1
            implies lookup(step(f, cur).0, n) == defs[n].val by {
            if defs[n].idx < k {
                if n == t {
                    assert(stmt_writes(h, n));
                    assert(stmt_writes(whole[defs[n].idx], n)) by {
                        assert(is_lit_assign(whole[defs[n].idx], n, defs[n].val));
                    };
                    two_write_indices(whole, n, defs[n].idx, k);
                } else {
                    assert(step(f, cur).0 == cur.insert(t, eval(fold_expr(r, defs, k), cur).0));
                    lookup_insert_other(cur, t, eval(fold_expr(r, defs, k), cur).0, n);
                }
            } else {
                assert(defs[n].idx == k);
                assert(is_lit_assign(h, n, defs[n].val));
                lit_assign_parts(h, n, defs[n].val);
                assert(t == n && r == Expr::Lit(defs[n].val));
                assert(step(f, cur).0 == cur.insert(t, defs[n].val));
                lookup_insert_self(cur, t, defs[n].val);
            }
        };
    } else if stmt_kind(h) == 1 {
        let v = output_val(h);
        assert(f == Stmt::Output { val: fold_expr(v, defs, k) });
        assert(stmt_kind(f) == 1);
        assert(output_val(f) == fold_expr(v, defs, k));
        eval_fold_same(v, whole, defs, k, cur);
        assert(step(f, cur) == step(h, cur));
        assert(step(f, cur).0 == cur);
        // Outputs write nothing; no def can sit at k (the def site is
        // a literal assign, i.e. kind 0).
        assert forall|n: Name|
            defs.dom().contains(n) && defs[n].idx < k + 1
            implies lookup(step(f, cur).0, n) == defs[n].val by {
            if defs[n].idx < k {
            } else {
                assert(is_lit_assign(h, n, defs[n].val));
                lit_assign_parts(h, n, defs[n].val);
                assert(false);
            }
        };
    } else {
        assert(f == h);
        assert(step(f, cur) == step(h, cur));
        assert(step(f, cur).0 == cur);
        // Opaque statements write nothing; same no-def-at-k argument.
        assert forall|n: Name|
            defs.dom().contains(n) && defs[n].idx < k + 1
            implies lookup(step(f, cur).0, n) == defs[n].val by {
            if defs[n].idx < k {
            } else {
                assert(is_lit_assign(h, n, defs[n].val));
                lit_assign_parts(h, n, defs[n].val);
                assert(false);
            }
        };
    }
}

// Executing the head preserves prefix_ok one position later: other
// defs are untouched (a second writer would contradict count == 1),
// and the head itself establishes its own def.
proof fn prefix_step(
    whole: Seq<Stmt>,
    defs: Defs,
    k: int,
    cur: Store,
    h: Stmt,
)
    requires
        defs_sound(whole, defs),
        prefix_ok(whole, defs, k, cur),
        0 <= k < whole.len(),
        h == whole[k],
    ensures prefix_ok(whole, defs, k + 1, step(h, cur).0),
{
    assert forall|n: Name| defs.dom().contains(n) && defs[n].idx < k + 1 implies lookup(step(h, cur).0, n) == defs[n].val by {
        if defs[n].idx < k {
            if stmt_writes(h, n) {
                // h writes n and whole[defs[n].idx] writes n at an
                // earlier index: two writers, contradicting count == 1.
                assert(stmt_writes(whole[defs[n].idx], n)) by {
                    assert(is_lit_assign(whole[defs[n].idx], n, defs[n].val));
                };
                two_write_indices(whole, n, defs[n].idx, k);
            } else {
                step_frame(h, cur, n);
            }
        } else {
            assert(defs[n].idx == k);
            assert(is_lit_assign(h, n, defs[n].val));
            assert(h == Stmt::Assign { target: n, rhs: Expr::Lit(defs[n].val) });
            assert(step(h, cur).0 == cur.insert(n, defs[n].val));
            lookup_insert_self(cur, n, defs[n].val);
        }
    };
}

// THE OBLIGATION (single-store induction: the fold preserves the
// run exactly from the same start store).
proof fn copy_sound(
    s: Seq<Stmt>,
    whole: Seq<Stmt>,
    defs: Defs,
    k: int,
    cur: Store,
)
    requires
        suffix_at(s, whole, k),
        0 <= k,
        defs_sound(whole, defs),
        closed_for(whole, cur),
        prefix_ok(whole, defs, k, cur),
    ensures run(fold_suffix(s, whole, defs, k), cur) == run(s, cur),
    decreases s.len(),
{
    if s.len() == 0 {
    } else {
        // Index facts: the head is a whole-program position in bounds.
        assert(0 <= k < whole.len()) by {
            assert(suffix_at(s, whole, k));
            assert(s.len() as int + k == whole.len() as int);
        };
        assert(s[0] == whole[k]) by {
            assert(suffix_at(s, whole, k));
        };
        // The folded head IS the original head as a step; both sides
        // then run the same tail from the same store.
        step_same(s[0], whole, defs, k, cur);
        let f = fold_stmt(s[0], defs, k);
        fold_step(s, whole, defs, k);
        run_cons(f, fold_suffix(s.drop_first(), whole, defs, k + 1), cur);
        run_cons(s[0], s.drop_first(), cur);
        step_closed(f, whole, cur);
        step_closed(s[0], whole, cur);
        suffix_tail(s, whole, k);
        copy_sound(
            s.drop_first(),
            whole,
            defs,
            k + 1,
            step(f, cur).0,
        );
    }
}

// THE TOP-LEVEL OBLIGATION: folding preserves the run from any closed
// start store.
proof fn copy_sound_top(p: Seq<Stmt>, defs: Defs, init: Store)
    requires defs_sound(p, defs), closed_for(p, init),
    ensures run(fold_prog(p, defs), init) == run(p, init),
{
    assert(prefix_ok(p, defs, 0, init)) by {
        assert forall|n: Name| defs.dom().contains(n) && defs[n].idx < 0 implies lookup(init, n) == defs[n].val by {
        };
    };
    assert(suffix_at(p, p, 0)) by {
        assert forall|i: int| 0 <= i < p.len() implies #[trigger] p[i] == p[0 + i] by {
        };
    };
    copy_sound(p, p, defs, 0, init);
}

// ---- Fidelity pins (mirror copy_propagation.rs's own tests) ----

// `x=5; echo $x` — the read folds to the literal.
proof fn pin_fold_after_def()
    ensures fold_prog(
        seq![
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
            Stmt::Output { val: Expr::Var(7nat) },
        ],
        Map::empty().insert(7nat, Def { idx: 0, val: 5 }),
    ) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Lit(5) },
    ],
{
    let p = seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Var(7nat) },
    ];
    let defs = Map::empty().insert(7nat, Def { idx: 0, val: 5 });
    assert(defs_sound(p, defs)) by {
        assert(count_writes(p, 7nat) == 1) by {
            count_step(p, 7nat);
            reveal_with_fuel(count_writes, 2);
        };
    };
    assert(fold_suffix(p, p, defs, 0) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Lit(5) },
    ]) by {
        reveal_with_fuel(fold_suffix, 4);
    };
}

// `echo $x; x=5` — the read BEFORE the def must NOT fold.
proof fn pin_refuse_before_def()
    ensures fold_prog(
        seq![
            Stmt::Output { val: Expr::Var(7nat) },
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        ],
        Map::empty().insert(7nat, Def { idx: 1, val: 5 }),
    ) == seq![
        Stmt::Output { val: Expr::Var(7nat) },
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
    ],
{
    let p = seq![
        Stmt::Output { val: Expr::Var(7nat) },
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
    ];
    let defs = Map::empty().insert(7nat, Def { idx: 1, val: 5 });
    assert(defs_sound(p, defs)) by {
        assert(count_writes(p, 7nat) == 1) by {
            count_step(p, 7nat);
            count_step(p.drop_first(), 7nat);
            reveal_with_fuel(count_writes, 2);
        };
    };
    assert(!foldable(defs, 0, 7nat));
    assert(fold_suffix(p, p, defs, 0) == p) by {
        reveal_with_fuel(fold_suffix, 4);
    };
}

// `x=5; x=6; echo $x` — two defs: no sound table entry exists.
proof fn pin_refuse_multi_def()
    ensures count_writes(
        seq![
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(6) },
        ],
        7nat,
    ) == 2,
{
    let p = seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(6) },
    ];
    count_step(p, 7nat);
    count_step(p.drop_first(), 7nat);
    reveal_with_fuel(count_writes, 2);
}

// `x=5; y=$x; echo $y` — the copy `y=$x` is not itself a literal def,
// so reads of y stay unfolded (y's RHS read-of-x still folds in place).
proof fn pin_copy_def_not_folded()
    ensures fold_prog(
        seq![
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
            Stmt::Assign { target: 8nat, rhs: Expr::Var(7nat) },
            Stmt::Output { val: Expr::Var(8nat) },
        ],
        Map::empty().insert(7nat, Def { idx: 0, val: 5 }),
    ) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Assign { target: 8nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Var(8nat) },
    ],
{
    let p = seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Assign { target: 8nat, rhs: Expr::Var(7nat) },
        Stmt::Output { val: Expr::Var(8nat) },
    ];
    let defs = Map::empty().insert(7nat, Def { idx: 0, val: 5 });
    assert(defs_sound(p, defs)) by {
        assert(count_writes(p, 7nat) == 1) by {
            count_step(p, 7nat);
            count_step(p.drop_first(), 7nat);
            count_step(p.drop_first().drop_first(), 7nat);
            reveal_with_fuel(count_writes, 2);
        };
    };
    assert(!defs.dom().contains(8nat));
    assert(fold_suffix(p, p, defs, 0) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Assign { target: 8nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Var(8nat) },
    ]) by {
        reveal_with_fuel(fold_suffix, 6);
    };
}

// An opaque statement is never folded into (the Background/Capture
// refusal): even its reads of foldable vars stay as-is.
proof fn pin_other_opaque()
    ensures fold_prog(
        seq![
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
            Stmt::Other { reads: seq![7nat], effect: seq![Ev::Print(1)] },
        ],
        Map::empty().insert(7nat, Def { idx: 0, val: 5 }),
    ) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Other { reads: seq![7nat], effect: seq![Ev::Print(1)] },
    ],
{
    let p = seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Other { reads: seq![7nat], effect: seq![Ev::Print(1)] },
    ];
    let defs = Map::empty().insert(7nat, Def { idx: 0, val: 5 });
    assert(defs_sound(p, defs)) by {
        assert(count_writes(p, 7nat) == 1) by {
            count_step(p, 7nat);
            reveal_with_fuel(count_writes, 2);
        };
    };
    assert(fold_suffix(p, p, defs, 0) == p) by {
        reveal_with_fuel(fold_suffix, 4);
    };
}

// `x=5; echo $x $x` — both reads fold (the fold set is not one-shot).
proof fn pin_fold_both_reads()
    ensures fold_prog(
        seq![
            Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
            Stmt::Output { val: Expr::Var(7nat) },
            Stmt::Output { val: Expr::Var(7nat) },
        ],
        Map::empty().insert(7nat, Def { idx: 0, val: 5 }),
    ) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Lit(5) },
        Stmt::Output { val: Expr::Lit(5) },
    ],
{
    let p = seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Var(7nat) },
        Stmt::Output { val: Expr::Var(7nat) },
    ];
    let defs = Map::empty().insert(7nat, Def { idx: 0, val: 5 });
    assert(defs_sound(p, defs)) by {
        assert(count_writes(p, 7nat) == 1) by {
            count_step(p, 7nat);
            count_step(p.drop_first(), 7nat);
            count_step(p.drop_first().drop_first(), 7nat);
            reveal_with_fuel(count_writes, 2);
        };
    };
    assert(fold_suffix(p, p, defs, 0) == seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Output { val: Expr::Lit(5) },
        Stmt::Output { val: Expr::Lit(5) },
    ]) by {
        reveal_with_fuel(fold_suffix, 6);
    };
}

// ---- The executed witness: one concrete program, the whole law ----

/// `x=5; y=$x; echo $x` — the program that the generated pin test builds
/// in `src/transforms/copy_propagation_pin_tests.rs`.
pub open spec fn witness_p() -> Seq<Stmt> {
    seq![
        Stmt::Assign { target: 7nat, rhs: Expr::Lit(5) },
        Stmt::Assign { target: 8nat, rhs: Expr::Var(7nat) },
        Stmt::Output { val: Expr::Var(7nat) },
    ]
}

/// x's single literal def (`x=5` at index 0). y is a copy, not a def.
pub open spec fn witness_defs() -> Defs {
    Map::empty().insert(7nat, Def { idx: 0, val: 5 })
}

/// Both read names start bound (a read before any def sees the 0 default).
pub open spec fn witness_init() -> Store {
    Map::empty().insert(7nat, 0int).insert(8nat, 0int)
}

// The law applied to the concrete witness: the copy's RHS read and the
// later echo read both fold, and the run (final store + trace) is
// unchanged. This is the proof-side witness for the generated test.
proof fn pin_fold_chain_keeps_run()
    ensures run(fold_prog(witness_p(), witness_defs()), witness_init())
        == run(witness_p(), witness_init()),
{
    let p = witness_p();
    let defs = witness_defs();
    let init = witness_init();
    assert(defs_sound(p, defs)) by {
        assert(count_writes(p, 7nat) == 1) by {
            count_step(p, 7nat);
            count_step(p.drop_first(), 7nat);
            count_step(p.drop_first().drop_first(), 7nat);
            reveal_with_fuel(count_writes, 2);
        };
    };
    assert(closed_for(p, init)) by {
        assert forall|n: Name| reads_some(p, n) implies init.dom().contains(n) by {
            let i = choose|i: int| 0 <= i < p.len() && stmt_reads(p[i], n);
            assert(0 <= i < 3);
            if i == 0 {
                assert(!stmt_reads(p[0], n));
            } else if i == 1 {
                assert(stmt_reads(p[1], n));
                assert(n == 7nat);
            } else {
                assert(stmt_reads(p[2], n));
                assert(n == 7nat);
            }
        };
    };
    copy_sound_top(p, defs, init);
}

// ═══════════════════════════════════════════════════════════════════════
// §C  THE CENSUS (2026-12-14) — the fidelity bullet above ("the single-def
//     table is a PARAMETER") is closed for the rules below.
//
// The pass does not take "exactly one literal write" on faith: it COUNTS.
// `collect_defs` -> `count_assigns` -> `count_stmt_assigns` walks every
// statement and every expression for write sites (plain assign, array-element
// assign at the BASE name, `Declare` with and without init, the writer
// BUILTINS `typeset/declare/local/export/readonly/read/unset/readarray/
// mapfile` and `let`'s bare arith string, native-arith `x++`/`x=1` inside an
// RHS, and the write positions a condition / loop header / comprehension /
// recv binding contributes) and `eval`/`source`/`.` sets `dynamic`, which
// returns NO table at all. A name enters the table only when its TOTAL count
// is 1 and its one write was a top-level literal.
//
// The bugs this models are the census's own: `unset x` and `read ab` were
// spelled as flags (the dash was stripped before the flag test), so their
// writes were dropped, `count` stayed 1, and the fold substituted a stale
// literal across the write. Both are named theorems in §C.3.
//
// The model is a small grammar, one constructor per counted shape; the
// SEMANTIC side (`log_list`) is the list of writes the statement really
// performs, written from the shell meaning, not by copying the census's
// recursion. `census_counts_every_write` is the agreement law; §C.2 are the
// disqualification rules the fold depends on; §C.4 composes a census entry
// into the `defs_sound` precondition of `copy_sound_top`.
//
// FUEL. Nesting is bounded by `census_fuel` levels so the model is a
// structurally terminating recursion (Verus rejects the mutual statement/list
// recursion). Every shIR shape the census's own tests exercise is at most
// three levels deep; a program nested deeper than the fuel is outside the
// model and the count simply stops there, which is why the agreement law is
// stated for BOTH sides at the same fuel.

pub open spec fn census_fuel() -> nat {
    4nat
}

pub enum CRhs {
    /// a literal (`x=5`), or a `Declare` with no init (`local x` writes "").
    Lit(int),
    /// a read/copy (`x=$y`) — a write, but not a literal def.
    Var,
    /// a native-arith RHS: `i=$((i+1))` also WRITES every name in here.
    Arith(Seq<Name>),
}

pub enum CStmt {
    /// `x=…` at the level it appears (a top-level one can be a def site).
    Assign { target: Name, rhs: CRhs },
    /// `a[i]=…` — the BASE array name is written, never top-level.
    Index { base: Name },
    /// `declare/local/typeset … x=…` (with or without init).
    Declare { names: Seq<Name>, rhs: CRhs },
    /// a writer builtin that receives names instead of assigning them:
    /// `read ab`, `unset x`, `mapfile x`, `readarray x`, …
    Builtin { names: Seq<Name> },
    /// a condition position: `if ((i++))`, `while read x`, `[ … ]`.
    Cond { body: Seq<CStmt> },
    /// a loop header writes its counter every iteration.
    Loop { header: Name, body: Seq<CStmt> },
    /// `for ((init; cond; step)) body` — init runs ONCE, at the caller's
    /// level; cond/step/body repeat or branch.
    ForInit { init: Seq<CStmt>, step: Seq<CStmt>, body: Seq<CStmt> },
    /// a function body / subshell / background / block: never top-level.
    Nested { body: Seq<CStmt> },
    /// `eval`, `source`, `.` — writes anything, so every table is emptied.
    Dynamic,
    /// a statement with no write at all.
    Other,
}

pub struct CWrite {
    pub name: Name,
    /// was this write performed by a TOP-LEVEL statement of the program?
    pub top: bool,
    /// the literal the write stores, when it stores one.
    pub lit: Option<int>,
}

pub open spec fn names_count(ns: Seq<Name>, n: Name) -> nat
    decreases ns.len(),
{
    if ns.len() == 0 {
        0nat
    } else {
        (if ns[0] == n { 1nat } else { 0nat }) + names_count(ns.drop_first(), n)
    }
}

/// The names a native-arith RHS writes.
pub open spec fn arith_count(rhs: CRhs, n: Name) -> nat {
    match rhs {
        CRhs::Arith(ds) => names_count(ds, n),
        _ => 0nat,
    }
}

pub open spec fn rhs_lit(rhs: CRhs) -> Option<int> {
    match rhs {
        CRhs::Lit(v) => Some(v),
        _ => None,
    }
}

// ── the pass side: the census ───────────────────────────────────────

/// `count_assigns`' recursion: the total number of writes of `n`. One term
/// per site the source's `site(...)` call adds; `fuel` bounds nesting.
pub open spec fn census_count(c: Seq<CStmt>, top: bool, n: Name, fuel: nat) -> nat
    decreases fuel, c.len(),
{
    if c.len() == 0 || fuel == 0 {
        0nat
    } else {
        match c[0] {
            CStmt::Assign { target, rhs } => (if target == n { 1nat } else { 0nat })
                + arith_count(rhs, n)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Index { base } => (if base == n { 1nat } else { 0nat })
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Declare { names, .. } => names_count(names, n)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Builtin { names } => names_count(names, n)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Cond { body } => census_count(body, false, n, (fuel - 1) as nat)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Loop { header, body } => (if header == n { 1nat } else { 0nat })
                + census_count(body, false, n, (fuel - 1) as nat)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::ForInit { init, step, body } => census_count(init, top, n, (fuel - 1) as nat)
                + census_count(step, false, n, (fuel - 1) as nat)
                + census_count(body, false, n, (fuel - 1) as nat)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Nested { body } => census_count(body, false, n, (fuel - 1) as nat)
                + census_count(c.drop_first(), top, n, fuel),
            CStmt::Dynamic | CStmt::Other => census_count(c.drop_first(), top, n, fuel),
        }
    }
}

// ── the semantic side: the write log the statement really performs ───

pub open spec fn names_log(ns: Seq<Name>, n: Name, top: bool, lit: Option<int>) -> Seq<CWrite>
    decreases ns.len(),
{
    if ns.len() == 0 {
        seq![]
    } else {
        (if ns[0] == n { seq![CWrite { name: n, top: top, lit: lit }] } else { seq![] })
            + names_log(ns.drop_first(), n, top, lit)
    }
}

pub open spec fn arith_log(rhs: CRhs, n: Name) -> Seq<CWrite> {
    match rhs {
        CRhs::Arith(ds) => names_log(ds, n, false, None),
        _ => seq![],
    }
}

pub open spec fn log_list(c: Seq<CStmt>, top: bool, n: Name, fuel: nat) -> Seq<CWrite>
    decreases fuel, c.len(),
{
    if c.len() == 0 || fuel == 0 {
        seq![]
    } else {
        match c[0] {
            CStmt::Assign { target, rhs } => (if target == n {
                seq![CWrite { name: n, top: top, lit: rhs_lit(rhs) }]
            } else {
                seq![]
            }) + arith_log(rhs, n) + log_list(c.drop_first(), top, n, fuel),
            CStmt::Index { base } => (if base == n {
                seq![CWrite { name: n, top: false, lit: None }]
            } else {
                seq![]
            }) + log_list(c.drop_first(), top, n, fuel),
            CStmt::Declare { names, rhs } => names_log(names, n, top, rhs_lit(rhs))
                + log_list(c.drop_first(), top, n, fuel),
            CStmt::Builtin { names } => names_log(names, n, false, None)
                + log_list(c.drop_first(), top, n, fuel),
            CStmt::Cond { body } => log_list(body, false, n, (fuel - 1) as nat)
                + log_list(c.drop_first(), top, n, fuel),
            CStmt::Loop { header, body } => (if header == n {
                seq![CWrite { name: n, top: false, lit: None }]
            } else {
                seq![]
            }) + log_list(body, false, n, (fuel - 1) as nat)
                + log_list(c.drop_first(), top, n, fuel),
            CStmt::ForInit { init, step, body } => log_list(init, top, n, (fuel - 1) as nat)
                + log_list(step, false, n, (fuel - 1) as nat)
                + log_list(body, false, n, (fuel - 1) as nat)
                + log_list(c.drop_first(), top, n, fuel),
            CStmt::Nested { body } => log_list(body, false, n, (fuel - 1) as nat)
                + log_list(c.drop_first(), top, n, fuel),
            CStmt::Dynamic | CStmt::Other => log_list(c.drop_first(), top, n, fuel),
        }
    }
}

pub open spec fn log_count(l: Seq<CWrite>, n: Name) -> nat
    decreases l.len(),
{
    if l.len() == 0 {
        0nat
    } else {
        (if l[0].name == n { 1nat } else { 0nat }) + log_count(l.drop_first(), n)
    }
}

// ── the gate: dynamic, count == 1, top-level literal site ─────────────

pub open spec fn has_dynamic(c: Seq<CStmt>, fuel: nat) -> bool
    decreases fuel, c.len(),
{
    if c.len() == 0 || fuel == 0 {
        false
    } else {
        (match c[0] {
            CStmt::Dynamic => true,
            CStmt::Cond { body } => has_dynamic(body, (fuel - 1) as nat),
            CStmt::Loop { body, .. } => has_dynamic(body, (fuel - 1) as nat),
            CStmt::ForInit { init, step, body } => has_dynamic(init, (fuel - 1) as nat)
                || has_dynamic(step, (fuel - 1) as nat)
                || has_dynamic(body, (fuel - 1) as nat),
            CStmt::Nested { body } => has_dynamic(body, (fuel - 1) as nat),
            _ => false,
        }) || has_dynamic(c.drop_first(), fuel)
    }
}

/// `c[i]` is a TOP-LEVEL `n = v` literal assign — the only shape that can
/// become a def site (a nested one has no program index).
pub open spec fn is_lit_site(st: CStmt, n: Name, v: int) -> bool {
    match st {
        CStmt::Assign { target, rhs } => target == n && rhs == CRhs::Lit(v),
        _ => false,
    }
}

pub open spec fn has_site(c: Seq<CStmt>, n: Name, v: int, i: int) -> bool {
    0 <= i && i < c.len() && is_lit_site(c[i], n, v)
}

/// THE TABLE GATE, as `collect_defs` composes it: no dynamic statement, the
/// census counted exactly one write, and that write is a top-level literal.
pub open spec fn census_def(c: Seq<CStmt>, n: Name, i: int, v: int) -> bool {
    !has_dynamic(c, census_fuel()) && census_count(c, true, n, census_fuel()) == 1
        && has_site(c, n, v, i)
}

// ── the flattening used to tie the census to `defs_sound` ────────────

pub open spec fn to_expr(rhs: CRhs) -> Expr {
    match rhs {
        CRhs::Lit(v) => Expr::Lit(v),
        _ => Expr::Var(0),
    }
}

/// The flat `Stmt` program the soundness law runs on: top-level assigns
/// keep their identity, every other counted shape is an opaque `Other`
/// (it can write, but it is not a def site the fold uses).
pub open spec fn flat_stmt(st: CStmt) -> Stmt {
    match st {
        CStmt::Assign { target, rhs } => Stmt::Assign { target, rhs: to_expr(rhs) },
        _ => Stmt::Other { reads: seq![], effect: seq![] },
    }
}

pub open spec fn flat(c: Seq<CStmt>) -> Seq<Stmt>
    decreases c.len(),
{
    if c.len() == 0 {
        seq![]
    } else {
        seq![flat_stmt(c[0])].add(flat(c.drop_first()))
    }
}

pub open spec fn is_assign_to(st: CStmt, n: Name) -> bool {
    match st {
        CStmt::Assign { target, .. } => target == n,
        _ => false,
    }
}

/// Top-level assign sites of `n` — what `count_writes` can see.
pub open spec fn top_assign_count(c: Seq<CStmt>, n: Name) -> nat
    decreases c.len(),
{
    if c.len() == 0 {
        0nat
    } else {
        (if is_assign_to(c[0], n) { 1nat } else { 0nat })
            + top_assign_count(c.drop_first(), n)
    }
}

// ═══════════════════════════════════════════════════════════════════════
// §C.1  agreement: the census counts every write the statement performs
// ═══════════════════════════════════════════════════════════════════════

proof fn log_count_add(a: Seq<CWrite>, b: Seq<CWrite>, n: Name)
    ensures log_count(a.add(b), n) == log_count(a, n) + log_count(b, n),
    decreases a.len(),
{
    if a.len() == 0 {
    } else {
        log_count_add(a.drop_first(), b, n);
        assert(a.add(b)[0] == a[0]);
        assert(a.add(b).drop_first() == a.drop_first().add(b));
    }
}

proof fn names_agree(ns: Seq<Name>, n: Name, top: bool, lit: Option<int>)
    ensures log_count(names_log(ns, n, top, lit), n) == names_count(ns, n),
    decreases ns.len(),
{
    if ns.len() == 0 {
        reveal_with_fuel(names_log, 2);
        reveal_with_fuel(log_count, 3);
        reveal_with_fuel(names_count, 2);
    } else {
        reveal_with_fuel(names_log, 2);
        reveal_with_fuel(log_count, 3);
        reveal_with_fuel(names_count, 2);
        names_agree(ns.drop_first(), n, top, lit);
        if ns[0] == n {
            assert(names_log(ns, n, top, lit)
                == seq![CWrite { name: n, top: top, lit: lit }]
                    + names_log(ns.drop_first(), n, top, lit));
            log_count_add(
                seq![CWrite { name: n, top: top, lit: lit }],
                names_log(ns.drop_first(), n, top, lit),
                n,
            );
            assert(log_count(seq![CWrite { name: n, top: top, lit: lit }], n) == 1);
        } else {
            assert(names_log(ns, n, top, lit)
                == seq![] + names_log(ns.drop_first(), n, top, lit));
            log_count_add(
                seq![],
                names_log(ns.drop_first(), n, top, lit),
                n,
            );
            assert(log_count(seq![], n) == 0);
        }
    }
}

/// THE AGREEMENT LAW: for every statement list, level, name and fuel, the
/// pass's counter equals the number of writes the program really performs
/// (both sides truncate at the same fuel).
pub proof fn census_counts_every_write(c: Seq<CStmt>, top: bool, n: Name, fuel: nat)
    ensures census_count(c, top, n, fuel) == log_count(log_list(c, top, n, fuel), n),
    decreases fuel, c.len(),
{
    if c.len() == 0 || fuel == 0 {
        reveal_with_fuel(census_count, 2);
        reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
    } else {
        census_counts_every_write(c.drop_first(), top, n, fuel);
        let tail_log = log_list(c.drop_first(), top, n, fuel);
        match c[0] {
            CStmt::Assign { target, rhs } => {
                match rhs {
                    CRhs::Arith(ds) => names_agree(ds, n, false, None),
                    _ => {},
                }
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
                reveal_with_fuel(log_count, 3);
                let wlog = if target == n {
                    seq![CWrite { name: n, top: top, lit: rhs_lit(rhs) }]
                } else {
                    seq![]
                };
                let alog = arith_log(rhs, n);
                let head_log = wlog + alog;
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
                log_count_add(wlog, alog, n);
                if target == n {
                    assert(log_count(wlog, n) == 1);
                } else {
                    assert(log_count(wlog, n) == 0);
                }
                match rhs {
                    CRhs::Arith(ds) => {
                        assert(alog == names_log(ds, n, false, None));
                        assert(arith_count(rhs, n) == names_count(ds, n));
                        assert(log_count(alog, n) == names_count(ds, n));
                    }
                    _ => {
                        assert(alog == seq![]);
                        assert(arith_count(rhs, n) == 0);
                        assert(log_count(alog, n) == 0);
                    }
                }
                assert(census_count(c, top, n, fuel) == log_count(head_log + tail_log, n));
            }
            CStmt::Index { base } => {
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
                reveal_with_fuel(log_count, 3);
                let wlog = if base == n {
                    seq![CWrite { name: n, top: false, lit: None }]
                } else {
                    seq![]
                };
                assert(log_list(c, top, n, fuel) == wlog + tail_log);
                log_count_add(wlog, tail_log, n);
                if base == n {
                    assert(log_count(wlog, n) == 1);
                } else {
                    assert(log_count(wlog, n) == 0);
                }
                assert(census_count(c, top, n, fuel) == log_count(wlog + tail_log, n));
            }
            CStmt::Declare { names, rhs } => {
                names_agree(names, n, top, rhs_lit(rhs));
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                let head_log = names_log(names, n, top, rhs_lit(rhs));
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
            }
            CStmt::Builtin { names } => {
                names_agree(names, n, false, None);
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                let head_log = names_log(names, n, false, None);
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
            }
            CStmt::Cond { body } => {
                census_counts_every_write(body, false, n, (fuel - 1) as nat);
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                let head_log = log_list(body, false, n, (fuel - 1) as nat);
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
            }
            CStmt::Loop { header, body } => {
                census_counts_every_write(body, false, n, (fuel - 1) as nat);
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                let head_log = (if header == n {
                    seq![CWrite { name: n, top: false, lit: None }]
                } else {
                    seq![]
                }) + log_list(body, false, n, (fuel - 1) as nat);
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
                log_count_add(
                    if header == n {
                        seq![CWrite { name: n, top: false, lit: None }]
                    } else {
                        seq![]
                    },
                    log_list(body, false, n, (fuel - 1) as nat),
                    n,
                );
                if header == n {
                    assert(log_count(seq![CWrite { name: n, top: false, lit: None }], n) == 1);
                } else {
                    assert(log_count(seq![], n) == 0);
                }
            }
            CStmt::ForInit { init, step, body } => {
                census_counts_every_write(init, top, n, (fuel - 1) as nat);
                census_counts_every_write(step, false, n, (fuel - 1) as nat);
                census_counts_every_write(body, false, n, (fuel - 1) as nat);
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                let head_log = log_list(init, top, n, (fuel - 1) as nat)
                    + log_list(step, false, n, (fuel - 1) as nat)
                    + log_list(body, false, n, (fuel - 1) as nat);
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
                log_count_add(
                    log_list(init, top, n, (fuel - 1) as nat),
                    log_list(step, false, n, (fuel - 1) as nat),
                    n,
                );
                log_count_add(
                    log_list(init, top, n, (fuel - 1) as nat)
                        + log_list(step, false, n, (fuel - 1) as nat),
                    log_list(body, false, n, (fuel - 1) as nat),
                    n,
                );
            }
            CStmt::Nested { body } => {
                census_counts_every_write(body, false, n, (fuel - 1) as nat);
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                let head_log = log_list(body, false, n, (fuel - 1) as nat);
                assert(log_list(c, top, n, fuel) == head_log + tail_log);
                log_count_add(head_log, tail_log, n);
            }
            CStmt::Dynamic | CStmt::Other => {
                reveal_with_fuel(census_count, 2);
                reveal_with_fuel(log_list, 2);
        reveal_with_fuel(log_count, 3);
                assert(log_list(c, top, n, fuel) == tail_log);
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════
// §C.2  the disqualification rules the fold depends on
// ═══════════════════════════════════════════════════════════════════════

/// The gate's first clause: a table entry means the census counted ONE write.
pub proof fn census_def_is_one_write(c: Seq<CStmt>, n: Name, i: int, v: int)
    requires census_def(c, n, i, v),
    ensures census_count(c, true, n, census_fuel()) == 1,
        log_count(log_list(c, true, n, census_fuel()), n) == 1,
{
    census_counts_every_write(c, true, n, census_fuel());
}

/// The gate's second clause: the one write is a top-level literal assign,
/// so it has a program index the def table can name.
pub proof fn census_def_site_is_top_level_literal(c: Seq<CStmt>, n: Name, i: int, v: int)
    requires census_def(c, n, i, v),
    ensures 0 <= i < c.len(), is_lit_site(c[i], n, v),
{
}

/// A name whose census is not exactly one write has NO table entry.
pub proof fn not_single_write_is_refused(c: Seq<CStmt>, n: Name, i: int, v: int)
    requires census_count(c, true, n, census_fuel()) != 1,
    ensures !census_def(c, n, i, v),
{
}

/// A dynamic statement (`eval`/`source`/`.`) empties the whole table.
pub proof fn dynamic_refuses_all(c: Seq<CStmt>, n: Name, i: int, v: int)
    requires has_dynamic(c, census_fuel()),
    ensures !census_def(c, n, i, v),
{
}

// ── top-level assign sites bounded by the census ─────────────────────

proof fn top_assign_le_census(c: Seq<CStmt>, n: Name, fuel: nat)
    requires fuel > 0,
    ensures top_assign_count(c, n) <= census_count(c, true, n, fuel),
    decreases c.len(),
{
    if c.len() == 0 {
        reveal_with_fuel(census_count, 2);
        reveal_with_fuel(top_assign_count, 2);
    } else {
        reveal_with_fuel(census_count, 2);
        reveal_with_fuel(top_assign_count, 2);
        top_assign_le_census(c.drop_first(), n, fuel);
        if is_assign_to(c[0], n) {
            match c[0] {
                CStmt::Assign { target, rhs } => {
                    match rhs {
                        CRhs::Arith(ds) => {
                            assert(arith_count(rhs, n) >= 0);
                        }
                        _ => {},
                    }
                }
                _ => {},
            }
        }
    }
}

/// Two distinct top-level literal sites give the census at least TWO writes,
/// so the second one can never be folded across.
pub proof fn two_sites_refuse(c: Seq<CStmt>, n: Name, v: int, i: int, j: int)
    requires
        has_site(c, n, v, i),
        0 <= j < c.len(),
        i != j,
        is_assign_to(c[j], n),
    ensures !census_def(c, n, i, v),
{
    top_assign_count_ge_two(c, n, i, j);
    top_assign_le_census(c, n, census_fuel());
    assert(census_count(c, true, n, census_fuel()) >= 2);
}

proof fn top_assign_count_ge_two(c: Seq<CStmt>, n: Name, i: int, j: int)
    requires
        0 <= i < c.len(),
        is_assign_to(c[i], n),
        0 <= j < c.len(),
        is_assign_to(c[j], n),
        i != j,
    ensures top_assign_count(c, n) >= 2,
    decreases c.len(),
{
    if i == 0 && j == 0 {
        assert(false);
    } else if i == 0 {
        assert(i < j);
        reveal_with_fuel(top_assign_count, 2);
        top_assign_count_ge_one(c.drop_first(), n, j - 1);
    } else if j == 0 {
        assert(j < i);
        reveal_with_fuel(top_assign_count, 2);
        top_assign_count_ge_one(c.drop_first(), n, i - 1);
    } else {
        reveal_with_fuel(top_assign_count, 2);
        top_assign_count_ge_two(c.drop_first(), n, i - 1, j - 1);
    }
}

proof fn top_assign_count_ge_one(c: Seq<CStmt>, n: Name, i: int)
    requires 0 <= i < c.len(), is_assign_to(c[i], n),
    ensures top_assign_count(c, n) >= 1,
    decreases c.len(),
{
    reveal_with_fuel(top_assign_count, 2);
    if i > 0 {
        top_assign_count_ge_one(c.drop_first(), n, i - 1);
    }
}

// ═══════════════════════════════════════════════════════════════════════
// §C.3  the bug-shaped corollaries: what the census must see
// ═══════════════════════════════════════════════════════════════════════

/// `x=1; unset x; echo $x` — the `unset` write is a second write, so `x` is
/// not a def and the read keeps the shell's (now unset) value.
pub proof fn unset_makes_it_multi_def()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 1nat, rhs: CRhs::Lit(1) },
            CStmt::Builtin { names: seq![1nat] },
        ],
        1nat,
        0,
        1,
    ),
{
    let c = seq![
        CStmt::Assign { target: 1nat, rhs: CRhs::Lit(1) },
        CStmt::Builtin { names: seq![1nat] },
    ];
    assert(census_count(c, true, 1nat, census_fuel()) == 2) by {
        reveal_with_fuel(census_count, 4);
        reveal_with_fuel(names_count, 2);
    };
}

/// `ab=1; read ab` — `read` RECEIVES a value, so it is a write. The flag test
/// used to read the dash-stripped word, so `ab` looked like a flag `-ab`.
pub proof fn read_makes_it_multi_def()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 2nat, rhs: CRhs::Lit(1) },
            CStmt::Builtin { names: seq![2nat] },
        ],
        2nat,
        0,
        1,
    ),
{
    let c = seq![
        CStmt::Assign { target: 2nat, rhs: CRhs::Lit(1) },
        CStmt::Builtin { names: seq![2nat] },
    ];
    assert(census_count(c, true, 2nat, census_fuel()) == 2) by {
        reveal_with_fuel(census_count, 4);
        reveal_with_fuel(names_count, 2);
    };
}

/// `i=0; i=$((i+1))` — a native-arith RHS writes its names as well as the
/// target, so the second statement alone is already two writes of `i`.
pub proof fn arith_write_makes_it_multi_def()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 3nat, rhs: CRhs::Lit(0) },
            CStmt::Assign { target: 3nat, rhs: CRhs::Arith(seq![3nat]) },
        ],
        3nat,
        0,
        0,
    ),
{
    let c = seq![
        CStmt::Assign { target: 3nat, rhs: CRhs::Lit(0) },
        CStmt::Assign { target: 3nat, rhs: CRhs::Arith(seq![3nat]) },
    ];
    assert(census_count(c, true, 3nat, census_fuel()) == 3) by {
        reveal_with_fuel(census_count, 4);
        reveal_with_fuel(names_count, 2);
    };
}

/// `i=0; if ((i++)); then :; fi` — a write in a CONDITION may run zero
/// times, so it is never a def itself, but it makes `i` multi-def.
pub proof fn cond_write_makes_it_multi_def()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 3nat, rhs: CRhs::Lit(0) },
            CStmt::Cond {
                body: seq![CStmt::Assign { target: 3nat, rhs: CRhs::Arith(seq![3nat]) }],
            },
        ],
        3nat,
        0,
        0,
    ),
{
    let c = seq![
        CStmt::Assign { target: 3nat, rhs: CRhs::Lit(0) },
        CStmt::Cond {
            body: seq![CStmt::Assign { target: 3nat, rhs: CRhs::Arith(seq![3nat]) }],
        },
    ];
    assert(census_count(c, true, 3nat, census_fuel()) == 3) by {
        reveal_with_fuel(census_count, 6);
        reveal_with_fuel(names_count, 2);
    };
}

/// `i=0; for ((;;))` — the loop header writes `i` every iteration.
pub proof fn header_write_makes_it_multi_def()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 4nat, rhs: CRhs::Lit(0) },
            CStmt::Loop { header: 4nat, body: seq![] },
        ],
        4nat,
        0,
        0,
    ),
{
    let c = seq![
        CStmt::Assign { target: 4nat, rhs: CRhs::Lit(0) },
        CStmt::Loop { header: 4nat, body: seq![] },
    ];
    assert(census_count(c, true, 4nat, census_fuel()) == 2) by {
        reveal_with_fuel(census_count, 4);
    };
}

/// `a=1; a[0]=2` — an array-element write is a write of the BASE name.
pub proof fn index_write_makes_it_multi_def()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 5nat, rhs: CRhs::Lit(1) },
            CStmt::Index { base: 5nat },
        ],
        5nat,
        0,
        1,
    ),
{
    let c = seq![
        CStmt::Assign { target: 5nat, rhs: CRhs::Lit(1) },
        CStmt::Index { base: 5nat },
    ];
    assert(census_count(c, true, 5nat, census_fuel()) == 2) by {
        reveal_with_fuel(census_count, 4);
    };
}

/// `x=1; x=2` — the plain multi-def case.
pub proof fn second_site_refused()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 1nat, rhs: CRhs::Lit(1) },
            CStmt::Assign { target: 1nat, rhs: CRhs::Lit(2) },
        ],
        1nat,
        0,
        1,
    ),
{
    let c = seq![
        CStmt::Assign { target: 1nat, rhs: CRhs::Lit(1) },
        CStmt::Assign { target: 1nat, rhs: CRhs::Lit(2) },
    ];
    assert(census_count(c, true, 1nat, census_fuel()) == 2) by {
        reveal_with_fuel(census_count, 4);
    };
}

/// A NESTED literal assign IS counted (so the name is multi-def when an
/// outer write exists) and can never be a def site itself.
pub proof fn nested_write_is_counted_but_not_a_site()
    ensures census_count(
            seq![CStmt::Nested {
                body: seq![CStmt::Assign { target: 6nat, rhs: CRhs::Lit(1) }],
            }],
            true,
            6nat,
            census_fuel(),
        ) == 1,
        !census_def(
            seq![
                CStmt::Assign { target: 6nat, rhs: CRhs::Lit(0) },
                CStmt::Nested {
                    body: seq![CStmt::Assign { target: 6nat, rhs: CRhs::Lit(1) }],
                },
            ],
            6nat,
            0,
            0,
        ),
{
    reveal_with_fuel(census_count, 6);
    assert(census_count(
        seq![CStmt::Nested {
            body: seq![CStmt::Assign { target: 6nat, rhs: CRhs::Lit(1) }],
        }],
        true,
        6nat,
        census_fuel(),
    ) == 1);
    assert(census_count(
        seq![
            CStmt::Assign { target: 6nat, rhs: CRhs::Lit(0) },
            CStmt::Nested {
                body: seq![CStmt::Assign { target: 6nat, rhs: CRhs::Lit(1) }],
            },
        ],
        true,
        6nat,
        census_fuel(),
    ) == 2);
}

/// `eval` anywhere: no table at all, whatever the count says.
pub proof fn dynamic_empties_the_table()
    ensures !census_def(
        seq![
            CStmt::Assign { target: 1nat, rhs: CRhs::Lit(1) },
            CStmt::Dynamic,
        ],
        1nat,
        0,
        1,
    ),
{
    reveal_with_fuel(has_dynamic, 3);
}

// ═══════════════════════════════════════════════════════════════════════
// §C.4  composition: a census entry IS a sound def table
// ═══════════════════════════════════════════════════════════════════════

proof fn flat_len(c: Seq<CStmt>)
    ensures flat(c).len() == c.len(),
    decreases c.len(),
{
    if c.len() == 0 {
    } else {
        flat_len(c.drop_first());
    }
}

proof fn flat_head(c: Seq<CStmt>)
    requires c.len() > 0,
    ensures flat(c)[0] == flat_stmt(c[0]),
{
    reveal_with_fuel(flat, 2);
}

proof fn flat_drop(c: Seq<CStmt>)
    requires c.len() > 0,
    ensures flat(c).drop_first() == flat(c.drop_first()),
{
    let h = flat_stmt(c[0]);
    reveal_with_fuel(flat, 2);
    assert(flat(c) == seq![h].add(flat(c.drop_first())));
    assert forall|i: int| 0 <= i < flat(c.drop_first()).len() implies
        #[trigger] seq![h].add(flat(c.drop_first())).drop_first()[i]
            == flat(c.drop_first())[i] by {
    };
}

proof fn flat_at(c: Seq<CStmt>, k: int)
    requires 0 <= k < c.len(),
    ensures flat(c)[k] == flat_stmt(c[k]),
    decreases c.len(),
{
    reveal_with_fuel(flat, 2);
    if k == 0 {
        flat_head(c);
    } else {
        flat_drop(c);
        let h = flat_stmt(c[0]);
        let t = flat(c.drop_first());
        assert(flat(c) == seq![h].add(t));
        assert(seq![h].len() == 1);
        flat_len(c.drop_first());
        assert(t.len() == c.len() - 1);
        assert(0 <= k - 1 < t.len());
        assert(seq![h].add(t)[k] == t[k - 1]);
        flat_at(c.drop_first(), k - 1);
        assert(t[k - 1] == flat_stmt(c.drop_first()[k - 1]));
        assert(c.drop_first()[k - 1] == c[k]);
        assert(flat_stmt(c.drop_first()[k - 1]) == flat_stmt(c[k]));
    }
}

proof fn count_writes_flat(c: Seq<CStmt>, n: Name)
    ensures count_writes(flat(c), n) == top_assign_count(c, n),
    decreases c.len(),
{
    if c.len() == 0 {
        reveal_with_fuel(flat, 2);
        reveal_with_fuel(count_writes, 2);
        reveal_with_fuel(top_assign_count, 2);
    } else {
        flat_head(c);
        flat_drop(c);
        count_writes_flat(c.drop_first(), n);
        assert(stmt_writes(flat(c)[0], n) == is_assign_to(c[0], n)) by {
            match c[0] {
                CStmt::Assign { .. } => {},
                _ => {},
            }
        };
        count_step(flat(c), n);
        reveal_with_fuel(top_assign_count, 2);
    }
}

/// A census entry is exactly the precondition `defs_sound` needs: the
/// program's unique write of `n` is the literal assign at index `i`.
pub proof fn census_def_implies_defs_sound(c: Seq<CStmt>, n: Name, i: int, v: int)
    requires census_def(c, n, i, v),
    ensures defs_sound(flat(c), Map::empty().insert(n, Def { idx: i, val: v })),
{
    census_def_site_is_top_level_literal(c, n, i, v);
    flat_len(c);
    count_writes_flat(c, n);
    assert(is_assign_to(c[i], n));
    top_assign_count_ge_one(c, n, i);
    top_assign_le_census(c, n, census_fuel());
    assert(top_assign_count(c, n) == 1);
    assert forall|m: Name| Map::empty().insert(n, Def { idx: i, val: v }).dom().contains(m)
        implies {
            let d = Map::empty().insert(n, Def { idx: i, val: v })[m];
            0 <= d.idx && d.idx < flat(c).len() && is_lit_assign(flat(c)[d.idx], m, d.val)
                && count_writes(flat(c), m) == 1
        } by {
        if m == n {
            flat_at(c, i);
            assert(is_lit_assign(flat_stmt(c[i]), n, v)) by {
                match c[i] {
                    CStmt::Assign { target, rhs } => {
                        assert(rhs == CRhs::Lit(v));
                        assert(to_expr(rhs) == Expr::Lit(v));
                    }
                    _ => {},
                }
            };
            assert(flat(c).len() == c.len());
        }
    };
}

/// The soundness law with the census as the table's source: no parameter
/// hypothesis about "exactly one write" is left to the caller.
pub proof fn copy_sound_from_census(c: Seq<CStmt>, n: Name, i: int, v: int, init: Store)
    requires census_def(c, n, i, v), closed_for(flat(c), init),
    ensures run(
        fold_prog(flat(c), Map::empty().insert(n, Def { idx: i, val: v })),
        init,
    ) == run(flat(c), init),
{
    census_def_implies_defs_sound(c, n, i, v);
    copy_sound_top(flat(c), Map::empty().insert(n, Def { idx: i, val: v }), init);
}

fn main() {}

}
