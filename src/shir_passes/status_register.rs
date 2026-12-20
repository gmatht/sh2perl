//! status-register — is the emitted status register (`__sh_rc`) observed?
//!
//! The python renderer carries the shell's `$?` in one module-level register.
//! `status_reads` decides, per statement, whether a store can be observed;
//! what is left after that are *helper-internal* stores (`__sh_cap` records a
//! capture's status, `sh2_redirect` returns `__sh_rc == 0`). When the emitted
//! program never reads the register anywhere, those stores are dead by
//! construction and can go.
//!
//! That is a decision about the *rendered text*, so it lives here rather than
//! inline in the renderer: the scan is a small text analysis (a helper body is
//! opaque to the IR), and every part of it — what counts as a store, what
//! counts as a read, the eval seam, and the `pass` that keeps a python block
//! non-empty — is testable without a renderer.
//!
//! Sharing: the register name is a python-backend convention, but the shape
//! (a module-level status variable written by helpers and read by `$?`
//! consumers) is what any backend carrying a status register has; a consumer
//! passes its own `may_strip` verdict from `status_reads`.

/// The register a consumer's emitted preamble uses.
pub const REGISTER: &str = "__sh_rc";

/// A store the strip owns: plain assignment, `global` re-declaration, or the
/// `globals()[…] = …` form helpers use to write it from a nested function.
pub fn is_store_line(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("__sh_rc = ")
        || t == "global __sh_rc"
        || (t.starts_with("globals()[") && t.contains(REGISTER) && t.contains("] ="))
}

/// Any remaining mention of the register on a line that is not one of our own
/// stores is a read: `sys.exit(__sh_rc)`, `return __sh_rc == 0`, `str(__sh_rc)`.
pub fn line_reads(line: &str) -> bool {
    line.contains(REGISTER) && !is_store_line(line)
}

/// Dynamic code (`eval "…"`, sourced text) asks for the status in text we
/// cannot see — the emitted `__sh_eval` seam — so such a program keeps the
/// register even when no visible line reads it.
pub fn has_eval_seam(lines: &[String]) -> bool {
    lines.iter().any(|l| l.contains("__sh_eval("))
}

/// Can the register's stores be removed from this program's lines?
///
/// `may_strip` is the consumer's liveness verdict (no reader anywhere and a
/// tail that leaves zero). Even then a visible read or an eval seam keeps it.
pub fn stores_are_dead(may_strip: bool, lines: &[String]) -> bool {
    may_strip && !has_eval_seam(lines) && !lines.iter().any(|l| line_reads(l))
}

/// The status register at a CAPTURE site.
///
/// `__sh_cap`/`__sh_cap_fd` store the command's status so that a later `$?`
/// read — or the process exit — can see it. One helper template serves every
/// call site, so the template keeps the register iff at least one site's status
/// is observable. `sites` is the per-site read-set verdict the consumer derived
/// (the python renderer feeds `status_reads::status_store_liveness` per
/// statement); all `false` means every capture is followed by a store that
/// overwrites it before any read, so the helper only returns text.
///
/// The unsound direction is a *missed* live site: an empty or short slice is
/// treated as "nothing observes", so a consumer that cannot localise a site
/// must hand it a `true` rather than drop it.
pub fn capture_keeps_register(sites: &[bool]) -> bool {
    sites.iter().any(|&s| s)
}

/// Do any of the preamble's own helper sources read the register?
///
/// A helper that reads it consumes the status of a command handed to it:
/// `sh2_redirect`/`sh2_block` return `__sh_rc == 0` for the command they wrap,
/// so a capture passed in must still write the register even when no line of
/// the program body reads it. A consumer checks this before choosing a
/// register-free template, since one template serves every call site.
pub fn preamble_reads_register<'a, I: IntoIterator<Item = &'a str>>(sources: I) -> bool {
    sources.into_iter().any(|src| src.lines().any(line_reads))
}

/// What a consumer should do with ONE line of a straight-line status analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineAction {
    /// leave the line alone
    Keep,
    /// the store on this line can never be observed and the line holds no
    /// other work: delete the line
    Drop,
    /// the store on this line can never be observed, but the line carries work
    /// (the store's VALUE is a call or a block, or the line has statements
    /// after the store): remove the WRITE and keep the work. A call that is
    /// the whole statement must survive — deleting it deletes the command.
    Unstore,
    /// the line's single load observes the value in the payload: substitute it
    /// (the store that produced it is `Drop`ped in the same plan)
    Fuse(String),
}

/// The consumer's spelling of the register in its EMITTED text.
///
/// The reasoning below is about *runs* of straight-line code, not about any
/// particular language, so the spellings are three closures. A backend whose
/// register is a plain assignment (`__sh_rc = …`) supplies different ones from
/// a backend whose register is a method call (`__SH_RC.store(…)`); both get the
/// same verdict from `plan_stores`.
pub struct Spelling<'a> {
    /// `Some(value)` when the whole line is a store that MAY be deleted, i.e.
    /// nothing but the write happens on it. `None` for a line that carries a
    /// store among other code: such a line is never deleted (the line's own
    /// purpose is the merge point for the value), though `shared_store` may
    /// still hand its value to a dominated fusion.
    pub solo_store: &'a dyn Fn(&str) -> Option<String>,
    /// `Some((value, offset))` for a store that SHARES its line with other
    /// statements, `offset` being where the write begins. The write must run on
    /// every path through the line — a write under an arm of it proves nothing
    /// about the readers below, so the consumer answers `None` there. Only the
    /// value is taken: such a line is `Unstore`d, never deleted.
    pub shared_store: &'a dyn Fn(&str) -> Option<(String, usize)>,
    /// Does this line write the register at all? A line that writes among other
    /// code still OVERWRITES, so it kills the pending store the same way.
    pub store_line: &'a dyn Fn(&str) -> bool,
    /// Does this line observe the register? A line that both stores and loads
    /// (a compound block) counts as a load — the conservative direction.
    pub reads: &'a dyn Fn(&str) -> bool,
    /// How many loads this line performs. A fuse rewrites ONE load, so a line
    /// with two would leave the second reading a register the plan has just
    /// stopped writing; those lines are never fused.
    pub loads_on_line: &'a dyn Fn(&str) -> usize,
    /// For a BARRIER line: `Some(true)` when a read here may observe the value
    /// the line begins with (keep the pending store), `Some(false)` when the
    /// line writes the register on every path before any read (the pending
    /// store is dead), `None` when the line says nothing about it.
    ///
    /// A barrier line is not invisible: `{ store(1); let v = load(); break }`
    /// overwrites before it reads, while `return ExitCode::from(load)` reads
    /// what came before it — and a store on a branch (`if !ran { store(0) }`)
    /// cannot prove anything dead.
    pub edge: &'a dyn Fn(&str) -> Option<bool>,
    /// Can control leave the straight line here? A brace, a jump, a loop edge.
    pub barrier: &'a dyn Fn(&str) -> bool,
    /// Is this line inside a loop body? A loop can re-enter its body, so the
    /// read that observes a body's trailing store may sit BEFORE it in the
    /// text (the next iteration), which no file-order scan can see. Such a
    /// store is kept.
    pub loop_body: &'a dyn Fn(usize) -> bool,
    /// Can this stored value be REPEATED at every read the store dominates?
    ///
    /// A value with no identity and no work can: a literal, or a conditional
    /// that re-encodes a `let`-bound name as two literals. Copying it to each
    /// dominated read is observationally identical, so the store itself can go.
    /// A backend whose register is a plain assignment quotes the same test; a
    /// backend that does not want the rule supplies `false` and gets the
    /// straight-line behaviour unchanged.
    pub dup_safe: &'a dyn Fn(&str) -> bool,
}

/// Plan the status register's lines: which stores are unobservable, and which
/// producer→reader pairs are adjacent enough to fuse.
///
/// The rule is straight-line liveness per RUN of the emitted text (a maximal
/// stretch that `barrier` does not cut):
///
/// - a store is DEAD when another store follows it in the same run before any
///   read — the later write overwrites it before anything can observe it;
/// - a store whose run has no read after it is dead when NO later run in the
///   file reads the register (the program never looks), and kept otherwise (a
///   fall-through, a loop's next iteration, or a branch may observe it — the
///   conservative direction, and the one a missed kill can never make wrong);
/// - the last store before a read is FUSED when its value can be moved to the
///   read's position without being changed in between: a LITERAL always can
///   (nothing between two lines of the same run can write the register, since
///   any such line would itself have ended the pending store), a plain NAME
///   only when the read is the store's very next line (a name can be
///   reassigned by the lines in between).
///
/// A fused value must be inert because the payload is MOVED: a call would
/// change when its side effects run. The consumer's `solo_store` already
/// refuses anything but a deletable write; the literal/name tests here are what
/// keep the rule from widening on its own.
pub fn plan_stores(lines: &[&str], sp: &Spelling) -> Vec<LineAction> {
    let n = lines.len();
    let mut plan = vec![LineAction::Keep; n];
    let is_store = |l: &str| (sp.store_line)(l);
    let is_read = |l: &str| (sp.reads)(l);
    let is_barrier = |l: &str| (sp.barrier)(l);

    // SEGMENTS: a maximal straight-line RUN, and each barrier line on its own.
    // A barrier is not invisible — the closer of `return ExitCode::from(load)`
    // is a BARRIER and a READ, and treating it as absent let the plan delete
    // the store that fed it (measured: the basename/dirname render lost two of
    // its six statements' statuses and printed the wrong exit codes).
    enum Seg {
        Run(usize, usize),
        Edge(usize),
    }
    let mut segs: Vec<Seg> = Vec::new();
    let mut start = 0usize;
    for (i, l) in lines.iter().enumerate() {
        if is_barrier(l) {
            if start < i {
                segs.push(Seg::Run(start, i));
            }
            segs.push(Seg::Edge(i));
            start = i + 1;
        }
    }
    if start < n {
        segs.push(Seg::Run(start, n));
    }

    // What does this segment do to a store that is still pending when it
    // begins? `Some(true)` — something here reads it (keep); `Some(false)` —
    // something here overwrites it on every path (dead); `None` — no event,
    // look at the next segment.
    //
    // A BARRIER that writes gets `Some(true)`: a write on a branch, in a loop
    // body or behind a jump does not necessarily happen, so it can never prove
    // an earlier write dead.
    let event = |seg: &Seg| -> Option<bool> {
        match *seg {
            Seg::Run(s, e) => {
                for l in &lines[s..e] {
                    if is_read(l) {
                        return Some(true);
                    }
                    if is_store(l) {
                        return Some(false);
                    }
                }
                None
            }
            Seg::Edge(i) => (sp.edge)(lines[i]),
        }
    };
    // does any segment from `si` on contain a line that reads the register?
    // (unambiguous, unlike `later_read`, which also encodes store/read order
    // within one barrier line)
    let mut read_later = vec![false; segs.len() + 1];
    for si in (0..segs.len()).rev() {
        read_later[si] = read_later[si + 1]
            || match segs[si] {
                Seg::Edge(i) => is_read(lines[i]),
                Seg::Run(s, e) => (s..e).any(|i| is_read(lines[i])),
            };
    }
    let mut later_read = vec![false; segs.len() + 1];
    for si in (0..segs.len()).rev() {
        later_read[si] = match event(&segs[si]) {
            Some(b) => b,
            None => later_read[si + 1],
        };
    }

    // A dead store is deleted; a dead store whose value is WORK (a call, a
    // block) is only un-written — the work stays where it is.
    let kill = |p: usize| -> LineAction {
        match (sp.solo_store)(lines[p]) {
            Some(v) if is_inert(&v) => LineAction::Drop,
            _ => LineAction::Unstore,
        }
    };
    let mut pending: Option<usize> = None; // the last store not yet decided
    let mut carry: Option<usize> = None; // …handed to the next barrier line
    for (si, seg) in segs.iter().enumerate() {
        match *seg {
            Seg::Edge(i) => {
                // A barrier ends the straight line. The store before it is NOT
                // carried into the next segment: the barrier opens a block, or
                // closes one, or jumps — so a reader after it may be reached on
                // a path that never ran the store. Only the barrier line ITSELF
                // runs after the store on this path, and only that line may
                // take the value.
                if let Some(p) = carry.take() {
                    let l = lines[i];
                    let t = l.trim_start();
                    // A closer (`}`, `} else if …`) can be reached from a path
                    // that never entered the block the store sits in, so its
                    // read is not dominated by that store. A loop header is a
                    // re-entry point: a later iteration's read there may follow
                    // a write this one has not made. Nothing fuses across
                    // either. Any other barrier line does run after the store,
                    // and its value may move into it when the read is the
                    // store's very next line (or the value is a literal, which
                    // nothing between the two can have changed).
                    let closed = t.starts_with('}')
                        || t.starts_with("return")
                        || t.starts_with("break")
                        || t.starts_with("continue")
                        || t.starts_with("while ")
                        || t.starts_with("for ")
                        || t.starts_with("loop")
                        || l.contains("break;")
                        || l.contains("continue;")
                        || l.contains("return ");
                    let fused = !closed
                        && !(sp.loop_body)(p)
                        && is_read(l)
                        && (sp.loads_on_line)(l) >= 1
                        && !read_later[si + 1]
                        // A line that does work before reading RC (e.g. calls a
                        // function that sets RC, then reads it) must not be
                        // fused to a prior store: refuse fusion when a statement
                        // precedes the load on the same line.
                        && !(l.contains("; ") && l.contains("__SH_RC.load("))
                        && (sp.solo_store)(lines[p])
                            .map(|v| is_literal_value(&v) || i == p + 1)
                            .unwrap_or(false);
                    if fused {
                        let v = (sp.solo_store)(lines[p]).unwrap_or_default();
                        plan[p] = LineAction::Drop;
                        plan[i] = LineAction::Fuse(v);
                    } else if !is_read(l) && !read_later[si + 1] && !(sp.loop_body)(p) {
                        // nothing after this barrier reads the register, and the
                        // barrier itself does not: nobody observes the value, so
                        // the store is dead (its work, if any, survives as
                        // `Unstore`)
                        plan[p] = kill(p);
                    }
                }
            }
            Seg::Run(s, e) => {
                for i in s..e {
                    let l = lines[i];
                    if is_store(l) {
                        // the previous store was overwritten before any read
                        if let Some(p) = pending.take() {
                            plan[p] = kill(p);
                        }
                        pending = Some(i);
                        continue;
                    }
                    if is_read(l) {
                        if let Some(p) = pending.take() {
                            // producer→reader: fuse when the value can move here.
                            // A LITERAL moves anywhere in the run (nothing here
                            // can change it); ANY other value moves only to the
                            // very next line, where moving it reorders nothing —
                            // `store(V); let x = load();` becomes `let x = (V);`,
                            // the same statement in the same place, so a call's
                            // side effects stay exactly where they were.
                            if (sp.loads_on_line)(l) >= 1 {
                                if let Some(v) = (sp.solo_store)(lines[p]) {
                                    let movable = is_literal_value(&v) || i == p + 1;
                                    if movable {
                                        plan[p] = LineAction::Drop;
                                        plan[i] = LineAction::Fuse(v);
                                    }
                                }
                            }
                        }
                    }
                }
                // a store with no read after it in this run: dead unless
                // something later can look at it — a later segment, or a
                // re-entry of this one. When a later segment DOES read, the
                // store is still pending, so the barrier that opens that
                // segment gets its chance to fuse the value into the read.
                if let Some(p) = pending.take() {
                    if !later_read[si + 1] && !(sp.loop_body)(p) {
                        plan[p] = kill(p);
                    } else if si + 1 < segs.len() {
                        // the next segment is a barrier line: it may read this
                        // value, and it is the only line that does so before
                        // the block structure changes
                        carry = Some(p);
                    }
                }
            }
        }
    }

    // ---- DOMINATED FUSION -------------------------------------------------
    // A store the straight-line scan cannot kill is still removable when its
    // value can be REPEATED at every read it dominates: each reader takes the
    // value itself and the store goes, which is the same `Fuse` verdict the
    // adjacent case gets, extended across the block structure. The store may
    // share its line with other statements (a derived-status header writes the
    // register between the `let` it tests and the `if` it feeds): such a line
    // is UN-WRITTEN, not deleted, and only when the consumer's `shared_store`
    // answers — i.e. when the write runs on every path through the line.
    //
    // Dominance is proved by a brace scan, not by a CFG, and only that far:
    //   * the scan stays inside the store's OWN block (`lows[i] < d` is the
    //     closer, which may be reached from a path that never ran the store),
    //   * it stops at the next write (after it the value is not this one),
    //   * a read a later iteration can reach again is fused only when nothing
    //     after it in the ENCLOSING loop body writes the register (that write,
    //     not this store, is what the next iteration would observe),
    //   * it stops at a `fn` header and at any line whose literals make the
    //     brace depth untrustworthy — an unbalanced quote means the depth this
    //     scan computed for every later line is a guess, and a guess here is a
    //     wrong answer, so the whole pass stands down for that file;
    //   * a value that re-encodes a NAME is repeated only at readers that name
    //     is still bound for: the store line's own binding has a scope, and a
    //     later `let` of the same name shadows only the readers inside ITS
    //     block. Tracking scopes (instead of vetoing on any later `let`) is
    //     what lets a sibling block's `let __sh_buf` leave the readers before
    //     it alone — and a reader that no longer names the value's binding is
    //     a reader the store cannot be removed without.
    // The store must not itself be a loop body: an earlier read in that body
    // (the previous iteration) would no longer see the value.
    let mut depths = vec![0i32; n + 1];
    let mut lows = vec![0i32; n];
    // For a line inside a loop body, the depth of the OUTERMOST body that can
    // run it again: the next iteration reaches a read there a second time,
    // after any write that follows it in the text. A line that HEADS a loop
    // re-runs the same way, so its own body counts too — a read in a `while`
    // condition is not dominated by a store above the loop.
    let mut reentry: Vec<Option<i32>> = vec![None; n];
    let mut open_loops: Vec<i32> = Vec::new();
    let mut trustworthy = true;
    for (i, l) in lines.iter().enumerate() {
        reentry[i] = open_loops.first().copied();
        match brace_span(l) {
            Some((low, delta)) => {
                depths[i + 1] = depths[i] + delta;
                lows[i] = depths[i] + low;
                let t = l.trim_start();
                if delta > 0
                    && (t.starts_with("while ") || t.starts_with("for ") || t.starts_with("loop"))
                {
                    let body = depths[i + 1];
                    reentry[i] = Some(reentry[i].map_or(body, |d| d.min(body)));
                    open_loops.push(body);
                }
                while open_loops.last().is_some_and(|d| *d > depths[i + 1]) {
                    open_loops.pop();
                }
            }
            None => {
                trustworthy = false;
                break;
            }
        }
    }
    if trustworthy {
        for p in 0..n {
            if plan[p] != LineAction::Keep || (sp.loop_body)(p) {
                continue;
            }
            // A store that is the WHOLE line is deleted; one that shares its
            // line with other statements is un-written in place. `at` is where
            // the write begins, and the whole line for a solo store (nothing
            // follows it, so nothing on the line can bind its own value).
            let (v, at, solo) = match (sp.solo_store)(lines[p]) {
                Some(v) => (v, lines[p].len(), true),
                None => match (sp.shared_store)(lines[p]) {
                    Some((v, at)) => (v, at, false),
                    None => continue,
                },
            };
            if !(sp.dup_safe)(&v) {
                continue;
            }
            // the name whose value the store re-encodes, if it has one: a
            // conditional's key, or the plain name itself. A reader may repeat
            // the value only while that name still means what it meant here —
            // a literal has no name, so it reads the same anywhere.
            let key: Option<String> = conditional_literal_key(&v).map(str::to_string).or_else(|| {
                let t = stripped(&v);
                (is_inert(t) && !is_number(t)).then(|| t.to_string())
            });
            // Where the store's own line binds that name, and how far its scope
            // reaches. A reader outside it cannot name the value at all, so the
            // value cannot be repeated there.
            let mut own_end = n;
            if let Some(k) = key.as_deref() {
                if let Some(off) = bind_offset(&lines[p], k) {
                    if off >= at {
                        // the name is re-bound after the write: the value's
                        // referent ends on the store's own line
                        continue;
                    }
                    let Some(end) = binding_scope_end(&lines, &lows, &depths, p, off) else {
                        continue;
                    };
                    own_end = end;
                }
            }
            let d = depths[p];
            let mut reads: Vec<usize> = Vec::new();
            // later bindings of the key that are still in scope: `(depth, first
            // line after their block)`. A sibling block's `let` opens a scope
            // none of the store's readers sits in, and its block closing empties
            // it, so it vetoes neither the readers before it nor those after it.
            let mut shadow: Vec<(i32, usize)> = Vec::new();
            let mut ok = true;
            for i in p + 1..n {
                // The store's own block ends here: a line that dips below the
                // store's depth can be reached on a path that never ran it. A
                // line that merely closes a block opened AFTER the store (`}`
                // joining an inner `if`) is still dominated, so the scan steps
                // over it and keeps reading the join.
                if lows[i] < d {
                    break;
                }
                let l = lines[i];
                if is_store(l) {
                    break;
                }
                if l.trim_start().starts_with("fn ") {
                    break;
                }
                if let Some(k) = key.as_deref() {
                    shadow.retain(|&(_, end)| i < end);
                    let mut bound_here = false;
                    if let Some(off) = bind_offset(l, k) {
                        let Some(end) = binding_scope_end(&lines, &lows, &depths, i, off) else {
                            ok = false;
                            break;
                        };
                        let opened = brace_span(&l[..off]).map_or(0, |(_, d)| d);
                        shadow.push((depths[i] + opened, end));
                        bound_here = true;
                    }
                    if is_read(l) && (bound_here || !shadow.is_empty() || i >= own_end) {
                        // this reader names a different binding (or none), so
                        // the value cannot be repeated on it — and the store
                        // cannot go while it reads the register
                        ok = false;
                        break;
                    }
                }
                if is_read(l) {
                    // A line that does work before reading RC (e.g. calls a
                    // function that sets RC, then reads it) must not be fused
                    // to a prior store: the prior store does not dominate.
                    if l.contains("; ") && l.contains("__SH_RC.load(") {
                        ok = false;
                        break;
                    }
                    // every load on the line observes the SAME register value,
                    // so one stored value replaces them all — unless the line
                    // runs again in a later iteration, which would see whatever
                    // the body writes after it
                    if let Some(ld) = reentry[i] {
                        let end = (i + 1..n).find(|&j| depths[j + 1] < ld).unwrap_or(n);
                        if lines[i + 1..end].iter().any(|l| is_store(l)) {
                            ok = false;
                            break;
                        }
                    }
                    reads.push(i);
                }
            }
            if !ok || reads.is_empty() {
                continue;
            }
            plan[p] = if solo {
                LineAction::Drop
            } else {
                LineAction::Unstore
            };
            for i in reads {
                plan[i] = LineAction::Fuse(v.clone());
            }
        }

        // ---- DEAD ACROSS THE BLOCK EDGE -----------------------------------
        // The straight-line scan cannot see past a closer, so a store that is
        // the last statement of a block survives even when the very next
        // statement — after the block closes — overwrites it first. Every path
        // through the store reaches that write before any read, so the store is
        // dead, whether or not the block ran.
        //
        // The proof is deliberately narrow: between the store and the write
        // there may be nothing but PURE closers (`}`), which is what makes the
        // write the next statement on every path. A `} else {` is not a pure
        // closer (it opens the sibling arm, which this path skips, so a write
        // inside it is not reached at all), and a jump is not a closer
        // (it leaves without executing what follows). The write must also sit
        // SHALLOWER than the store, i.e. outside the block that is closing,
        // and must not read the register before it writes it.
        for p in 0..n {
            if plan[p] != LineAction::Keep
                || (sp.solo_store)(lines[p]).is_none()
                || (sp.loop_body)(p)
            {
                continue;
            }
            // the first statement after the store that is not a pure closer
            let next = (p + 1..n).find(|&i| !matches!(lines[i].trim(), "}" | "};"));
            // …and the line must not read the register at all: a line that
            // loads before it stores observes the value being called dead (the
            // renderer writes one statement per line, so this only refuses the
            // compound shapes it does not emit)
            let dead = next.is_some_and(|i| {
                depths[i] < depths[p] && is_store(lines[i]) && !is_read(lines[i])
            });
            if dead {
                plan[p] = kill(p);
            }
        }
    }
    plan
}

/// A value with no identity at all: a decimal literal, optionally
/// parenthesised, optionally cast. Nothing in between can change it, so it may
/// be moved to a read anywhere in the same straight-line run.
pub fn is_literal_value(value: &str) -> bool {
    is_number(stripped(value))
}

/// Strip the `as <int>` cast and the wrapping parens the renderer leaves
/// around a value, so every shape below reads the same expression underneath.
fn stripped(value: &str) -> &str {
    let mut v = value.trim();
    for cast in ["as i32", "as i64", "as u8", "as usize"] {
        if let Some(rest) = v.strip_suffix(cast) {
            v = rest.trim();
        }
    }
    v.trim_start_matches('(').trim_end_matches(')').trim()
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// A decimal literal: signed and/or underscore-separated, and nothing else.
fn is_number(v: &str) -> bool {
    !v.is_empty()
        && v.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '+' || c == '_')
        && !v.trim_start_matches(['-', '+']).is_empty()
}

/// A plain identifier: no field, call or index, so reading it again is free.
fn is_plain_name(v: &str) -> bool {
    let mut c = v.chars();
    matches!(c.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && c.all(is_ident_char)
}

/// Can this stored value be moved to the read's position?
///
/// Only a value with no work in it: a decimal literal (optionally parenthesised
/// or cast) or a plain identifier. A call, a block, a `match`, a string
/// literal that builds a `String` — all of those carry a side effect or a
/// construction whose position is observable, so they stay where they are.
pub fn is_inert(value: &str) -> bool {
    let v = stripped(value);
    is_number(v) || is_plain_name(v)
}

/// The key of a value that re-encodes a NAME as two literals:
/// `if __sh_buf { 0 } else { 1 }` → `Some("__sh_buf")`.
///
/// The renderer emits exactly this shape for a test's derived status, so a
/// reader of the register can read the same expression the test wrote, as long
/// as the name has not been re-bound in between (the caller checks that) and
/// the name is a plain identifier (a call or a field would have to be
/// re-evaluated — and then it would be work, not a re-encoding).
pub fn conditional_literal_key(value: &str) -> Option<&str> {
    let v = stripped(value);
    let rest = v.strip_prefix("if ")?;
    let (key, body) = rest.split_once('{')?;
    let key = key.trim();
    if !is_plain_name(key) {
        return None;
    }
    let body = body.trim_end();
    let (then_arm, else_rest) = body.split_once('}')?;
    let else_rest = else_rest.trim_start();
    let else_rest = else_rest.strip_prefix("else")?.trim_start();
    let else_rest = else_rest.strip_prefix('{')?;
    let (else_arm, tail) = else_rest.split_once('}')?;
    if !tail.trim().is_empty() {
        return None;
    }
    if !is_literal_value(then_arm) || !is_literal_value(else_arm) {
        return None;
    }
    Some(key)
}

/// Is this value safe to REPEAT at every read its store dominates?
pub fn dup_safe_value(value: &str) -> bool {
    is_literal_value(value) || conditional_literal_key(value).is_some()
}

/// `(lowest depth reached inside the line, net change)` relative to the depth
/// the line starts at, or `None` when the line has an unterminated literal and
/// no depth can be trusted.
///
/// String and char literals are skipped because the emitter writes braces
/// inside them all the time (`format!("{} | {}", …)`, `'{'`), and counting
/// those as structure is how a brace scan silently answers the wrong question.
pub fn brace_span(line: &str) -> Option<(i32, i32)> {
    let b = line.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut low = 0i32;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                let mut closed = false;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == b'"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return None;
                }
            }
            b'\'' => {
                // `'x'`, `'\n'`, `'\\'` — a char literal. A stray quote (a
                // lifetime in a type) is not structure either.
                if i + 2 < b.len() && b[i + 1] == b'\\' {
                    let mut j = i + 2;
                    while j < b.len() && b[j] != b'\'' {
                        j += 1;
                    }
                    if j >= b.len() {
                        return None;
                    }
                    i = j + 1;
                } else if i + 2 < b.len() && b[i + 2] == b'\'' {
                    i += 3;
                } else {
                    i += 1;
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth < low {
                    low = depth;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    Some((low, depth))
}

/// Where does this line introduce a NEW binding of `name`, so that a value
/// written in terms of the old one no longer means the same thing after it?
///
/// The renderer's `__sh_buf` is a `let`, so it cannot be reassigned — but a
/// nested block may shadow it, and a reader after the shadow would then read a
/// different variable. `let`, `let mut` and a `for` pattern all bind. The offset
/// returned is where the binding starts, so the caller can work out the SCOPE
/// it opens: a `let` binds from its line to the end of its block, and that is
/// what decides which readers it shadows (`binding_scope_end`).
fn bind_offset(line: &str, name: &str) -> Option<usize> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    let mut from = 0usize;
    while let Some(i) = t[from..].find("let ") {
        let at = from + i;
        // the PATTERN runs to the `=` that assigns it, and a pattern binds
        // through every shape it names: `let x`, `let mut x`, `let (a, b)`
        // (the renderer's `let (__sh_ch, __sh_res) = __sh_capture_rc(…)` is
        // exactly the case a `starts_with` test misses)
        let after = &t[at + 4..];
        let pat = &after[..after.find('=').unwrap_or(after.len())];
        if pat.split(|c: char| !is_ident_char(c)).any(|w| w == name) {
            return Some(indent + at);
        }
        from = at + 4;
    }
    if let Some(rest) = t.strip_prefix("for ") {
        if let Some((pat, _)) = rest.split_once(" in ") {
            if pat.split(|c: char| !is_ident_char(c)).any(|w| w == name) {
                return Some(indent);
            }
        }
    }
    None
}

/// Does this line bind `name` at all?
fn binds_name(line: &str, name: &str) -> bool {
    bind_offset(line, name).is_some()
}

/// The first line after a binding made at `off` on line `idx` whose scope has
/// ended — i.e. the first line a reader can no longer name the value on.
///
/// A binding lives in the block it is written in, so its scope ends either where
/// that block closes in the text, or on its own line when the block closes there
/// (`= { let x = …; … }`). `None` when the line's literals are unbalanced and no
/// depth can be trusted.
fn binding_scope_end(
    lines: &[&str],
    lows: &[i32],
    depths: &[i32],
    idx: usize,
    off: usize,
) -> Option<usize> {
    let (_, opened) = brace_span(&lines[idx][..off])?;
    let (rest_low, _) = brace_span(&lines[idx][off..])?;
    if rest_low < 0 {
        // the block the binding sits in closes on the binding's own line
        return Some(idx + 1);
    }
    let block = depths[idx] + opened;
    Some((idx + 1..lines.len()).find(|&i| lows[i] < block).unwrap_or(lines.len()))
}

/// Could any statement after `idx` read the register?
///
/// `raise` and `sys.exit(…)` end the flow; `if`/`elif`/`else`/`try`/`except`/
/// `finally` headers only introduce it (the statements under them are checked
/// in turn, since they follow the store too). Everything else could read.
fn no_reader_follows(lines: &[String], idx: usize) -> bool {
    lines.iter().skip(idx + 1).filter(|l| !l.trim().is_empty()).all(|l| {
        let t = l.trim();
        t.starts_with("raise")
            || t.starts_with("sys.exit(")
            || t.starts_with("if ")
            || t.starts_with("elif ")
            || t.starts_with("else:")
            || t.starts_with("try:")
            || t.starts_with("except")
            || t.starts_with("finally:")
            || t == "pass"
    })
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// Drop the stores of a helper body that nothing after them can read.
///
/// The `__sh_exit` shape: it stores the code, then only `raise`s (the
/// `__ShSubExit` handler assigns the same code from the exception) or calls
/// `sys.exit` (the process ends). Such a store is dead even when the body reads
/// the register later, because no read can happen between the store and the
/// end of the helper.
///
/// Unlike `strip_dead_stores` this removes *single* stores while the helper's
/// other statements stay, so the block must still be valid: the line is dropped
/// when a following sibling exists, kept as `pass` when it was its block's only
/// statement.
pub fn strip_unread_stores(lines: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        if !is_store_line(l) || !no_reader_follows(lines, i) {
            kept.push(l.clone());
            continue;
        }
        let sibling = lines
            .iter()
            .skip(i + 1)
            .find(|n| !n.trim().is_empty())
            .map(|n| indent(n) >= indent(l))
            .unwrap_or(false);
        if sibling {
            continue;
        }
        // nothing follows at this depth: the store was its block's only
        // statement when its header (a `:` line) directly precedes it.
        let opens_block = kept
            .iter()
            .rev()
            .find(|n| !n.trim().is_empty())
            .map(|p| p.trim_end().ends_with(':'))
            .unwrap_or(false);
        if opens_block {
            kept.push(format!("{}pass", " ".repeat(indent(l))));
        }
    }
    kept
}

/// Remove every store line, or return `None` when the register must stay.
///
/// A store can be the ONLY statement of a python block
/// (`except OSError: __sh_rc = 127`), so removing it outright leaves an
/// `IndentationError`. The test for "the block still has a statement" is the
/// *preceding* line: a line indented at least as deep as the store is a
/// sibling inside the same block; a shallower one is the block's header. Without one, the store becomes `pass` at the same
/// indentation; with one, it is dropped.
pub fn strip_dead_stores(may_strip: bool, lines: &[String]) -> Option<Vec<String>> {
    if !stores_are_dead(may_strip, lines) {
        return None;
    }
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        if !is_store_line(l) {
            kept.push(l.clone());
            continue;
        }
        let next = lines.iter().skip(i + 1).find(|n| !n.trim().is_empty());
        let ends_block = match next {
            None => true,
            Some(n) => indent(n) <= indent(l),
        };
        if ends_block {
            kept.push(format!("{}pass", " ".repeat(indent(l))));
        }
    }
    Some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn store_lines_are_recognised_in_every_spelling() {
        assert!(is_store_line("__sh_rc = 0"));
        assert!(is_store_line("    __sh_rc = subprocess.call(argv)"));
        assert!(is_store_line("    global __sh_rc"));
        assert!(is_store_line(r#"    globals()["__sh_rc"] = 127"#));
        assert!(is_store_line("    globals()['__sh_rc'] = 127"));
        assert!(!is_store_line("    return __sh_rc == 0"));
        assert!(!is_store_line("sys.exit(__sh_rc)"));
    }

    #[test]
    fn reads_are_anything_that_mentions_the_register_outside_a_store() {
        assert!(line_reads("sys.exit(__sh_rc)"));
        assert!(line_reads("    return __sh_rc == 0"));
        assert!(line_reads("if __sh_rc != 0:"));
        assert!(!line_reads("__sh_rc = 0"));
        assert!(!line_reads("    globals()[\"__sh_rc\"] = 3"));
        assert!(!line_reads("print(\"unrelated\")"));
    }

    #[test]
    fn a_program_with_a_visible_reader_keeps_the_register() {
        let l = lines(&["__sh_rc = 0", "print(\"x\")"]);
        assert!(strip_dead_stores(true, &l).is_some());
        let l = lines(&["__sh_rc = 0", "sys.exit(__sh_rc)"]);
        assert!(strip_dead_stores(true, &l).is_none());
    }

    #[test]
    fn an_eval_seam_keeps_the_register() {
        let l = lines(&["__sh_rc = 0", "__sh_eval(\"test \\\"$x\\\"\")"]);
        assert!(strip_dead_stores(true, &l).is_none());
        assert!(!stores_are_dead(true, &l));
    }

    #[test]
    fn a_consumer_verdict_of_false_keeps_the_register() {
        let l = lines(&["__sh_rc = 0"]);
        assert!(strip_dead_stores(false, &l).is_none());
    }

    #[test]
    fn a_store_that_ends_its_block_becomes_pass() {
        // `except OSError:` whose only statement is the store
        let l = lines(&[
            "def f():",
            "    try:",
            "        run()",
            "    except OSError:",
            "        __sh_rc = 127",
            "    return 0",
        ]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(
            out,
            lines(&[
                "def f():",
                "    try:",
                "        run()",
                "    except OSError:",
                "        pass",
                "    return 0",
            ])
        );
    }

    #[test]
    fn a_store_with_a_same_indent_follower_is_still_a_block_header_case() {
        // `raise` is a sibling of the store, not a child of it, so the
        // store was the block's first statement: `pass` keeps it valid.
        let l = lines(&[
            "    except OSError:",
            "        __sh_rc = 1",
            "        raise",
        ]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(
            out,
            lines(&["    except OSError:", "        pass", "        raise"])
        );
    }

    #[test]
    fn a_store_followed_by_a_deeper_line_is_dropped() {
        // a store cannot be followed by a nested suite in python today; the
        // branch exists so the rule is "the block continues" rather than
        // "always pass", and is pinned here.
        let l = lines(&["        __sh_rc = 1", "            nested()"]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(out, lines(&["            nested()"]));
    }

    #[test]
    fn a_lone_store_in_a_block_becomes_pass_even_with_a_following_sibling() {
        let l = lines(&[
            "    except subprocess.CalledProcessError as e:",
            "        __sh_rc = e.returncode",
            "        return 1",
        ]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(
            out,
            lines(&[
                "    except subprocess.CalledProcessError as e:",
                "        pass",
                "        return 1",
            ])
        );
    }

    #[test]
    fn a_trailing_store_becomes_pass() {
        let l = lines(&["def f():", "    __sh_rc = 1", ""]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(out, lines(&["def f():", "    pass", ""]));
    }

    #[test]
    fn a_capture_template_keeps_the_register_only_for_a_live_site() {
        assert!(!capture_keeps_register(&[]));
        assert!(!capture_keeps_register(&[false, false]));
        assert!(capture_keeps_register(&[false, true]));
    }

    #[test]
    fn a_preamble_helper_that_reads_the_register_needs_it_kept() {
        assert!(!preamble_reads_register(Vec::<&str>::new()));
        assert!(!preamble_reads_register([
            "def __sh_atoi(s):\n    return int(s or 0)",
            "def __sh_cap(argv, env):\n    __sh_rc = 0\n    return \"\"",
        ]));
        assert!(preamble_reads_register([
            "def sh2_redirect(cap, redirects):\n    return __sh_rc == 0",
        ]));
    }

    #[test]
    fn a_store_whose_continuation_only_exits_is_unread() {
        // the `__sh_exit` shape: store, subshell raise, process exit
        let l = lines(&[
            "def __sh_exit(v):",
            "    try:",
            "        __c = int(str(v).strip())",
            "    except (ValueError, TypeError):",
            "        __c = 2",
            "    globals()[\"__sh_rc\"] = __c",
            "    if globals().get(\"__sh_sub_depth\", 0) > 0:",
            "        raise __ShSubExit(__c)",
            "    sys.exit(__c)",
        ]);
        let out = strip_unread_stores(&l);
        assert!(!out.iter().any(|x| is_store_line(x)), "store removed: {out:?}");
        assert!(!out.iter().any(|x| x.trim() == "pass"), "no pass needed: {out:?}");
        assert!(out.iter().any(|x| x.trim() == "sys.exit(__c)"));
    }

    #[test]
    fn a_store_before_a_return_is_kept() {
        // `__sh_cap`: the status is the body's later `$?`; `return` may read.
        let l = lines(&[
            "    except OSError:",
            "        __sh_rc = 127",
            "        return \"\"",
        ]);
        assert_eq!(strip_unread_stores(&l), l);
    }

    #[test]
    fn an_unread_store_that_was_its_blocks_only_statement_becomes_pass() {
        let l = lines(&["    if sub_depth > 0:", "        __sh_rc = 1", "    else:", "        sys.exit(1)"]);
        let out = strip_unread_stores(&l);
        assert_eq!(
            out,
            lines(&["    if sub_depth > 0:", "        pass", "    else:", "        sys.exit(1)"])
        );
    }

    #[test]
    fn a_trailing_unread_store_with_no_header_is_dropped() {
        let l = lines(&["    x = 1", "    __sh_rc = 3", ""]);
        let out = strip_unread_stores(&l);
        assert_eq!(out, lines(&["    x = 1", ""]));
    }

    // ---- the spelling-agnostic store plan -------------------------------

    /// The rust spelling, as the consumer supplies it: `__SH_RC.store(V, …);`
    /// on a line of its own, `__SH_RC.load(…)` anywhere, braces/jumps as cuts.
    fn rust_like(l: &str) -> (Option<String>, bool, bool) {
        let t = l.trim();
        let solo = t
            .strip_prefix("__SH_RC.store(")
            .and_then(|rest| rest.strip_suffix(");"))
            .filter(|_| t.matches(';').count() == 1)
            .and_then(|args| args.split_once(", Ordering::Relaxed").map(|(v, _)| v.trim().to_string()));
        let reads = t.contains("__SH_RC.load(");
        let barrier = t.contains('{')
            || t.contains('}')
            || t.starts_with("if ")
            || t.starts_with("while ")
            || t.contains("break")
            || t.contains("continue")
            || t.contains("return");
        (solo, reads, barrier)
    }

    /// The shared-line spelling for tests: the value of a write that is NOT the
    /// line's only statement, and where the write starts.
    fn rust_shared(l: &str) -> Option<(String, usize)> {
        if rust_like(l).0.is_some() || l.matches("__SH_RC.store(").count() != 1 {
            return None;
        }
        let at = l.find("__SH_RC.store(")?;
        let rest = &l[at + "__SH_RC.store(".len()..];
        let end = rest.find(");")?;
        let v = rest[..end].split_once(", Ordering::Relaxed")?.0.trim().to_string();
        Some((v, at))
    }

    fn plan(text: &[&str]) -> Vec<LineAction> {
        let sp = Spelling {
            solo_store: &|l| rust_like(l).0,
            shared_store: &|l| rust_shared(l),
            store_line: &|l| l.trim().contains("__SH_RC.store("),
            reads: &|l| rust_like(l).1,
            loads_on_line: &|l| l.matches("__SH_RC.load(").count(),
            edge: &|l| {
                let t = l.trim();
                let st = t.find("__SH_RC.store(");
                let rd = t.find("__SH_RC.load(");
                match (st, rd) {
                    (Some(a), Some(b)) => Some(a > b),
                    (None, Some(_)) => Some(true),
                    (Some(_), None) => {
                        let conditional = t.starts_with("if ")
                            || t.starts_with("else")
                            || t.starts_with("while ")
                            || t.starts_with("for ")
                            || t.starts_with("match ")
                            || t.starts_with("loop");
                        Some(!conditional)
                    }
                    (None, None) => None,
                }
            },
            barrier: &|l| rust_like(l).2,
            loop_body: &|_| false,
            dup_safe: &|v| dup_safe_value(v),
        };
        plan_stores(text, &sp)
    }

    #[test]
    fn a_store_overwritten_before_any_read_is_dropped() {
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "__SH_RC.store(1, Ordering::Relaxed);",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        // the first is overwritten; the second is read at once and fuses
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[1], LineAction::Drop);
        assert_eq!(p[2], LineAction::Fuse("1".to_string()));
    }

    #[test]
    fn a_dead_store_whose_value_is_a_call_is_unwritten_not_deleted() {
        // `store(__sh_run(…))` IS the command: deleting the line deletes the
        // command. Measured: `basename 'a/b.txt' '.txt'` disappeared from
        // every render that had a second statement after it.
        let p = plan(&[
            "__SH_RC.store(__sh_run(\"basename a\"), Ordering::Relaxed);",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "print!(\"x\");",
        ]);
        assert_eq!(p[0], LineAction::Unstore);
        assert_eq!(p[1], LineAction::Drop);
    }

    #[test]
    fn every_load_on_a_fused_line_takes_the_value() {
        // both loads read the register at the same instant, so both take the
        // one value and the store goes; the renderer rewrites every load on the
        // line, not just the first
        let p = plan(&[
            "__SH_RC.store(1, Ordering::Relaxed);",
            "let a = __SH_RC.load(Ordering::Relaxed); let b = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[1], LineAction::Fuse("1".to_string()));
    }

    #[test]
    fn a_store_nothing_ever_reads_is_dropped() {
        let p = plan(&[
            "print!(\"x\");",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "print!(\"y\");",
        ]);
        assert_eq!(p[1], LineAction::Drop);
        assert_eq!(p[0], LineAction::Keep);
    }

    #[test]
    fn a_store_a_later_run_overwrites_before_reading_is_dead() {
        // the later run WRITES first, so the read at its end observes that
        // write, not this store
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "if x {",
            "__SH_RC.store(1, Ordering::Relaxed);",
            "}",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        // the read is in a LATER run, so the store it observes is kept as is
        assert_eq!(p[2], LineAction::Keep);
        assert_eq!(p[4], LineAction::Keep);
    }

    #[test]
    fn a_store_a_later_run_could_read_is_kept() {
        // a LOOP may re-enter its body, and the next iteration observes a write
        // this iteration has not made yet — the one shape the dominant-store
        // pass must stand down for
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "while cond {",
            "let s = __SH_RC.load(Ordering::Relaxed);",
            "__SH_RC.store(1, Ordering::Relaxed);",
            "}",
        ]);
        assert_eq!(p[0], LineAction::Keep);
    }

    #[test]
    fn a_dominated_store_feeds_every_read_inside_its_own_block() {
        // an `if` does not re-enter: the store runs first, nothing writes in
        // between, so each read takes the literal and the store goes
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "if cond {",
            "let s = __SH_RC.load(Ordering::Relaxed);",
            "}",
            "let t = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[2], LineAction::Fuse("0".to_string()));
        assert_eq!(p[4], LineAction::Fuse("0".to_string()));
    }

    #[test]
    fn a_dominated_store_stops_at_the_next_write() {
        // the read after the write observes THAT write, not this store
        let p = plan(&[
            "if outer {",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "let a = __SH_RC.load(Ordering::Relaxed);",
            "__SH_RC.store(1, Ordering::Relaxed);",
            "let b = __SH_RC.load(Ordering::Relaxed);",
            "}",
        ]);
        assert_eq!(p[1], LineAction::Drop);
        assert_eq!(p[2], LineAction::Fuse("0".to_string()));
        // the second store is read at once, so it fuses into that read
        assert_eq!(p[3], LineAction::Drop);
        assert_eq!(p[4], LineAction::Fuse("1".to_string()));
    }

    #[test]
    fn a_sibling_branch_read_is_not_dominated() {
        // the else arm never ran the store, so its read is not this value; the
        // closer (which dips below the store's depth) ends the scan
        let p = plan(&[
            "if cond {",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "} else if __SH_RC.load(Ordering::Relaxed) == 0 {",
            "}",
        ]);
        assert_eq!(p[1], LineAction::Keep);
    }

    #[test]
    fn a_read_after_an_inner_block_still_sees_the_store() {
        // the inner `}` dips to the store's own depth, not below it: the store
        // still dominates the read after the join, so it fuses
        let p = plan(&[
            "if cond {",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "{",
            "print!(\"inner\");",
            "}",
            "let a = __SH_RC.load(Ordering::Relaxed);",
            "}",
        ]);
        assert_eq!(p[1], LineAction::Drop);
        assert_eq!(p[5], LineAction::Fuse("0".to_string()));
    }

    #[test]
    fn a_read_inside_a_loop_body_fuses_when_nothing_follows_it() {
        // no write after the read, so every iteration sees the same value
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "while go {",
            "let a = __SH_RC.load(Ordering::Relaxed);",
            "}",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[2], LineAction::Fuse("0".to_string()));
    }

    #[test]
    fn a_read_inside_a_loop_body_is_not_fused_past_a_later_write() {
        // the next iteration reaches the read again, after the body's own
        // write, so the register no longer holds this store's value there
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "while go {",
            "let a = __SH_RC.load(Ordering::Relaxed);",
            "__SH_RC.store(__sh_next(), Ordering::Relaxed);",
            "}",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[2], LineAction::Keep);
    }

    #[test]
    fn a_read_in_a_loop_condition_is_not_dominated() {
        // the condition is re-evaluated on every iteration, after the body's
        // write, so a store above the loop does not reach it alone
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "while __SH_RC.load(Ordering::Relaxed) == 1 {",
            "__SH_RC.store(__sh_next(), Ordering::Relaxed);",
            "}",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[1], LineAction::Keep);
    }

    #[test]
    fn a_write_across_a_closer_must_not_read_at_all() {
        // the first statement after the closer writes, but it also loads: the
        // order within the line decides whether it sees the earlier value, so
        // a line that mentions a load never proves the store dead
        let q = plan(&[
            "if c {",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "}",
            "let s = __SH_RC.load(Ordering::Relaxed); __SH_RC.store(1, Ordering::Relaxed);",
        ]);
        assert_eq!(q[1], LineAction::Keep);
        // a line that only writes kills the store on the other side
        let p = plan(&[
            "if c {",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "}",
            "__SH_RC.store(1, Ordering::Relaxed);",
        ]);
        assert_eq!(p[1], LineAction::Drop);
    }

    #[test]
    fn a_conditional_value_reads_the_name_it_re_encodes() {
        // `if __sh_buf { 0 } else { 1 }` is a re-encoding of `__sh_buf`: a
        // reader may read the same expression while the name stands unchanged
        let p = plan(&[
            "__SH_RC.store(if __sh_buf { 0 } else { 1 }, Ordering::Relaxed);",
            "if cond {",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[2], LineAction::Fuse("if __sh_buf { 0 } else { 1 }".to_string()));
    }

    #[test]
    fn a_shadowed_name_keeps_the_conditional_store() {
        // a nested `let` re-binds the name the stored value was written in
        // terms of, so a later reader would read a different variable
        let p = plan(&[
            "__SH_RC.store(if __sh_buf { 0 } else { 1 }, Ordering::Relaxed);",
            "let __sh_buf = other();",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[2], LineAction::Keep);
    }

    #[test]
    fn a_call_value_is_never_moved_to_the_read() {
        // a call carries work: it may only move when the read is its very next
        // line (nothing is reordered), never further down the run
        let p = plan(&[
            "__SH_RC.store(__sh_run_argv(&[\"ls\"]), Ordering::Relaxed);",
            "print!(\"in between\");",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[2], LineAction::Keep);
        // …and the adjacent pair fuses: the same statement, in the same place
        let q = plan(&[
            "__SH_RC.store(__sh_run_argv(&[\"ls\"]), Ordering::Relaxed);",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(q[0], LineAction::Drop);
        assert_eq!(q[1], LineAction::Fuse("__sh_run_argv(&[\"ls\"])".to_string()));
    }

    #[test]
    fn a_literal_travels_to_a_read_further_down_the_same_run() {
        // nothing between the two can write the register (any such line would
        // itself have ended the pending store), so `0` is still the value
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "print!(\"in between\");",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[2], LineAction::Fuse("0".to_string()));
    }

    #[test]
    fn a_name_travels_only_to_the_next_line() {
        // `__sh_status` can be reassigned by the line in between
        let near = plan(&[
            "__SH_RC.store(__sh_status, Ordering::Relaxed);",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(near[1], LineAction::Fuse("__sh_status".to_string()));
        let far = plan(&[
            "__SH_RC.store(__sh_status, Ordering::Relaxed);",
            "__sh_status = 1;",
            "let s = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(far[0], LineAction::Keep);
        assert_eq!(far[2], LineAction::Keep);
    }

    #[test]
    fn a_store_sharing_its_line_with_a_read_still_kills_the_pending_one() {
        // `{ store(0); v = load(); break }` overwrites before the read, so the
        // earlier store cannot be the value the read sees
        let p = plan(&[
            "__SH_RC.store(0, Ordering::Relaxed);",
            "{ __SH_RC.store(1, Ordering::Relaxed); let v = __SH_RC.load(Ordering::Relaxed); break; }",
        ]);
        assert_eq!(p[0], LineAction::Drop);
        assert_eq!(p[1], LineAction::Keep);
    }

    // ---- dominated fusion from a shared line ----------------------------

    /// The derived-status header, as the renderer emits it: the write shares its
    /// line with the `let` whose result it encodes and the `if` that reads it.
    const HEADER: &str = "{ let __sh_buf = __sh_t(); __SH_RC.store(if __sh_buf { 0 } else { 1 }, Ordering::Relaxed); if __sh_buf {";

    #[test]
    fn a_shared_line_store_is_unwritten_and_its_value_repeated_at_its_reader() {
        let p = plan(&[
            HEADER,
            "    let x = __SH_RC.load(Ordering::Relaxed) == 0;",
            "}",
            "}",
        ]);
        // the line keeps its work (the write is removed, not the line)
        assert_eq!(p[0], LineAction::Unstore);
        assert_eq!(p[1], LineAction::Fuse("if __sh_buf { 0 } else { 1 }".to_string()));
    }

    #[test]
    fn a_sibling_let_in_a_later_block_does_not_veto_the_readers_before_it() {
        let p = plan(&[
            HEADER,
            "    let x = __SH_RC.load(Ordering::Relaxed);",
            "}",
            "{ let __sh_buf = __sh_u(); if __sh_buf {",
            "    print!(\"b\");",
            "}",
            "}",
        ]);
        assert_eq!(p[0], LineAction::Unstore);
        assert_eq!(p[1], LineAction::Fuse("if __sh_buf { 0 } else { 1 }".to_string()));
    }

    #[test]
    fn a_reader_inside_the_shadowing_block_keeps_the_store() {
        // that reader names the sibling's `__sh_buf`, so the value cannot be
        // repeated there, and the store cannot go while it reads the register
        let p = plan(&[
            HEADER,
            "    let x = __SH_RC.load(Ordering::Relaxed);",
            "}",
            "{ let __sh_buf = __sh_u(); if __sh_buf {",
            "    let w = __SH_RC.load(Ordering::Relaxed);",
            "}",
            "}",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[1], LineAction::Keep);
    }

    #[test]
    fn a_reader_outside_the_stores_own_binding_keeps_the_store() {
        // `__sh_buf` is bound inside the header's block: a reader after the
        // block closes cannot name it, so the value cannot move there
        let p = plan(&[
            HEADER,
            "    print!(\"a\");",
            "}",
            "}",
            "let v = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[4], LineAction::Keep);
    }

    #[test]
    fn a_tuple_pattern_binds_every_name_it_names() {
        // `let (__sh_ch, __sh_buf) = …` binds `__sh_buf` inside a block that
        // closes on the same line, so the reader after it names nothing — the
        // value cannot move there, and the store cannot go
        let p = plan(&[
            "__SHV_r.with(|v| *v.borrow_mut() = { let (__sh_ch, __sh_buf) = __sh_cap(); __SH_RC.store(if __sh_buf { 0 } else { 1 }, Ordering::Relaxed); __sh_ch });",
            "let y = __SH_RC.load(Ordering::Relaxed);",
        ]);
        assert_eq!(p[0], LineAction::Keep);
        assert_eq!(p[1], LineAction::Keep);
    }

    #[test]
    fn a_binding_is_only_recognised_at_a_name_boundary() {
        // a longer name that merely STARTS with the key is not a binding of it
        assert!(binds_name("let __sh_buf = __sh_u();", "__sh_buf"));
        assert!(binds_name("let mut __sh_buf = false;", "__sh_buf"));
        assert!(binds_name("for __sh_buf in xs {", "__sh_buf"));
        assert!(!binds_name("let __sh_buffered = 1;", "__sh_buf"));
        assert!(!binds_name("let __sh_bu = 1;", "__sh_buf"));
        assert!(!binds_name("print!(\"__sh_buf\");", "__sh_buf"));
    }

    #[test]
    fn literals_are_a_narrower_class_than_inert_values() {
        assert!(is_literal_value("0"));
        assert!(is_literal_value("(-1)"));
        assert!(is_literal_value("2 as i32"));
        assert!(!is_literal_value("__sh_status"));
        assert!(!is_literal_value("__sh_run(\"x\")"));
    }

    #[test]
    fn inert_values_are_literals_and_names_only() {
        assert!(is_inert("0"));
        assert!(is_inert("(0)"));
        assert!(is_inert("-1"));
        assert!(is_inert("1 as i32"));
        assert!(is_inert("__sh_status"));
        assert!(!is_inert("__sh_run(\"x\")"));
        assert!(!is_inert("{ let a = 1; a }"));
        assert!(!is_inert("\"0\".to_string()"));
        assert!(!is_inert("-"));
    }

    #[test]
    fn a_trailing_store_inside_a_loop_body_is_kept() {
        // the reader can be the NEXT iteration, i.e. earlier in the text
        let text = [
            "while go {",
            "__SH_RC.store(0, Ordering::Relaxed);",
            "print!(\"body\");",
        ];
        let sp = Spelling {
            solo_store: &|l| rust_like(l).0,
            shared_store: &|l| rust_shared(l),
            store_line: &|l| l.trim().contains("__SH_RC.store("),
            reads: &|l| rust_like(l).1,
            loads_on_line: &|l| l.matches("__SH_RC.load(").count(),
            edge: &|l| {
                let t = l.trim();
                let st = t.find("__SH_RC.store(");
                let rd = t.find("__SH_RC.load(");
                match (st, rd) {
                    (Some(a), Some(b)) => Some(a > b),
                    (None, Some(_)) => Some(true),
                    (Some(_), None) => {
                        let conditional = t.starts_with("if ")
                            || t.starts_with("else")
                            || t.starts_with("while ")
                            || t.starts_with("for ")
                            || t.starts_with("match ")
                            || t.starts_with("loop");
                        Some(!conditional)
                    }
                    (None, None) => None,
                }
            },
            barrier: &|l| rust_like(l).2,
            loop_body: &|i| i == 1,
            dup_safe: &|v| dup_safe_value(v),
        };
        let p = plan_stores(&text, &sp);
        assert_eq!(p[1], LineAction::Keep);
    }

    #[test]
    fn an_empty_plan_is_all_keep() {
        assert_eq!(plan(&[]), Vec::<LineAction>::new());
        assert_eq!(plan(&["print!(\"x\");"]), vec![LineAction::Keep]);
    }

    #[test]
    fn an_empty_program_and_a_blank_line_are_untouched() {
        let l = lines(&["", "print(\"x\")"]);
        assert_eq!(strip_dead_stores(true, &l).unwrap(), l);
    }
}
