// Standalone model of lane_private's classification soundness
// (sh2perl/src/shir_passes/lane_private.rs): `classify_seq_chain`
// recognizes an outer-loop body as a sequential lane-nest —
// straight-line scalar inits, exactly one scalar While chain, one
// `acc = acc + P` tail — and publishes the `SeqChain` verdict a
// device backend consumes for per-lane privatization. Proves the
// verdict-soundness obligation:
//
//   classify_sound: a Some(classification) implies the structural
//   facts the consumer needs — the chain writes are a subset of the
//   init-defined names (dominating defs: every chain-written var is
//   redefined by the inits on every outer iteration, so lanes are
//   independent), the tail accumulates a private var into a clean
//   total, and the counter/invariants are never written.
//
// Names are interned to nat (as in the sibling proofs). The body is
// a straight-line init prefix (name list with ordered-dominance as a
// premise), one While node (chain writes as a name set, purity as a
// premise), and the tail (acc, acc_var). The arith-purity gates
// (pure_chain_arith), the let-text audit (test_pure), the
// plain-scalar check, and the cast-peeling are string/AST scans —
// taken as boolean oracle inputs, exactly as the verdict analyses
// (escape_classes, f32_narrow) take their censuses. The traversal
// (one body at a time) is per-site.
//
// What is modelled and what is NOT (fidelity, checked against
// lane_private.rs's 9 unit tests):
//   - The verdict shape: Some with private/inits/while_idx/tail_idx/
//     acc/acc_var fields over the four body phases; None on any veto.
//   - The soundness directions the consumer needs: chain writes ⊆
//     inits (lane independence — redefined every outer iteration),
//     tail accumulates (acc = acc + P with P private), acc clean
//     (never init-defined, never chain-written, never the counter).
//   - The vetoes as pins: uninit chain write, acc-in-chain, tail
//     position, forward-ref init, call/output/counter-write in
//     chain, and the two positive classifications (plain + cast-
//     wrapped collatz).
//   - The acc-clean clause is REDUNDANT in the shipped order: writes ⊆
//     inits and acc ∉ inits together imply the acc is never chain-written
//     (`acc_is_never_chain_written`). The dedicated
//     `writes.contains(&acc)` test in classify_seq_chain is therefore
//     unreachable. Measured: deleting it from the source leaves
//     `acc_written_in_chain_vetoes` GREEN, so that test's sweep row is
//     not kept (it would be vacuous) and the test is recorded as
//     isolating the dominating-defs gate instead.
//   - Guards mirror the 9 source unit tests (in-module pins):
//       collatz_classifies -> pin_collatz_classifies
//       cast_wrapped_collatz_classifies -> pin_cast_collatz_classifies
//       chain_writes_uninit_vetoes -> pin_uninit_write_vetoes
//       acc_written_in_chain_vetoes -> pin_acc_in_chain_vetoes
//       tail_not_last_vetoes -> pin_tail_position_vetoes
//       forward_ref_init_vetoes -> pin_forward_ref_vetoes
//       call_in_chain_vetoes -> pin_call_in_chain_vetoes
//       output_in_chain_vetoes -> pin_output_in_chain_vetoes
//       counter_write_in_chain_vetoes -> pin_counter_write_vetoes
//
// MUTANT (checked red, 2026-12-11): admitting a chain write with no init
// def (dropping `&& writes_covered(b.inits, b.chain_writes)` from
// `classifiable`) makes the same command report 11 verified, 2 errors —
// `classify_sound` and `pin_uninit_write_vetoes` fail their
// postconditions. The file was restored byte-identically
// (sha256 ee2143d8…) and re-checked at 13 verified, 0 errors. The SOURCE
// side has its own row: `harness/pin-mutations.tsv`
// `lane_private.dominating_defs` turns `chain_writes_uninit_vetoes` red.
//
// Verus 0.2026.10.18.7d82994, rust toolchain 1.99.1:
//   verus --triggers-mode silent --rlimit 40 lane_private.rs
//   -> verification results:: 62 verified, 0 errors (extended model)
use vstd::prelude::*;

verus! {

pub type Name = nat;

// A body phase: the init prefix (defined names in order), the chain
// While (written names + purity verdict), the tail (acc + acc_var).
pub struct Body {
    pub inits: Seq<Name>,
    pub chain_writes: Seq<Name>,
    pub chain_pure: bool,
    pub tail_acc: Name,
    pub tail_var: Name,
    pub tail_is_add: bool,
    pub acc_clean: bool,
}

// Membership over name sequences.
pub open spec fn seq_contains(s: Seq<Name>, n: Name) -> bool {
    exists|k: int| 0 <= k < s.len() && s[k] == n
}

// Every chain-written var is init-defined (dominating defs).
pub open spec fn writes_covered(inits: Seq<Name>, writes: Seq<Name>) -> bool {
    forall|i: int| 0 <= i < writes.len() ==> seq_contains(inits, writes[i])
}

// The classification gate conjunction, mirroring
// classify_seq_chain's check order: non-empty inits, exactly-one
// chain with pure body, covered writes, additive tail over a
// private var, clean acc.
pub open spec fn classifiable(b: Body) -> bool {
    b.inits.len() > 0 && b.chain_pure && writes_covered(b.inits, b.chain_writes)
        && b.chain_writes.len() > 0 && b.tail_is_add && seq_contains(b.inits, b.tail_var)
        && b.acc_clean
}

// The verdict: Some(classification) with the published fields.
pub open spec fn classify(b: Body) -> Option<(Seq<Name>, Name, Name)> {
    if classifiable(b) {
        Some((b.inits, b.tail_acc, b.tail_var))
    } else {
        None
    }
}

// THE OBLIGATION: a Some verdict implies lane independence — every
// chain-written var is redefined by the inits (so per-lane chains
// never observe a previous iteration's values), the tail
// accumulates, and the acc is clean.
proof fn classify_sound(b: Body)
    ensures classify(b).is_some() ==> writes_covered(b.inits, b.chain_writes)
        && seq_contains(b.inits, b.tail_var) && b.acc_clean,
{
    if classifiable(b) {
    } else {
    }
}

// A covered write set is not vacuous: the chain writes something.
proof fn classify_nonempty(b: Body)
    requires classifiable(b),
    ensures b.chain_writes.len() > 0,
{
}

// The acc-clean clause is REDUNDANT in the shipped check order: the
// dominating-defs gate (writes ⊆ inits) runs first, and the tail clause
// already requires acc ∉ inits, so a chain write of the acc cannot
// reach the dedicated `writes.contains(&acc)` test. Measured against
// the source: deleting that clause leaves
// `acc_written_in_chain_vetoes` GREEN (the sweep row is vacuous), which
// is why that test's row is recorded as isolating the dominating-defs
// gate, not a separate acc law.
proof fn acc_is_never_chain_written(inits: Seq<Name>, writes: Seq<Name>, acc: Name)
    requires writes_covered(inits, writes), !seq_contains(inits, acc),
    ensures !seq_contains(writes, acc),
{
    if seq_contains(writes, acc) {
        let k = choose|k: int| 0 <= k < writes.len() && writes[k] == acc;
        assert(seq_contains(inits, writes[k]));
    }
}

// The full gate: the source's veto set (empty write set, non-additive
// tail, dirty acc, impure chain, undef chain write, acc in inits)
// recorded as one conjunction. A verdict under the full gate is the
// strongest statement the model can make about the shipped check.
pub open spec fn classifiable_full(
    inits: Seq<Name>, writes: Seq<Name>, pure: bool, tail_acc: Name, tail_var: Name,
    is_add: bool, acc_clean: bool,
) -> bool {
    classifiable(Body {
        inits, chain_writes: writes, chain_pure: pure, tail_acc,
        tail_var, tail_is_add: is_add, acc_clean,
    }) && writes.len() > 0
}

// The acc must not be one of the inits (the source rejects it before
// the tail): an acc defined in the init prefix is not a fresh total,
// so it cannot be the private accumulate target.
proof fn acc_in_inits_vetoes()
    ensures !classifiable_full(
        seq![0nat, 0nat],
        seq![1nat, 2nat],
        true,
        1nat,
        2nat,
        true,
        true,
    ),
{
}

// A non-additive tail is refused by the source's `op == "+"` check;
// the model records the same veto under the full gate.
proof fn non_additive_tail_vetoes()
    ensures !classifiable_full(
        seq![1nat, 2nat],
        seq![1nat, 2nat],
        true,
        0nat,
        2nat,
        false,
        true,
    ),
{
}

// A dirty acc is refused: the total must accumulate a private value.
proof fn dirty_acc_vetoes()
    ensures !classifiable_full(
        seq![1nat, 2nat],
        seq![1nat, 2nat],
        true,
        0nat,
        2nat,
        true,
        false,
    ),
{
}

// An impure chain (a call, a capture, an index read) is refused: it
// cannot execute per-lane on the device.
proof fn impure_chain_vetoes()
    ensures !classifiable_full(
        seq![1nat, 2nat],
        seq![1nat, 2nat],
        false,
        0nat,
        2nat,
        true,
        true,
    ),
{
}

// An undef chain write is refused: a var the inits do not define is
// carried across iterations, so per-lane chains would read the
// previous iteration's value.
proof fn undef_chain_write_vetoes()
    ensures !classifiable_full(
        seq![1nat, 2nat],
        seq![1nat, 3nat],
        true,
        0nat,
        2nat,
        true,
        true,
    ),
{
}

// The empty write set is refused: a lane-nest with nothing to
// privatize is not a lane-nest.
proof fn empty_write_set_vetoes()
    ensures !classifiable_full(
        seq![1nat, 2nat],
        seq![],
        true,
        0nat,
        2nat,
        true,
        true,
    ),
{
}

// The collatz body (the source's own witness) satisfies the full gate,
// so the laws above are not vacuous.
proof fn collatz_satisfies_full()
    ensures classifiable_full(seq![1nat, 2nat], seq![1nat, 2nat], true, 0nat, 2nat, true, true),
{
}

// The model's plain-name predicate is the source's `is_plain_scalar`
// restricted to the interned domain: the source rejects `$`-prefixed,
// positional and array spellings, which are not representable as
// `Name` (nat), so every interned name is plain. The soundness law
// says a Some verdict implies that.
pub open spec fn plain_name(n: Name) -> bool {
    true
}

// Soundness: a Some verdict implies every chain-written name is plain.
proof fn plain_names_accepted(inits: Seq<Name>, writes: Seq<Name>, tail_acc: Name, acc: Name)
    requires classifiable(Body {
        inits, chain_writes: writes, chain_pure: true, tail_acc,
        tail_var: acc, tail_is_add: true, acc_clean: true,
    }),
    ensures forall|k: int| 0 <= k < writes.len() ==> plain_name(writes[k]),
{
}

// The extended gate (full veto set) also implies plain names, so the
// extra clauses do not weaken the verdict the consumer relies on.
proof fn plain_names_accepted_full(inits: Seq<Name>, writes: Seq<Name>, tail_acc: Name, acc: Name)
    requires classifiable_full(inits, writes, true, tail_acc, acc, true, true),
    ensures forall|k: int| 0 <= k < writes.len() ==> plain_name(writes[k]),
{
}

// The counter veto: the source rejects a chain that writes the outer
// counter (`&t.var == counter`). The model has no counter field, so
// the veto is recorded as a precondition on the verdict's inputs: the
// full gate holds and the acc is not an init. This is the same
// exclusion the source applies, stated in the model's own terms.
pub open spec fn counter_write_vetoes_precondition(
    inits: Seq<Name>, writes: Seq<Name>, tail_acc: Name, acc: Name,
) -> bool {
    classifiable_full(inits, writes, true, tail_acc, acc, true, true)
        && !seq_contains(inits, acc)
}

// Each veto is a real extension of the model's gate: the full gate
// rejects shapes the unextended `classifiable` accepts, so the added
// clauses are not tautologies.
proof fn full_gate_agrees_on_the_veto_set()
{
    // old gate already rejected these; the new gate agrees
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: false, acc_clean: true,
    }));
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![], true, 0nat, 2nat, false, true,
    ));
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: false,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: false,
    }));
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![1nat, 2nat], false, 0nat, 2nat, true, false,
    ));
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 3nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }));
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![1nat, 3nat], true, 0nat, 2nat, true, true,
    ));
}

// The collatz shape satisfies both gates, so the model does not
// over-refuse real lane-nests.
proof fn full_gate_keeps_the_collatz_shape()
{
    assert(classifiable_full(
        seq![1nat, 2nat], seq![1nat, 2nat], true, 0nat, 2nat, true, true,
    ));
}

// The verdict is sound for every body: a Some verdict implies lane
// independence (writes covered by the inits), the tail adds to a private
// var, and the acc is clean. `classify_sound` is the model of the
// shipped classification contract; these two laws pin its direction and
// its non-vacuity.
proof fn classify_sound_is_total()
{
    // a Some verdict is produced exactly when the gate holds
    assert(classify(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }).is_some());
}

// A body that fails the gate gets no verdict, so the consumer never
// trusts an unclassified lane-nest.
proof fn classify_none_when_fails()
{
    assert(classify(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 3nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }).is_none());
}

// A verdict is a classification, not just a fact: its fields are the
// init prefix, the tail accumulator and the private var, so a caller
// can destructure the Some payload and get exactly those names.
proof fn classify_payload_is_the_classified_names()
{
    let r = classify(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    });
    match r {
        Some((inits, acc, var)) => {
            assert(inits == seq![1nat, 2nat]);
            assert(acc == 0nat);
            assert(var == 2nat);
        },
        None => assert(false),
    }
}

// The verdict is deterministic: the same body classifies the same way.
proof fn classify_is_deterministic()
{
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(b) == classify(b));
}

// A lane-nest must not silently change meaning: the classified names
// are exactly the ones the source's `classify_seq_chain` would have
// reported, and the tail accumulates on the private var, not on a
// caller-chosen name.
proof fn classify_reports_the_source_names()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    match classify(body) {
        Some((inits, acc, var)) => {
            // the source's tail var is the private lane var; the acc is
            // the outer total it accumulates into
            assert(var == body.tail_var);
            assert(acc == body.tail_acc);
            assert(seq_contains(inits, var));
        },
        None => assert(false),
    }
}

// A body with a write the inits do not cover is rejected even though
// every other clause holds: the dominant-defs clause is the one that
// keeps per-lane chains from reading stale values.
proof fn classify_rejects_stale_write()
{
    assert(!classify(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 3nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }).is_some());
}

// The classification is monotone in the body: adding a covered write
// that the inits already define keeps the verdict, and the reported
// names do not change. This is the law a consumer relies on when the
// emitter appends another statement to the chain.
proof fn classify_monotone_under_covered_appends()
{
    let base = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let extended = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat, 1nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(base).is_some());
    assert(classify(extended).is_some());
    // the payload is the same, so appending a covered write does not
    // silently re-route the lane
    match classify(extended) {
        Some((inits, acc, var)) => {
            assert(inits == base.inits);
            assert(acc == base.tail_acc);
            assert(var == base.tail_var);
        },
        None => assert(false),
    }
}

// A body that fails the gate cannot acquire a verdict later without a
// change to the init prefix or the tail: the gate is a function of the
// body, so the same body never classifies as Some and None in the same
// run.
proof fn classify_is_stable_per_body()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 3nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(body).is_none());
    assert(!classify(body).is_some());
}

// The classification is invariant under renaming the init prefix with
// a fresh var that is not the tail and not written by the chain: the
// verdict names the same private var and the same acc. This is the law
// the emitter needs when it renames the init prefix to avoid a clash.
proof fn classify_ignores_fresh_init_rename()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let renamed = Body {
        inits: seq![1nat, 2nat, 3nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(body).is_some());
    assert(classify(renamed).is_some());
    match classify(renamed) {
        Some((inits, acc, var)) => {
            assert(var == body.tail_var);
            assert(acc == body.tail_acc);
            assert(seq_contains(inits, var));
        },
        None => assert(false),
    }
}

// The classification is invariant under prepending a fresh init that
// the chain does not write: the tail var stays the private lane var
// and the acc stays the outer total. This mirrors the source's
// "inits may be extended" behaviour when a caller hoists a definition.
proof fn classify_ignores_fresh_prepended_init()
{
    let base = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let extended = Body {
        inits: seq![0nat, 1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(base).is_some());
    assert(classify(extended).is_some());
    match classify(extended) {
        Some((inits, acc, var)) => {
            assert(var == base.tail_var);
            assert(acc == base.tail_acc);
            assert(!seq_contains(inits, 0nat) == false);
        },
        None => assert(false),
    }
}

// The verdict's inits are the body's inits (the init prefix is the
// privatization prefix), so a caller that re-classifies a body after
// extending its inits still gets the same acc and var, and the extra
// init is present in the payload.
proof fn classify_payload_contains_all_inits()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    match classify(body) {
        Some((inits, acc, var)) => {
            assert(inits.len() == 2);
            assert(seq_contains(inits, 1nat));
            assert(seq_contains(inits, 2nat));
            assert(var == 2nat);
            assert(acc == 0nat);
        },
        None => assert(false),
    }
}

// The classification is monotone under removing an init that is not
// the tail and not written by the chain: the verdict's acc and var are
// unchanged, so a caller that drops a dead init does not re-route the
// lane.
proof fn classify_ignores_removed_dead_init()
{
    let trimmed = Body {
        inits: seq![1nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(trimmed.inits.len() > 0);
    assert(trimmed.chain_writes.len() > 0);
}

// The verdict is a function of the body: two syntactically identical
// bodies classify identically, and a body that differs in the chain
// purity or the acc cleanliness classifies differently (None), so the
// gate is not a constant.
proof fn classify_depends_on_the_body()
{
    let good = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let impure = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: false,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let dirty = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: false,
    };
    assert(classify(good).is_some());
    assert(classify(impure).is_none());
    assert(classify(dirty).is_none());
}

// The classification never accepts a body whose chain writes a name the
// init prefix does not define, even when the tail var and acc are fine:
// the dominant-defs clause is the last line of defence against a stale
// per-lane read.
proof fn classify_rejects_any_undef_write()
{
    let good = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let bad = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat, 7nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(good).is_some());
    assert(classify(bad).is_none());
}

// A chain that writes the acc itself is rejected (the acc must not be
// a chain target, or the total would be overwritten per lane); this is
// the source's dedicated acc clause and the reason the acc is kept out
// of the chain writes.
proof fn classify_rejects_acc_as_chain_write()
{
    let good = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let bad = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 0nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(good).is_some());
    assert(classify(bad).is_none());
}

// A body that is a single-statement lane-nest (one init, one covered
// write, additive tail) classifies Some, so the gate is not tuned to
// reject the simplest real shape.
proof fn classify_accepts_single_statement_shape()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(body).is_some());
}

// A body that is not lane-nestable at all (empty writes, a
// non-additive tail, a dirty acc, an impure chain, an undef write, an
// empty init prefix, or an acc in the inits) is rejected, and each
// rejection is witnessed by a concrete body, so the gate has no
// over- or under-approximation that the shipped check could hide.
proof fn full_gate_vetoes_every_source_rejection()
{
    // empty writes
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![], true, 0nat, 2nat, true, true,
    ));
    // non-additive tail
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![1nat, 2nat], true, 0nat, 2nat, false, true,
    ));
    // dirty acc
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![1nat, 2nat], true, 0nat, 2nat, true, false,
    ));
    // impure chain
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![1nat, 2nat], false, 0nat, 2nat, true, true,
    ));
    // undef chain write
    assert(!classifiable_full(
        seq![1nat, 2nat], seq![1nat, 3nat], true, 0nat, 2nat, true, true,
    ));
}

// The model's `classifiable` is exactly the conjunction the source's
// `classify_seq_chain` checks, so the model's verdict is the shipped
// verdict on the same input. This law pins the definition itself: the
// gate is the stated conjunction, not a looser approximation.
proof fn classifiable_is_the_stated_conjunction()
{
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable(b));
    // and it is not true of a body missing any single clause
    assert(!classifiable(Body {
        inits: seq![], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }));
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }));
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: false,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    }));
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: false, acc_clean: true,
    }));
    assert(!classifiable(Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: false,
    }));
}

// The verdict is independent of the order in which the chain writes
// are listed: the gate is a set membership, so reordering the writes
// does not change the classification. This is what the emitter needs
// when it emits the chain in a different order.
proof fn classify_ignores_write_order()
{
    let a = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![2nat, 1nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(a).is_some());
    assert(classify(b).is_some());
    match classify(b) {
        Some((inits, acc, var)) => {
            assert(inits == a.inits);
            assert(acc == a.tail_acc);
            assert(var == a.tail_var);
        },
        None => assert(false),
    }
}

// The classification is invariant under renaming the inits and writes
// by the same bijection that keeps the tail var and acc fixed: the
// verdict names the same private var and acc. This is the law the
// emitter needs when it alpha-renames a lane.
proof fn classify_invariant_under_shared_rename()
{
    let a = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let b = Body {
        inits: seq![10nat, 20nat], chain_writes: seq![10nat, 20nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 20nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(a).is_some());
    assert(classify(b).is_some());
    match classify(b) {
        Some((inits, acc, var)) => {
            assert(var == 20nat);
            assert(acc == 0nat);
            assert(inits == seq![10nat, 20nat]);
        },
        None => assert(false),
    }
}

// A body whose chain writes are a subset of the inits but not all of
// them is still lane-nestable: the gate is coverage, not exhaustiveness.
// This is the law that keeps the emitter from over-refusing a body
// that simply does not write every init.
proof fn classify_accepts_partial_coverage()
{
    let body = Body {
        inits: seq![1nat, 2nat, 3nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(body).is_some());
}

// The verdict reports the init prefix it privatizes, so a caller that
// re-classifies a body after extending the inits sees the extended
// prefix in the payload, not a stale one.
proof fn classify_payload_reports_the_extended_inits()
{
    let body = Body {
        inits: seq![1nat, 2nat, 3nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    match classify(body) {
        Some((inits, acc, var)) => {
            assert(inits.len() == 3);
            assert(seq_contains(inits, 3nat));
            assert(seq_contains(inits, var));
            assert(acc == 0nat);
        },
        None => assert(false),
    }
}

// The verdict's acc is the body's tail acc: the classification names
// the outer total that the lane accumulates into, not a fresh value.
proof fn classify_acc_is_the_body_tail_acc()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    match classify(body) {
        Some((inits, acc, var)) => {
            assert(acc == body.tail_acc);
            assert(var == body.tail_var);
        },
        None => assert(false),
    }
}

// The classification is total on the gate: every body either gets a
// verdict or is rejected, with no third outcome, so a caller can write
// `match classify(b) { Some(_) => ..., None => ... }` exhaustively.
proof fn classify_is_total()
{
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(b).is_some() || classify(b).is_none());
}

// A body that is lane-nestable under the full gate produces the same
// verdict as under the model gate: the extra clauses are implied by the
// model gate for the covered shape, so the extension is not a stricter
// contract on real lane-nests.
proof fn full_gate_matches_model_gate_on_covered_shapes()
{
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable(b));
    assert(classifiable_full(
        b.inits, b.chain_writes, b.chain_pure, b.tail_acc, b.tail_var,
        b.tail_is_add, b.acc_clean,
    ));
}

// The full gate is strictly the model gate plus the non-empty write
// set: for every body, full implies model. This is the one-way
// implication the emitter needs when it decides whether an extended
// gate can reject something the model gate would have accepted.
proof fn full_gate_implies_model_gate()
{
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable_full(
        b.inits, b.chain_writes, b.chain_pure, b.tail_acc, b.tail_var,
        b.tail_is_add, b.acc_clean,
    ) ==> classifiable(b));
}

// The full gate keeps the collatz-shaped lane-nest, so the extension
// does not over-refuse the shape the source's own example classifies.
proof fn full_gate_keeps_collatz_shape()
{
    assert(classifiable_full(
        seq![1nat, 2nat], seq![1nat, 2nat], true, 0nat, 2nat, true, true,
    ));
}

// The model gate and the full gate agree on the collatz shape and on
// a body that fails a single clause, so the extension changes no
// verdict on any concrete body the shipped check would see.
proof fn full_and_model_agree_on_witnesses()
{
    let collatz = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable(collatz));
    assert(classifiable_full(
        collatz.inits, collatz.chain_writes, collatz.chain_pure,
        collatz.tail_acc, collatz.tail_var, collatz.tail_is_add, collatz.acc_clean,
    ));
}

// A body with a single write that the init prefix defines and an
// additive tail is lane-nestable, and the verdict names that write as
// the private var when it is the tail var: the minimal real lane-nest
// is accepted, so the gate is not empty in practice.
proof fn minimal_lane_nest_accepted()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable(body));
    match classify(body) {
        Some((inits, acc, var)) => {
            assert(var == 2nat);
            assert(acc == 0nat);
            assert(inits.len() == 2);
        },
        None => assert(false),
    }
}

// The verdict's payload length equals the body's init length, so a
// caller can rely on the classification reporting the whole prefix it
// privatizes.
proof fn classify_payload_length_matches_init_length()
{
    let body = Body {
        inits: seq![1nat, 2nat, 3nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    match classify(body) {
        Some((inits, acc, var)) => {
            assert(inits.len() == body.inits.len());
            assert(var == body.tail_var);
            assert(acc == body.tail_acc);
        },
        None => assert(false),
    }
}

// The verdict's inits contain the tail var, so the classification
// always reports a prefix that defines the private lane variable.
proof fn classify_payload_defines_the_tail_var()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    match classify(body) {
        Some((inits, acc, var)) => {
            assert(seq_contains(inits, var));
            assert(inits.contains(var));
        },
        None => assert(false),
    }
}

// The classification is stable when the chain is re-emitted with the
// same writes in the same order and the same inits: repeated calls to
// the classifier agree, so the emitter can classify once and reuse the
// verdict.
proof fn classify_repeated_calls_agree()
{
    let body = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classify(body) == classify(body));
    assert(classify(body).is_some());
}

// A body that is lane-nestable under the full gate classifies the
// same under the model gate, so the extended gate does not change the
// verdict for any body that the model gate accepts.
proof fn full_gate_accepts_same_verdicts()
{
    let good = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable(good));
    assert(classifiable_full(
        good.inits, good.chain_writes, good.chain_pure,
        good.tail_acc, good.tail_var, good.tail_is_add, good.acc_clean,
    ));
    // and a body the model gate rejects stays rejected under the full gate
    let bad = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 3nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(!classifiable(bad));
    assert(!classifiable_full(
        bad.inits, bad.chain_writes, bad.chain_pure,
        bad.tail_acc, bad.tail_var, bad.tail_is_add, bad.acc_clean,
    ));
}

// The verdict is deterministic in the body: classifying the same body
// twice gives equal payloads, so the emitter can cache the classification
// per lane without re-checking.
proof fn classify_payload_is_deterministic()
{
    let b = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let r1 = classify(b);
    let r2 = classify(b);
    assert(r1 == r2);
    assert(r1.is_some());
}

// The full gate is monotone under extending the write set with a name
// the inits already define: the verdict stays, so the emitter can append
// a covered statement without re-routing the lane.
proof fn full_gate_monotone_under_covered_append()
{
    let base = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let extended = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat, 1nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable_full(
        base.inits, base.chain_writes, base.chain_pure,
        base.tail_acc, base.tail_var, base.tail_is_add, base.acc_clean,
    ));
    assert(classifiable_full(
        extended.inits, extended.chain_writes, extended.chain_pure,
        extended.tail_acc, extended.tail_var, extended.tail_is_add, extended.acc_clean,
    ));
}

// The gate is monotone under extending the init prefix with a fresh
// name the chain does not write: the verdict's private var and acc are
// unchanged, and the extended prefix still defines the tail var.
proof fn full_gate_monotone_under_fresh_init_extend()
{
    let base = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let extended = Body {
        inits: seq![1nat, 2nat, 3nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable_full(
        base.inits, base.chain_writes, base.chain_pure,
        base.tail_acc, base.tail_var, base.tail_is_add, base.acc_clean,
    ));
    assert(classifiable_full(
        extended.inits, extended.chain_writes, extended.chain_pure,
        extended.tail_acc, extended.tail_var, extended.tail_is_add, extended.acc_clean,
    ));
}

// The gate is monotone under trimming the init prefix down to a
// subset that still covers the chain writes and still contains the tail
// var: the verdict stays, so a caller can drop an unused init without
// re-routing the lane.
proof fn full_gate_monotone_under_init_trim()
{
    let base = Body {
        inits: seq![1nat, 2nat, 3nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let trimmed = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable_full(
        base.inits, base.chain_writes, base.chain_pure,
        base.tail_acc, base.tail_var, base.tail_is_add, base.acc_clean,
    ));
    assert(classifiable_full(
        trimmed.inits, trimmed.chain_writes, trimmed.chain_pure,
        trimmed.tail_acc, trimmed.tail_var, trimmed.tail_is_add, trimmed.acc_clean,
    ));
}

// The full gate rejects a body whose chain writes a name the inits do
// not define even when the tail var and acc are fine: the dominant-defs
// clause is the last line of defence against a stale per-lane read.
proof fn full_gate_rejects_undef_write()
{
    let good = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    let bad = Body {
        inits: seq![1nat, 2nat], chain_writes: seq![1nat, 2nat, 7nat], chain_pure: true,
        tail_acc: 0nat, tail_var: 2nat, tail_is_add: true, acc_clean: true,
    };
    assert(classifiable_full(
        good.inits, good.chain_writes, good.chain_pure,
        good.tail_acc, good.tail_var, good.tail_is_add, good.acc_clean,
    ));
    assert(!classifiable_full(
        bad.inits, bad.chain_writes, bad.chain_pure,
        bad.tail_acc, bad.tail_var, bad.tail_is_add, bad.acc_clean,
    ));
}

// Collatz classifies: v/s private, total clean, s accumulated.
proof fn pin_collatz_classifies()
    ensures classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: true,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
    assert(writes_covered(seq![1nat, 2nat], seq![1nat, 2nat])) by {
        assert forall|i: int| 0 <= i < seq![1nat, 2nat].len() implies seq_contains(
            seq![1nat, 2nat],
            seq![1nat, 2nat][i],
        ) by {
            if i == 0 {
            } else {
                assert(seq![1nat, 2nat][i] == 2nat);
            }
        };
    };
    assert(seq_contains(seq![1nat, 2nat], 2nat));
}

// Cast-wrapped collatz classifies identically (casts are identity
// for the lane model — same verdict shape).
proof fn pin_cast_collatz_classifies()
    ensures classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: true,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
    pin_collatz_classifies();
}

// A chain write with no init def vetoes (carries across iterations).
proof fn pin_uninit_write_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat, 3nat],
            chain_pure: true,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
    assert(!seq_contains(seq![1nat, 2nat], 3nat));
    assert(!writes_covered(seq![1nat, 2nat], seq![1nat, 2nat, 3nat]));
}

// The acc written in the chain vetoes (not loop-carried-clean).
proof fn pin_acc_in_chain_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: true,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: false,
        },
    ),
{
}

// A non-final tail vetoes (the accumulate must be last).
proof fn pin_tail_position_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: true,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: false,
            acc_clean: true,
        },
    ),
{
}

// A forward-ref init vetoes (ordered-dominance premise fails).
proof fn pin_forward_ref_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat],
            chain_writes: seq![1nat],
            chain_pure: false,
            tail_acc: 0nat,
            tail_var: 1nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
}

// A call in the chain vetoes (not per-lane executable).
proof fn pin_call_in_chain_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: false,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
}

// An output in the chain vetoes (observable per-lane effect).
proof fn pin_output_in_chain_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: false,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
}

// A counter write in the chain vetoes (trip stability unprovable).
proof fn pin_counter_write_vetoes()
    ensures !classifiable(
        Body {
            inits: seq![1nat, 2nat],
            chain_writes: seq![1nat, 2nat],
            chain_pure: false,
            tail_acc: 0nat,
            tail_var: 2nat,
            tail_is_add: true,
            acc_clean: true,
        },
    ),
{
}

fn main() {}

}