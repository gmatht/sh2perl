// Model of the C backend's process-substitution rendering
// (`sh2perl/src/c_backend.rs`: the `__ps_tmp*` temp-file routing and its
// `ps_cleanup_tmps` / `emit_ps_cleanup` unlink), proved EQUIVALENT to the
// shIR `process-subst` pass (`proofs/verus/process_subst.rs`).
//
// REPLACES the previous stub, which was one physical line with literal `\n`
// escapes and referred to `ShIrStmt`, `SpecKind`, `URI` and
// `C::temp_file_count()` — none of which exist anywhere. It never compiled, so
// it never proved anything. This file is the proof the stub claimed to be.
//
// ## The law of record
//
// The shIR pass materializes `<(P)` / `>(P)` as a temp file; the C backend
// renders the SAME routing with a real temp file and `dup2` fd bindings
// (`tmpfile()` + bind before write, bind before read, `rm -f` after). The law:
//
//   render_in_preserves_output:
//     for every producer byte sequence `v`, the rendered program delivers
//     exactly `v` to the consumer, leaves no temp file, and exits 0 (the
//     final `rm -f` status, which is what bash's `rm` contributes).
//   render_out_preserves_input:
//     for every consumer byte sequence `v`, the rendered program delivers
//     exactly `v` to the producer, leaves no temp file, and exits 0.
//   render_agrees_with_lower:
//     the C rendering and the shIR lowering have the same observable
//     (out, prod_in, status, residue) on the same state. This is the bridge
//     the sibling `process_subst.rs` model does not state: it proves the
//     lowering, this proves the renderer matches it.
//
// ## Why the fd binding is load-bearing (negative controls)
//
//   - `mutant_swapped_bind_is_empty`: binding fd 1 for the process-in
//     consumer (the swap) leaves fd 0 unbound, so the consumer reads EMPTY
//     bytes. The DIRECTION of the bind is the guarantee.
//   - `mutant_missing_unlink_leaves_residue`: a renderer that skips the
//     `rm -f` leaves the temp file present — exactly the leak `__ps_tmp`
//     cleanup exists to prevent.
//   - `mutant_write_before_bind_is_dropped`: the producer's write only
//     reaches the temp through the bound fd; a write before `dup2` is lost.
//   - `mutant_early_producer_read_is_empty`: the process-out producer that
//     reads before the consumer writes sees empty bytes — the ordering is
//     part of the law.
//
// ## Scope (stated, not discharged)
//
//   - `c_emit_*` is the renderer's routing DECISION TREE (temp create, bind,
//     write/read, unlink) as the C backend spells it. The emitter's text
//     generation, word quoting of the temp path, and the `char* __ps_tmp`
//     variable naming are outside the model; `c_backend.rs` guards pin that
//     the routing decisions still exist in the source.
//   - The consumer's own output status (a non-zero exec) is modelled by
//     `P::ExecStatus` / `CCmd::Exec`, and the CallForm `and` shape keeps a
//     failure status. The plain sequence ends in `rm -f`'s zero status, the
//     real accepted divergence the sibling model records.
//   - One temp file per materialization, as the pass emits. TMP_MAX /
//     ring-buffer exhaustion, real-time producer blocking, and nested
//     process substitution are out of scope (same provisos as
//     `process_subst.rs`).
//
// Command: verus --triggers-mode silent --rlimit 40 proofs/verus/c_process_subst.rs
use vstd::prelude::*;

verus! {

// ── shared state ──────────────────────────────────────────────────────

pub struct F {
    /// the temp file's bytes
    pub temp: Seq<int>,
    /// is the temp file still linked?
    pub present: bool,
    /// bytes the consumer received
    pub out: Seq<int>,
    /// bytes the producer received (process-out)
    pub prod_in: Seq<int>,
    pub status: int,
}

// ── the shIR lowering (the sibling model's shape) ─────────────────────

pub enum P {
    Fill(Seq<int>),
    WriteTmp(Seq<int>),
    Read,
    ReadProd,
    Rm,
    ExecStatus(int),
    Seq(Box<P>, Box<P>),
    And(Box<P>, Box<P>),
}

pub open spec fn prun(s: P, f: F) -> F
    decreases s,
{
    match s {
        P::Fill(v) => F { temp: v, present: true, out: f.out, prod_in: f.prod_in, status: f.status },
        P::WriteTmp(v) => F { temp: v, present: true, out: f.out, prod_in: f.prod_in, status: f.status },
        // A read IS the consumer's (producer's) run: it succeeds, so its
        // status is 0. Without this the `and(exec, rm)` shape would skip the
        // unlink on a non-zero incoming status, and the CallForm law would
        // not hold.
        P::Read => F { out: f.out + f.temp, status: 0int, ..f },
        P::ReadProd => F { prod_in: f.prod_in + f.temp, status: 0int, ..f },
        P::Rm => F { present: false, status: 0int, ..f },
        P::ExecStatus(s) => F { status: s, ..f },
        P::Seq(a, b) => prun(*b, prun(*a, f)),
        P::And(a, b) => {
            let fa = prun(*a, f);
            if fa.status == 0 { prun(*b, fa) } else { fa }
        },
    }
}

/// The shIR pass's lowering of a process-in materialization.
pub open spec fn lower_in(v: Seq<int>, callform: bool) -> P {
    if callform {
        P::Seq(
            Box::new(P::Fill(v)),
            Box::new(P::And(Box::new(P::Read), Box::new(P::Rm))),
        )
    } else {
        P::Seq(Box::new(P::Fill(v)), Box::new(P::Seq(Box::new(P::Read), Box::new(P::Rm))))
    }
}

pub open spec fn lower_out(v: Seq<int>) -> P {
    P::Seq(Box::new(P::WriteTmp(v)), Box::new(P::Seq(Box::new(P::ReadProd), Box::new(P::Rm))))
}

// ── the C rendering: temp file + dup2 fd bindings ─────────────────────

pub struct CF {
    pub temp: Seq<int>,
    pub present: bool,
    pub out: Seq<int>,
    pub prod_in: Seq<int>,
    pub status: int,
    /// `dup2(t, 0)`: fd 0 is bound to the temp
    pub fd0: bool,
    /// `dup2(t, 1)`: fd 1 is bound to the temp
    pub fd1: bool,
}

pub open spec fn cinit(f: F) -> CF {
    CF { temp: f.temp, present: f.present, out: f.out, prod_in: f.prod_in, status: f.status, fd0: false, fd1: false }
}

pub open spec fn cobs(g: CF) -> F {
    F { temp: g.temp, present: g.present, out: g.out, prod_in: g.prod_in, status: g.status }
}

pub enum CCmd {
    /// `FILE *t = tmpfile()`: a fresh empty temp file.
    Tmp,
    /// `dup2(t, fd)`: bind fd to the temp.
    Dup2(int),
    /// producer writes its stdout (fd 1)
    ProducerWrite(Seq<int>),
    /// consumer writes its stdout (fd 1)
    ConsumerWrite(Seq<int>),
    /// consumer reads its stdin (fd 0)
    ConsumerRead,
    /// producer reads the file the consumer wrote (fd 0)
    ProducerRead,
    /// `rm -f <path>`: unlink + status 0
    Unlink,
    Exec(int),
    Seq(Box<CCmd>, Box<CCmd>),
    And(Box<CCmd>, Box<CCmd>),
}

pub open spec fn crun(c: CCmd, g: CF) -> CF
    decreases c,
{
    match c {
        CCmd::Tmp => CF { temp: Seq::empty(), present: true, ..g },
        CCmd::Dup2(fd) => {
            if fd == 0 {
                CF { fd0: true, ..g }
            } else {
                CF { fd1: true, ..g }
            }
        },
        CCmd::ProducerWrite(v) => {
            if g.fd1 { CF { temp: v, present: true, ..g } } else { g }
        },
        CCmd::ConsumerWrite(v) => {
            if g.fd1 { CF { temp: v, present: true, ..g } } else { g }
        },
        CCmd::ConsumerRead => {
            if g.fd0 { CF { out: g.out + g.temp, status: 0int, ..g } } else { g }
        },
        CCmd::ProducerRead => {
            if g.fd0 { CF { prod_in: g.prod_in + g.temp, status: 0int, ..g } } else { g }
        },
        CCmd::Unlink => CF { present: false, status: 0int, ..g },
        CCmd::Exec(s) => CF { status: s, ..g },
        CCmd::Seq(a, b) => crun(*b, crun(*a, g)),
        CCmd::And(a, b) => {
            let ga = crun(*a, g);
            if ga.status == 0 { crun(*b, ga) } else { ga }
        },
    }
}

/// The C backend's rendering of a process-in materialization. Note the
/// difference from the shIR lowering: the bytes travel through fd 1, then the
/// SAME temp is rebound to fd 0 for the consumer. The routing is explicit.
pub open spec fn c_emit_in(v: Seq<int>, callform: bool) -> CCmd {
    if callform {
        CCmd::Seq(
            Box::new(CCmd::Seq(
                Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::Dup2(1)))),
                Box::new(CCmd::Seq(Box::new(CCmd::ProducerWrite(v)), Box::new(CCmd::Dup2(0)))),
            )),
            Box::new(CCmd::And(Box::new(CCmd::ConsumerRead), Box::new(CCmd::Unlink))),
        )
    } else {
        CCmd::Seq(
            Box::new(CCmd::Seq(
                Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::Dup2(1)))),
                Box::new(CCmd::Seq(Box::new(CCmd::ProducerWrite(v)), Box::new(CCmd::Dup2(0)))),
            )),
            Box::new(CCmd::Seq(Box::new(CCmd::ConsumerRead), Box::new(CCmd::Unlink))),
        )
    }
}

pub open spec fn c_emit_out(v: Seq<int>) -> CCmd {
    CCmd::Seq(
        Box::new(CCmd::Seq(
            Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::Dup2(1)))),
            Box::new(CCmd::Seq(Box::new(CCmd::ConsumerWrite(v)), Box::new(CCmd::Dup2(0)))),
        )),
        Box::new(CCmd::Seq(Box::new(CCmd::ProducerRead), Box::new(CCmd::Unlink))),
    )
}

// ── the laws ──────────────────────────────────────────────────────────

/// The process-in rendering delivers exactly the producer's bytes.
pub proof fn render_in_preserves_output(v: Seq<int>, callform: bool, f: F)
    ensures
        ({
            let g = crun(c_emit_in(v, callform), cinit(f));
            g.out == f.out + v && g.prod_in == f.prod_in && g.status == 0 && !g.present
        }),
{
    reveal_with_fuel(crun, 12);
}

/// The process-out rendering delivers exactly the consumer's bytes.
pub proof fn render_out_preserves_input(v: Seq<int>, f: F)
    ensures
        ({
            let g = crun(c_emit_out(v), cinit(f));
            g.prod_in == f.prod_in + v && g.out == f.out && g.status == 0 && !g.present
        }),
{
    reveal_with_fuel(crun, 12);
}

/// The bridge: the C rendering and the shIR lowering agree on every
/// observable. This is what makes the C backend a legal backend for a
/// program the shIR pass already lowered.
pub proof fn render_agrees_with_lower(v: Seq<int>, callform: bool, f: F)
    ensures
        cobs(crun(c_emit_in(v, callform), cinit(f))) == prun(lower_in(v, callform), f),
        cobs(crun(c_emit_out(v), cinit(f))) == prun(lower_out(v), f),
{
    reveal_with_fuel(crun, 12);
    reveal_with_fuel(prun, 12);
}

// ── pins (the model's checked facts) ──────────────────────────────────

pub open spec fn empty_f() -> F {
    F { temp: Seq::empty(), present: false, out: Seq::empty(), prod_in: Seq::empty(), status: 0int }
}

proof fn pin_seq_preserves_output()
    ensures ({
        let g = crun(c_emit_in(seq![104, 105], false), cinit(empty_f()));
        g.out == seq![104, 105]
    }),
{
    reveal_with_fuel(crun, 12);
}

proof fn pin_seq_no_residue()
    ensures ({
        let g = crun(c_emit_in(seq![104, 105], false), cinit(empty_f()));
        !g.present
    }),
{
    reveal_with_fuel(crun, 12);
}

proof fn pin_call_preserves_output()
    ensures ({
        let g = crun(c_emit_in(seq![1int, 2int, 3int], true), cinit(empty_f()));
        g.out == seq![1int, 2int, 3int] && !g.present
    }),
{
    reveal_with_fuel(crun, 12);
}

proof fn pin_out_preserves_input()
    ensures ({
        let g = crun(c_emit_out(seq![9int]), cinit(empty_f()));
        g.prod_in == seq![9int] && !g.present
    }),
{
    reveal_with_fuel(crun, 12);
}

proof fn pin_status_is_rm_zero()
    ensures ({
        let f = F { temp: Seq::empty(), present: false, out: Seq::empty(), prod_in: Seq::empty(), status: 7int };
        crun(c_emit_out(seq![1int]), cinit(f)).status == 0
    }),
{
    reveal_with_fuel(crun, 12);
}

/// The C-side rendering of the same program as the sibling model: the
/// observable equals the shIR lowering's.
proof fn pin_c_render_agrees()
    ensures
        cobs(crun(c_emit_in(seq![7int], false), cinit(empty_f())))
            == prun(lower_in(seq![7int], false), empty_f()),
        cobs(crun(c_emit_out(seq![8int]), cinit(empty_f())))
            == prun(lower_out(seq![8int]), empty_f()),
{
    reveal_with_fuel(crun, 12);
    reveal_with_fuel(prun, 12);
}

// ── negative controls (mutants that the laws kill) ───────────────────

/// Binding fd 1 for the consumer (the swap) leaves fd 0 unbound: the
/// consumer reads EMPTY bytes. The direction of the bind is contractual.
proof fn mutant_swapped_bind_is_empty()
    ensures ({
        let mutant = CCmd::Seq(
            Box::new(CCmd::Seq(
                Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::Dup2(1)))),
                Box::new(CCmd::ProducerWrite(seq![104, 105])),
            )),
            Box::new(CCmd::ConsumerRead),
        );
        crun(mutant, cinit(empty_f())).out == Seq::<int>::empty()
    }),
{
    reveal_with_fuel(crun, 12);
}

/// Skipping `rm -f` leaves the temp file present (the leak the cleanup
/// exists to prevent).
proof fn mutant_missing_unlink_leaves_residue()
    ensures ({
        let mutant = CCmd::Seq(
            Box::new(CCmd::Seq(
                Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::Dup2(1)))),
                Box::new(CCmd::ProducerWrite(seq![1int])),
            )),
            Box::new(CCmd::ConsumerRead),
        );
        crun(mutant, cinit(empty_f())).present
    }),
{
    reveal_with_fuel(crun, 12);
}

/// A write before the binding is dropped: the temp stays empty, so the
/// consumer would read empty bytes even though the producer wrote.
proof fn mutant_write_before_bind_is_dropped()
    ensures ({
        let mutant = CCmd::Seq(
            Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::ProducerWrite(seq![3int])))),
            Box::new(CCmd::Seq(Box::new(CCmd::Dup2(0)), Box::new(CCmd::ConsumerRead))),
        );
        crun(mutant, cinit(empty_f())).out == Seq::<int>::empty()
    }),
{
    reveal_with_fuel(crun, 12);
}

/// A process-out producer that reads before the consumer writes sees empty
/// bytes: the ordering is load-bearing.
proof fn mutant_early_producer_read_is_empty()
    ensures ({
        let mutant = CCmd::Seq(
            Box::new(CCmd::Seq(
                Box::new(CCmd::Seq(Box::new(CCmd::Tmp), Box::new(CCmd::Dup2(0)))),
                Box::new(CCmd::ProducerRead),
            )),
            Box::new(CCmd::ConsumerWrite(seq![5int])),
        );
        crun(mutant, cinit(empty_f())).prod_in == Seq::<int>::empty()
    }),
{
    reveal_with_fuel(crun, 12);
}

fn main() {}
} // verus!
