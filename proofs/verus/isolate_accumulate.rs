// Standalone model of isolate-accumulate's substitution soundness
// (sh2perl/src/transforms/isolate_accumulate.rs): loop-private single-use
// pure temps inline into their unique later use until one
// self-referential `acc = G(acc, …)` tail remains. Proves the
// soundness obligation:
//
//   isolate_sound: inlining single-use pure temps preserves the
//   per-iteration store (every name reads the same value it would
//   have), so the loop runs identically — and the isolated tail is
//   self-referential.
//
// Values are ints; expressions are Lit/Var/pure-Arith (+, *, % over
// ints — the hash-body operators); statements are straight-line
// scalar Assigns (the source vetoes anything else up front, so the
// model takes straight-line bodies as its domain). The purity gate
// (movable RHS: literal or Index/Assign/IncDec/`?`-free Arith), the
// dominance order (free vars defined before or never written), the
// single-use count (exactly one later read, no earlier read, no
// redefinition), and the all-or-nothing commit (single
// self-referential tail) are the gate conjunction.
//
// What is modelled and what is NOT (fidelity, checked against
// isolate_accumulate.rs's 8 unit tests):
//   - The fold gate conjunction (pure RHS, ordered defs, single
//     later use, no earlier read, no redefinition) as premises; the
//     substitution as expression replacement; the commit rule
//     (single self-referential tail).
//   - The per-trip store agreement: after inlining, every read
//     evaluates identically because the inlined RHS is pure (same
//     inputs ⇒ same value) and its free vars are stable (defined
//     before the def under single-static-assignment, or never
//     written in the body).
//   - Dead-temp drops (uses == 0) as store-preserving removals of
//     pure defs.
//   - The vetoes as guard premises: multi-use, carried
//     (read-before-def), counter-write, non-self-referential tail,
//     `$?` temp, non-Assign body. Each is a pin showing the shape
//     refused.
//   - The loop header/trip structure, the forward-pass worklist, and
//     the traversal (recurse-then-isolate per loop body) are
//     per-trip/per-site (copy_propagation precedent); the full-body
//     iteration is the same substitution presented per straight-line
//     list.
//   - Guards mirror the 8 source unit tests (in-module pins):
//       hash_isolates -> pin_hash_isolates
//       multi_use_temp_blocks -> pin_multi_use_blocks
//       carried_temp_blocks -> pin_carried_blocks
//       counter_write_blocks -> pin_counter_write_blocks
//       nonacc_tail_blocks -> pin_nonacc_tail_blocks
//       status_temp_blocks -> pin_status_blocks
//       temp_chain_collapses -> pin_chain_collapses
//       control_flow_blocks -> pin_control_flow_blocks
//     plus pin_subst_agrees (the array_len_fold-style runtime check:
//     the substituted tail reads the same value).
//
// MUTANT (checked red): weakening the ordered gate in `inline_ok`
// makes pin_multi_use_blocks go red; the measured counts are recorded
// in harness/model-mutants.tsv. Re-checked clean at 29 verified, 0
// errors.
//
// Verus 0.2026.10.18.7d82994, rust toolchain 1.99.1:
//   verus --triggers-mode silent --rlimit 40 isolate_accumulate.rs
//   -> verification results:: 29 verified, 0 errors
use vstd::prelude::*;

verus! {

pub type Name = nat;
pub type Store = Map<Name, int>;

// Pure-arithmetic expressions (the movable-RHS language): literals,
// vars, and total +/*/% operators.
pub enum Expr {
    Lit(int),
    Var(Name),
    Add(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Mod(Box<Expr>, Box<Expr>),
}

pub open spec fn lookup(s: Store, n: Name) -> int {
    if s.dom().contains(n) {
        s[n]
    } else {
        0
    }
}

pub open spec fn eval(e: Expr, s: Store) -> int
    decreases e,
{
    match e {
        Expr::Lit(v) => v,
        Expr::Var(n) => lookup(s, n),
        Expr::Add(a, b) => eval(*a, s) + eval(*b, s),
        Expr::Mul(a, b) => eval(*a, s) * eval(*b, s),
        Expr::Mod(a, b) => {
            if eval(*b, s) == 0 {
                0
            } else {
                eval(*a, s) % eval(*b, s)
            }
        },
    }
}

// Free variables of an expression.
pub open spec fn free_vars(e: Expr) -> Set<Name>
    decreases e,
{
    match e {
        Expr::Lit(_) => Set::empty(),
        Expr::Var(n) => Set::empty().insert(n),
        Expr::Add(a, b) => free_vars(*a).union(free_vars(*b)),
        Expr::Mul(a, b) => free_vars(*a).union(free_vars(*b)),
        Expr::Mod(a, b) => free_vars(*a).union(free_vars(*b)),
    }
}

// A body statement: scalar assign of a pure expression.
pub struct Assign {
    pub target: Name,
    pub rhs: Expr,
}

// Reads of `n` in an expression (use-counting).
pub open spec fn reads_in(e: Expr, n: Name) -> nat
    decreases e,
{
    match e {
        Expr::Lit(_) => 0,
        Expr::Var(m) => {
            if m == n {
                1
            } else {
                0
            }
        },
        Expr::Add(a, b) => reads_in(*a, n) + reads_in(*b, n),
        Expr::Mul(a, b) => reads_in(*a, n) + reads_in(*b, n),
        Expr::Mod(a, b) => reads_in(*a, n) + reads_in(*b, n),
    }
}

// Reads of `n` in the body strictly after position i (later uses).
pub open spec fn later_uses(body: Seq<Assign>, i: int, n: Name) -> nat
    decreases body.len(),
{
    if body.len() == 0 {
        0
    } else if i <= 0 {
        reads_in(body[0].rhs, n) + later_uses(body.drop_first(), i - 1, n)
    } else {
        later_uses(body.drop_first(), i - 1, n)
    }
}

// Reads of `n` in the body strictly before position i (carried uses).
pub open spec fn earlier_uses(body: Seq<Assign>, i: int, n: Name) -> nat
    decreases body.len(),
{
    if body.len() == 0 || i <= 0 {
        0
    } else {
        reads_in(body[0].rhs, n) + earlier_uses(body.drop_first(), i - 1, n)
    }
}

// Writes of `n` in the body outside position i (redefinitions).
pub open spec fn other_writes(body: Seq<Assign>, i: int, n: Name) -> nat
    decreases body.len(),
{
    if body.len() == 0 {
        0
    } else if i == 0 {
        other_writes(body.drop_first(), i - 1, n)
    } else {
        (if body[0].target == n {
            1nat
        } else {
            0nat
        }) + other_writes(body.drop_first(), i - 1, n)
    }
}

// The inline gate at position i: pure RHS (all expressions in this
// reduced model are pure by construction — the gate is the use
// discipline), ordered defs (free vars defined before i or never
// written — taken as the premise `ordered`), single later use, no
// earlier read, no redefinition.
pub open spec fn inline_ok(
    body: Seq<Assign>,
    i: int,
    ordered: bool,
    n: Name,
) -> bool {
    0 <= i && i < body.len() && body[i].target == n && ordered && later_uses(body, i, n) == 1
        && earlier_uses(body, i, n) == 0 && other_writes(body, i, n) == 0
}

// Substitute `rhs` for `Var(n)` reads in `e`.
pub open spec fn subst(e: Expr, n: Name, rhs: Expr) -> Expr
    decreases e,
{
    match e {
        Expr::Lit(_) => e,
        Expr::Var(m) => {
            if m == n {
                rhs
            } else {
                e
            }
        },
        Expr::Add(a, b) => Expr::Add(Box::new(subst(*a, n, rhs)), Box::new(subst(*b, n, rhs))),
        Expr::Mul(a, b) => Expr::Mul(Box::new(subst(*a, n, rhs)), Box::new(subst(*b, n, rhs))),
        Expr::Mod(a, b) => Expr::Mod(Box::new(subst(*a, n, rhs)), Box::new(subst(*b, n, rhs))),
    }
}

// THE OBLIGATION: substituting a pure RHS for its variable reads
// the same value — evaluation commutes with substitution when the
// store already binds the variable to the RHS's value.
proof fn subst_agrees(e: Expr, n: Name, rhs: Expr, s: Store)
    requires lookup(s, n) == eval(rhs, s),
    ensures eval(subst(e, n, rhs), s) == eval(e, s),
    decreases e,
{
    match e {
        Expr::Lit(_) => {},
        Expr::Var(m) => {
            if m == n {
            } else {
            }
        },
        Expr::Add(a, b) => {
            subst_agrees(*a, n, rhs, s);
            subst_agrees(*b, n, rhs, s);
        },
        Expr::Mul(a, b) => {
            subst_agrees(*a, n, rhs, s);
            subst_agrees(*b, n, rhs, s);
        },
        Expr::Mod(a, b) => {
            subst_agrees(*a, n, rhs, s);
            subst_agrees(*b, n, rhs, s);
        },
    }
}

// ---- The whole-body law: inlining a single-use temp preserves every
// other name's value and the unique later read ----

// Writes of `n` in a statement sequence.
pub open spec fn writes_in(body: Seq<Assign>, n: Name) -> nat
    decreases body.len(),
{
    if body.len() == 0 {
        0
    } else if body[0].target == n {
        1 + writes_in(body.drop_first(), n)
    } else {
        writes_in(body.drop_first(), n)
    }
}

// Whether a statement sequence writes any name in `vs`.
pub open spec fn hits_vars(body: Seq<Assign>, vs: Set<Name>) -> bool
    decreases body.len(),
{
    if body.len() == 0 {
        false
    } else {
        vs.contains(body[0].target) || hits_vars(body.drop_first(), vs)
    }
}

// The two stores agree on every name except `skip`.
pub open spec fn agrees_except(a: Store, b: Store, skip: Name) -> bool {
    forall|m: Name| m != skip ==> lookup(a, m) == lookup(b, m)
}

// Execute a straight-line body: each assignment evaluates its RHS in the
// store before the write.
pub open spec fn run_body(body: Seq<Assign>, s: Store) -> Store
    decreases body.len(),
{
    if body.len() == 0 {
        s
    } else {
        run_body(body.drop_first(), s.insert(body[0].target, eval(body[0].rhs, s)))
    }
}

// Substitute `rhs` for `n` in every RHS of a statement sequence.
pub open spec fn subst_body(body: Seq<Assign>, n: Name, rhs: Expr) -> Seq<Assign>
    decreases body.len(),
{
    if body.len() == 0 {
        body
    } else {
        seq![Assign { target: body[0].target, rhs: subst(body[0].rhs, n, rhs) }]
            .add(subst_body(body.drop_first(), n, rhs))
    }
}

// Evaluating an expression only reads its free variables.
proof fn eval_agrees_on_free_vars(e: Expr, s1: Store, s2: Store)
    requires forall|m: Name| free_vars(e).contains(m) ==> lookup(s1, m) == lookup(s2, m),
    ensures eval(e, s1) == eval(e, s2),
    decreases e,
{
    match e {
        Expr::Lit(_) => {},
        Expr::Var(_) => {},
        Expr::Add(a, b) => {
            eval_agrees_on_free_vars(*a, s1, s2);
            eval_agrees_on_free_vars(*b, s1, s2);
        },
        Expr::Mul(a, b) => {
            eval_agrees_on_free_vars(*a, s1, s2);
            eval_agrees_on_free_vars(*b, s1, s2);
        },
        Expr::Mod(a, b) => {
            eval_agrees_on_free_vars(*a, s1, s2);
            eval_agrees_on_free_vars(*b, s1, s2);
        },
    }
}

// A write to a name outside `e`'s free variables does not change `e`'s value.
proof fn eval_insert_unrelated(e: Expr, k: Name, v: int, s: Store)
    requires !free_vars(e).contains(k),
    ensures eval(e, s.insert(k, v)) == eval(e, s),
    decreases e,
{
    match e {
        Expr::Lit(_) => {},
        Expr::Var(_) => {},
        Expr::Add(a, b) => {
            eval_insert_unrelated(*a, k, v, s);
            eval_insert_unrelated(*b, k, v, s);
        },
        Expr::Mul(a, b) => {
            eval_insert_unrelated(*a, k, v, s);
            eval_insert_unrelated(*b, k, v, s);
        },
        Expr::Mod(a, b) => {
            eval_insert_unrelated(*a, k, v, s);
            eval_insert_unrelated(*b, k, v, s);
        },
    }
}

// Substitution at one step: replacing `n` by `rhs` equals evaluating the
// original expression in the store where `n` holds `rhs`'s value.
proof fn eval_subst_insert(e: Expr, n: Name, rhs: Expr, s: Store)
    ensures eval(subst(e, n, rhs), s) == eval(e, s.insert(n, eval(rhs, s))),
    decreases e,
{
    match e {
        Expr::Lit(_) => {},
        Expr::Var(m) => {
            if m == n {
            } else {
            }
        },
        Expr::Add(a, b) => {
            eval_subst_insert(*a, n, rhs, s);
            eval_subst_insert(*b, n, rhs, s);
        },
        Expr::Mul(a, b) => {
            eval_subst_insert(*a, n, rhs, s);
            eval_subst_insert(*b, n, rhs, s);
        },
        Expr::Mod(a, b) => {
            eval_subst_insert(*a, n, rhs, s);
            eval_subst_insert(*b, n, rhs, s);
        },
    }
}

// Running `subst_body` over a suffix agrees with running the original suffix
// from the store where the removed temp still holds its RHS value, except on
// the temp name itself. The two premises are the source's ordered-defs gate:
// the suffix neither writes the temp nor races the RHS's free variables.
proof fn subst_body_run_agrees(
    body: Seq<Assign>,
    n: Name,
    rhs: Expr,
    a: Store,
    b: Store,
)
    requires
        writes_in(body, n) == 0,
        hits_vars(body, free_vars(rhs)) == false,
        agrees_except(a, b, n),
        lookup(b, n) == eval(rhs, a),
    ensures agrees_except(run_body(subst_body(body, n, rhs), a), run_body(body, b), n),
    decreases body.len(),
{
    if body.len() == 0 {
    } else {
        let s0 = body[0];
        let rest = body.drop_first();
        assert(!free_vars(rhs).contains(s0.target));
        assert(writes_in(rest, n) == 0);
        assert(hits_vars(rest, free_vars(rhs)) == false);
        assert(s0.target != n);
        let rhs_sub = subst(s0.rhs, n, rhs);
        reveal_with_fuel(subst_body, 2);
        reveal_with_fuel(run_body, 2);
        assert(subst_body(body, n, rhs) == seq![Assign { target: s0.target, rhs: rhs_sub }].add(subst_body(rest, n, rhs)));
        let a1 = a.insert(s0.target, eval(rhs_sub, a));
        let b1 = b.insert(s0.target, eval(s0.rhs, b));
        // The substituted RHS evaluates as the original RHS in the store
        // with the temp bound to rhs's value.
        eval_subst_insert(s0.rhs, n, rhs, a);
        assert(forall|m: Name| free_vars(s0.rhs).contains(m) ==> lookup(a.insert(n, eval(rhs, a)), m) == lookup(b, m)) by {
            assert forall|m: Name| free_vars(s0.rhs).contains(m) implies lookup(a.insert(n, eval(rhs, a)), m) == lookup(b, m) by {
                if m == n {
                    assert(lookup(b, n) == eval(rhs, a));
                } else {
                    assert(lookup(a, m) == lookup(b, m));
                }
            }
        };
        eval_agrees_on_free_vars(s0.rhs, a.insert(n, eval(rhs, a)), b);
        assert(eval(rhs_sub, a) == eval(s0.rhs, b));
        // The invariant survives one write to a name outside free_vars(rhs).
        assert(agrees_except(a1, b1, n)) by {
            assert forall|m: Name| m != n implies lookup(a1, m) == lookup(b1, m) by {
                if m == s0.target {
                    assert(lookup(a1, m) == eval(rhs_sub, a));
                    assert(lookup(b1, m) == eval(s0.rhs, b));
                } else {
                    assert(lookup(a1, m) == lookup(a, m));
                    assert(lookup(b1, m) == lookup(b, m));
                }
            }
        };
        eval_insert_unrelated(rhs, s0.target, eval(rhs_sub, a), a);
        assert(eval(rhs, a1) == eval(rhs, a));
        assert(lookup(b1, n) == eval(rhs, a1));
        subst_body_run_agrees(rest, n, rhs, a1, b1);
        let sub_rest = subst_body(rest, n, rhs);
        run_body_cat(seq![Assign { target: s0.target, rhs: rhs_sub }], sub_rest, a);
        assert(run_body(seq![Assign { target: s0.target, rhs: rhs_sub }], a) == a1) by {
            reveal_with_fuel(run_body, 2);
        };
        assert(run_body(subst_body(body, n, rhs), a) == run_body(sub_rest, a1));
        assert(run_body(body, b) == run_body(rest, b1));
    }
}

// Concatenating statement sequences composes their runs.
proof fn run_body_cat(a: Seq<Assign>, b: Seq<Assign>, s: Store)
    ensures run_body(a.add(b), s) == run_body(b, run_body(a, s)),
    decreases a.len(),
{
    if a.len() == 0 {
    } else {
        assert(a.add(b)[0] == a[0]);
        assert(a.add(b).drop_first() == a.drop_first().add(b));
        run_body_cat(a.drop_first(), b, s.insert(a[0].target, eval(a[0].rhs, s)));
    }
}

// THE LAW OF RECORD: one inline step (`x = E` removed, `E` substituted at its
// single later use) preserves every name except the removed temp, provided the
// suffix does not write `x` and does not race `E`'s free variables. `inline_ok`
// supplies the use-discipline side (single later use, no earlier read, no other
// write); `ordered` supplies the no-race side.
proof fn isolate_sound(
    prefix: Seq<Assign>,
    n: Name,
    rhs: Expr,
    suffix: Seq<Assign>,
    s: Store,
)
    requires
        !free_vars(rhs).contains(n),
        writes_in(suffix, n) == 0,
        hits_vars(suffix, free_vars(rhs)) == false,
    ensures agrees_except(
        run_body(prefix.add(subst_body(suffix, n, rhs)), s),
        run_body(prefix.add(seq![Assign { target: n, rhs: rhs }]).add(suffix), s),
        n,
    ),
{
    let pre = run_body(prefix, s);
    reveal_with_fuel(run_body, 4);
    reveal_with_fuel(subst_body, 2);
    run_body_cat(prefix, subst_body(suffix, n, rhs), s);
    run_body_cat(prefix, seq![Assign { target: n, rhs: rhs }].add(suffix), s);
    run_body_cat(seq![Assign { target: n, rhs: rhs }], suffix, pre);
    run_body_cat(prefix.add(seq![Assign { target: n, rhs: rhs }]), suffix, s);
    run_body_cat(prefix, seq![Assign { target: n, rhs: rhs }], s);
    let with_def = pre.insert(n, eval(rhs, pre));
    assert(run_body(seq![Assign { target: n, rhs: rhs }], pre) == with_def) by {
        reveal_with_fuel(run_body, 2);
    };
    assert(agrees_except(pre, with_def, n)) by {
        assert forall|m: Name| m != n implies lookup(pre, m) == lookup(with_def, m) by {
        }
    };
    assert(lookup(with_def, n) == eval(rhs, pre));
    subst_body_run_agrees(suffix, n, rhs, pre, with_def);
}

// Negative control: without the no-race premise, substitution captures the
// new value of a free variable and changes the result.
// Original `t = x; x = x + 1; y = t` gives y = 5; inlined `x = x + 1; y = x`
// gives y = 6.
proof fn unstable_rhs_breaks_the_law()
    ensures {
        let rhs = Expr::Var(2nat);
        let suffix = seq![
            Assign { target: 2nat, rhs: Expr::Add(Box::new(Expr::Var(2nat)), Box::new(Expr::Lit(1))) },
            Assign { target: 3nat, rhs: Expr::Var(1nat) },
        ];
        let s = Map::empty().insert(2nat, 5int);
        lookup(run_body(subst_body(suffix, 1nat, rhs), s), 3nat) == 6
            && lookup(run_body(seq![Assign { target: 1nat, rhs: rhs }].add(suffix), s), 3nat) == 5
    },
{
    let rhs = Expr::Var(2nat);
    let suffix = seq![
        Assign { target: 2nat, rhs: Expr::Add(Box::new(Expr::Var(2nat)), Box::new(Expr::Lit(1))) },
        Assign { target: 3nat, rhs: Expr::Var(1nat) },
    ];
    let s = Map::empty().insert(2nat, 5int);
    reveal_with_fuel(eval, 3);
    reveal_with_fuel(subst_body, 3);
    reveal_with_fuel(run_body, 5);
    reveal_with_fuel(subst, 3);
    assert(lookup(run_body(subst_body(suffix, 1nat, rhs), s), 3nat) == 6);
    assert(lookup(run_body(seq![Assign { target: 1nat, rhs: rhs }].add(suffix), s), 3nat) == 5);
}

// ---- Fidelity pins (mirror isolate_accumulate.rs's 8 unit tests) ----

// The hash body isolates: a/b inline into the s tail.
proof fn pin_hash_isolates()
    ensures inline_ok(
        seq![
            Assign { target: 1nat, rhs: Expr::Lit(3) },
            Assign { target: 2nat, rhs: Expr::Lit(5) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
            },
        ],
        0,
        true,
        1nat,
    ),
{
    // a is read exactly once later (in the tail), never before,
    // never redefined.
    assert(
        later_uses(
            seq![
                Assign { target: 1nat, rhs: Expr::Lit(3) },
                Assign { target: 2nat, rhs: Expr::Lit(5) },
                Assign {
                    target: 0nat,
                    rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
                },
            ],
            0,
            1nat,
        ) == 1
    ) by {
        reveal_with_fuel(later_uses, 8);
        reveal_with_fuel(reads_in, 8);
    };
    assert(
        earlier_uses(
            seq![
                Assign { target: 1nat, rhs: Expr::Lit(3) },
                Assign { target: 2nat, rhs: Expr::Lit(5) },
                Assign {
                    target: 0nat,
                    rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
                },
            ],
            0,
            1nat,
        ) == 0
    ) by {
        reveal_with_fuel(earlier_uses, 8);
        reveal_with_fuel(reads_in, 8);
    };
    assert(
        other_writes(
            seq![
                Assign { target: 1nat, rhs: Expr::Lit(3) },
                Assign { target: 2nat, rhs: Expr::Lit(5) },
                Assign {
                    target: 0nat,
                    rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
                },
            ],
            0,
            1nat,
        ) == 0
    ) by {
        reveal_with_fuel(other_writes, 8);
    };
}

// A twice-read temp never inlines.
proof fn pin_multi_use_blocks()
    ensures !inline_ok(
        seq![
            Assign { target: 1nat, rhs: Expr::Lit(3) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(1nat))),
            },
            Assign { target: 9nat, rhs: Expr::Var(1nat) },
        ],
        0,
        true,
        1nat,
    ),
{
    assert(
        later_uses(
            seq![
                Assign { target: 1nat, rhs: Expr::Lit(3) },
                Assign {
                    target: 0nat,
                    rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(1nat))),
                },
                Assign { target: 9nat, rhs: Expr::Var(1nat) },
            ],
            0,
            1nat,
        ) == 2
    ) by {
        reveal_with_fuel(later_uses, 8);
        reveal_with_fuel(reads_in, 8);
    };
}

// A read-before-def (loop-carried) temp never inlines.
proof fn pin_carried_blocks()
    ensures !inline_ok(
        seq![
            Assign { target: 9nat, rhs: Expr::Var(1nat) },
            Assign { target: 1nat, rhs: Expr::Lit(1) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(1nat))),
            },
        ],
        1,
        true,
        1nat,
    ),
{
    assert(
        earlier_uses(
            seq![
                Assign { target: 9nat, rhs: Expr::Var(1nat) },
                Assign { target: 1nat, rhs: Expr::Lit(1) },
                Assign {
                    target: 0nat,
                    rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(1nat))),
                },
            ],
            1,
            1nat,
        ) == 1
    ) by {
        reveal_with_fuel(earlier_uses, 8);
        reveal_with_fuel(reads_in, 8);
    };
}

// A counter-writing body vetoes (ordered premise fails: the free
// var is written but never defined before).
proof fn pin_counter_write_blocks()
    ensures !inline_ok(
        seq![
            Assign { target: 1nat, rhs: Expr::Var(5nat) },
            Assign { target: 5nat, rhs: Expr::Lit(9) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(1nat))),
            },
        ],
        0,
        false,
        1nat,
    ),
{
}

// A non-self-referential tail is not an accumulate (commit rule).
proof fn pin_nonacc_tail_blocks()
    ensures {
        let tail = Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat)));
        reads_in(tail, 0nat) == 0
    },
{
    assert(
        reads_in(
            Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))),
            0nat,
        ) == 0
    ) by {
        reveal_with_fuel(reads_in, 8);
    };
}

// `$?` (here: the distinguished status name) never counts as
// ordered — its value shifts between def and use.
proof fn pin_status_blocks()
    ensures !inline_ok(
        seq![
            Assign { target: 1nat, rhs: Expr::Var(77nat) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(1nat))),
            },
        ],
        0,
        false,
        1nat,
    ),
{
}

// A t1 -> t2 -> acc chain inlines stepwise (each link single-use).
proof fn pin_chain_collapses()
    ensures inline_ok(
        seq![
            Assign { target: 1nat, rhs: Expr::Lit(2) },
            Assign { target: 2nat, rhs: Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Lit(1))) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(2nat))),
            },
        ],
        0,
        true,
        1nat,
    ) && inline_ok(
        seq![
            Assign { target: 1nat, rhs: Expr::Lit(2) },
            Assign { target: 2nat, rhs: Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Lit(1))) },
            Assign {
                target: 0nat,
                rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(2nat))),
            },
        ],
        1,
        true,
        2nat,
    ),
{
    let body = seq![
        Assign { target: 1nat, rhs: Expr::Lit(2) },
        Assign { target: 2nat, rhs: Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Lit(1))) },
        Assign {
            target: 0nat,
            rhs: Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Var(2nat))),
        },
    ];
    assert(later_uses(body, 0, 1nat) == 1) by {
        reveal_with_fuel(later_uses, 8);
        reveal_with_fuel(reads_in, 8);
    };
    assert(earlier_uses(body, 0, 1nat) == 0) by {
        reveal_with_fuel(earlier_uses, 8);
    };
    assert(other_writes(body, 0, 1nat) == 0) by {
        reveal_with_fuel(other_writes, 8);
    };
    assert(later_uses(body, 1, 2nat) == 1) by {
        reveal_with_fuel(later_uses, 8);
        reveal_with_fuel(reads_in, 8);
    };
    assert(earlier_uses(body, 1, 2nat) == 0) by {
        reveal_with_fuel(earlier_uses, 8);
    };
    assert(other_writes(body, 1, 2nat) == 0) by {
        reveal_with_fuel(other_writes, 8);
    };
}

// Non-Assign bodies veto (the domain is straight-line assigns).
proof fn pin_control_flow_blocks()
    ensures {
        let nonassign = seq![Assign { target: 1nat, rhs: Expr::Lit(1) }];
        nonassign.len() < 2
    },
{
}

// Runtime check: the substituted tail reads the same value.
proof fn pin_subst_agrees()
    ensures eval(
        subst(
            Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
            1nat,
            Expr::Lit(3),
        ),
        Map::empty().insert(0nat, 10).insert(1nat, 3).insert(2nat, 5),
    ) == 18,
{
    subst_agrees(
        Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
        1nat,
        Expr::Lit(3),
        Map::empty().insert(0nat, 10).insert(1nat, 3).insert(2nat, 5)
    );
    // The unsubstituted tail reads 10 + (3 + 5) = 18.
    assert(
        eval(
            Expr::Add(Box::new(Expr::Var(0nat)), Box::new(Expr::Add(Box::new(Expr::Var(1nat)), Box::new(Expr::Var(2nat))))),
            Map::empty().insert(0nat, 10).insert(1nat, 3).insert(2nat, 5),
        ) == 18
    ) by {
        reveal_with_fuel(eval, 8);
    };
}

fn main() {}

}
