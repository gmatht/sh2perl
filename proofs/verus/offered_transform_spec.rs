// PROOF OF THE REAL `offered`, `first_unoffered`, AND `transform`
// GATE/RESTORE LOGIC — sh2perl/src/transforms/text_ops.rs
//
// `offered(tag)` decides whether a target may render an Ext node:
//   - an explicit `SH2_TRANSFORMS` list containing a comma-separated part
//     whose trimmed form is exactly "text-ops" accepts EVERY tag (the
//     historical emit-everything mode);
//   - otherwise an unset target (`None`) accepts every tag;
//   - otherwise a set target accepts `tag` exactly when its manifest
//     contains `tag`.
//
// `first_unoffered(stmt)` scans the Debug form of a statement for every
// `Ext(` occurrence, reads the following identifier characters
// (alphanumeric or '_'), skips empty names, and returns the FIRST name for
// which `offered(name)` is false; it returns None when no such name exists.
//
// `transform(stmts)` runs only when the gate is open:
//   gate = opt_in(SH2_TRANSFORMS) || target is "rs" or "rust".
// When the gate is closed, it returns false and leaves every statement
// unchanged. When the gate is open, it keeps a clone of each statement,
// lowers it, and restores the EXACT original when `first_unoffered` names a
// tag; otherwise the lowered statement stands. It returns `after > before`,
// where the thread-local sequence counter increases on every `next_seq()`
// call during lowering, so the return value is true exactly when at least
// one sequence number was consumed.
//
// MODELLED:
//   - `SH2_TRANSFORMS` as `Seq<char>`; opt-in splits on ',' and trims ASCII
//     whitespace (space, tab, LF, CR) only — Rust's Unicode whitespace set is
//     not modelled.
//   - `target()` as `Target::None` or `Target::Some { name, manifest }`,
//     where `manifest_contains` is an explicit sequence scan.
//   - `first_unoffered` over an ABSTRACT list of scanned tags: the Debug
//     string scan and identifier extraction are abstracted to the ordered
//     tag list `Seq<ScannedTag>`; the model proves the list-scan decision.
//   - `transform` per-statement result and tick count as an abstract
//     `StmtModel`; `out_i` gives the result statement (index-wise model of
//     the output list), and the sequence counter is an unbounded `nat`.
//     `arith_forms::transform`, `collect_array_names`, the `SH2C_DEBUG`
//     logging, the actual lowering, and the thread-local implementation are
//     not modelled. Counter overflow is not modelled.

use vstd::prelude::*;

verus! {

// ── `SH2_TRANSFORMS` opt-in ──────────────────────────────────────────

/// The exact text the source compares each trimmed part against.
pub open spec fn text_ops_lit() -> Seq<char> {
    seq!['t', 'e', 'x', 't', '-', 'o', 'p', 's']
}

/// The whitespace `trim()` strips in this model (ASCII subset).
pub open spec fn is_trim_ws(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\n' || c == '\r'
}

/// Index of the first non-whitespace character at or after `i`.
pub open spec fn skip_ws(s: Seq<char>, i: int) -> int
    decreases s.len() - i,
{
    if i >= 0 && i < s.len() && is_trim_ws(s[i]) {
        skip_ws(s, i + 1)
    } else {
        i
    }
}

/// End index after trimming trailing whitespace from the first `n` chars.
pub open spec fn drop_ws_right(s: Seq<char>, n: int) -> int
    decreases n,
{
    if n > 0 && n <= s.len() && is_trim_ws(s[n - 1]) {
        drop_ws_right(s, n - 1)
    } else {
        n
    }
}

/// `s.trim() == "text-ops"` unfolded over `Seq<char>`.
pub open spec fn trimmed_is_text_ops(s: Seq<char>) -> bool {
    let a = skip_ws(s, 0);
    let b = drop_ws_right(s, s.len() as int);
    if 0 <= a && a <= b && b <= s.len() {
        b - a == text_ops_lit().len()
            && s.subrange(a, b) == text_ops_lit()
    } else {
        false
    }
}

/// Position of the next comma at or after `i`, or `s.len()` if none.
pub open spec fn first_comma_from(s: Seq<char>, i: int) -> int
    decreases s.len() - i,
{
    if i < 0 {
        0
    } else if i >= s.len() {
        i
    } else if s[i] == ',' {
        i
    } else {
        first_comma_from(s, i + 1)
    }
}

/// Is the part `s[lo..hi)` exactly "text-ops" after trimming?
pub open spec fn part_ok(s: Seq<char>, lo: int, hi: int) -> bool {
    if 0 <= lo && lo <= hi && hi <= s.len() {
        trimmed_is_text_ops(s.subrange(lo, hi))
    } else {
        false
    }
}

/// Does any comma-separated part starting at `lo` trim to "text-ops"?
/// `fuel` bounds the number of comma parts scanned.
pub open spec fn any_part(s: Seq<char>, lo: int, fuel: nat) -> bool
    decreases fuel,
{
    if fuel == 0 || lo < 0 || lo > s.len() {
        false
    } else {
        let c = first_comma_from(s, lo);
        if c < s.len() {
            part_ok(s, lo, c) || any_part(s, c + 1, (fuel - 1) as nat)
        } else {
            part_ok(s, lo, s.len() as int)
        }
    }
}

/// `enabled.split(',').any(|s| s.trim() == "text-ops")`, with enough fuel
/// for every part (at most one part per character plus the empty list).
pub open spec fn opt_in(enabled: Seq<char>) -> bool {
    any_part(enabled, 0, (enabled.len() + 1) as nat)
}

// ── target and manifest offer ────────────────────────────────────────

/// A target's manifest is a list of offered Ext tags.
pub open spec fn contains_from(
    m: Seq<Seq<char>>,
    tag: Seq<char>,
    i: int,
) -> bool
    decreases m.len() - i,
{
    if i >= m.len() {
        false
    } else if m[i] == tag {
        true
    } else {
        contains_from(m, tag, i + 1)
    }
}

pub open spec fn manifest_contains(m: Seq<Seq<char>>, tag: Seq<char>) -> bool {
    contains_from(m, tag, 0)
}

pub enum Target {
    None,
    Some { name: Seq<char>, manifest: Seq<Seq<char>> },
}

/// `offered(tag)`: opt-in wins; then unset target accepts; then the
/// target's manifest decides.
pub open spec fn offered_spec(
    tag: Seq<char>,
    enabled: Seq<char>,
    target: Target,
) -> bool {
    if opt_in(enabled) {
        true
    } else {
        match target {
            Target::None => true,
            Target::Some { manifest, .. } => manifest_contains(manifest, tag),
        }
    }
}

pub proof fn opt_in_offers_everything(
    tag: Seq<char>,
    enabled: Seq<char>,
    target: Target,
)
    requires
        opt_in(enabled),
    ensures
        offered_spec(tag, enabled, target),
{
}

pub proof fn unset_target_offers_everything(
    tag: Seq<char>,
    enabled: Seq<char>,
)
    ensures
        offered_spec(tag, enabled, Target::None),
{
}

pub proof fn some_target_uses_manifest(
    tag: Seq<char>,
    enabled: Seq<char>,
    name: Seq<char>,
    manifest: Seq<Seq<char>>,
)
    requires
        !opt_in(enabled),
    ensures
        offered_spec(tag, enabled, Target::Some { name, manifest })
            == manifest_contains(manifest, tag),
{
}

/// Acceptance is exactly: opt-in, or unset target, or manifest membership.
pub proof fn offered_iff(
    tag: Seq<char>,
    enabled: Seq<char>,
    target: Target,
)
    ensures
        offered_spec(tag, enabled, target)
            <==> (opt_in(enabled) || match target {
                Target::None => true,
                Target::Some { manifest, .. } => manifest_contains(manifest, tag),
            }),
{
    match target {
        Target::None => {
            assert(offered_spec(tag, enabled, Target::None));
        }
        Target::Some { manifest, .. } => {
            if opt_in(enabled) {
                assert(offered_spec(tag, enabled, target));
            } else {
                assert(offered_spec(tag, enabled, target)
                    == manifest_contains(manifest, tag));
            }
        }
    }
}

pub proof fn manifest_head_contains(
    tag: Seq<char>,
    manifest: Seq<Seq<char>>,
)
    requires
        manifest.len() > 0,
        manifest[0] == tag,
    ensures
        manifest_contains(manifest, tag),
{
}

pub proof fn manifest_absent_from_empty(tag: Seq<char>)
    ensures
        !manifest_contains(Seq::<Seq<char>>::empty(), tag),
{
}

// ── `first_unoffered` over the abstract scanned tag list ─────────────

/// One `Ext(` occurrence extracted from the Debug string, with the
/// `offered(name)` verdict computed for its identifier.
pub struct ScannedTag {
    pub name: Seq<char>,
    pub is_offered: bool,
}

/// The scan from index `i`: skip empty names, return the first unoffered
/// name, otherwise continue; None at the end.
pub open spec fn scan_first(tags: Seq<ScannedTag>, i: int) -> Option<Seq<char>>
    decreases tags.len() - i,
{
    if i >= tags.len() {
        None
    } else if tags[i].name.len() == 0 {
        scan_first(tags, i + 1)
    } else if !tags[i].is_offered {
        Some(tags[i].name)
    } else {
        scan_first(tags, i + 1)
    }
}

pub open spec fn first_unoffered_scan(tags: Seq<ScannedTag>) -> Option<Seq<char>> {
    scan_first(tags, 0)
}

/// Every tag in `[lo, hi)` is either an empty name or offered.
pub open spec fn all_offered_range(
    tags: Seq<ScannedTag>,
    lo: int,
    hi: int,
) -> bool {
    forall|j: int| lo <= j < hi && j < tags.len()
        ==> tags[j].name.len() == 0 || tags[j].is_offered
}

/// Skipping an offered/empty prefix does not change the scan result.
pub proof fn scan_skips_offered_prefix(
    tags: Seq<ScannedTag>,
    lo: int,
    hi: int,
)
    requires
        0 <= lo <= hi <= tags.len(),
        all_offered_range(tags, lo, hi),
    ensures
        scan_first(tags, lo) == scan_first(tags, hi),
    decreases hi - lo,
{
    if lo == hi {
    } else {
        let t = tags[lo];
        assert(t.name.len() == 0 || t.is_offered);
        assert(all_offered_range(tags, lo + 1, hi)) by {
            assert forall|j: int|
                lo + 1 <= j < hi && j < tags.len()
                implies tags[j].name.len() == 0 || tags[j].is_offered by {
                assert(lo <= j);
            };
        };
        scan_skips_offered_prefix(tags, lo + 1, hi);
        if t.name.len() == 0 {
            assert(scan_first(tags, lo) == scan_first(tags, lo + 1));
        } else {
            assert(scan_first(tags, lo) == scan_first(tags, lo + 1));
        }
    }
}

/// First-index law: an unoffered non-empty tag at `i`, with every earlier
/// tag empty or offered, is exactly what the scan returns.
pub proof fn scan_finds_first_unoffered(
    tags: Seq<ScannedTag>,
    i: int,
)
    requires
        0 <= i < tags.len(),
        tags[i].name.len() > 0,
        !tags[i].is_offered,
        all_offered_range(tags, 0, i),
    ensures
        first_unoffered_scan(tags) == Some(tags[i].name),
{
    scan_skips_offered_prefix(tags, 0, i);
    assert(scan_first(tags, i) == Some(tags[i].name));
}

/// None iff every non-empty tag is offered, from any start index.
pub proof fn scan_none_at(
    tags: Seq<ScannedTag>,
    i: int,
)
    requires
        0 <= i <= tags.len(),
    ensures
        scan_first(tags, i).is_none()
            <==> all_offered_range(tags, i, tags.len() as int),
    decreases tags.len() - i,
{
    if i >= tags.len() {
        assert(all_offered_range(tags, i, tags.len() as int));
    } else {
        scan_none_at(tags, i + 1);
        let t = tags[i];
        if t.name.len() == 0 || t.is_offered {
            assert(scan_first(tags, i) == scan_first(tags, i + 1));
            assert(all_offered_range(tags, i, tags.len() as int)
                <==> all_offered_range(tags, i + 1, tags.len() as int)) by {
                if all_offered_range(tags, i, tags.len() as int) {
                    assert(all_offered_range(tags, i + 1, tags.len() as int));
                }
                if all_offered_range(tags, i + 1, tags.len() as int) {
                    assert(all_offered_range(tags, i, tags.len() as int)) by {
                        assert forall|j: int|
                            i <= j < tags.len() && j < tags.len()
                            implies tags[j].name.len() == 0 || tags[j].is_offered by {
                            if j == i {
                                assert(tags[j] == t);
                            } else {
                                assert(i + 1 <= j);
                            }
                        };
                    };
                }
            };
        } else {
            assert(scan_first(tags, i) == Some(t.name));
            assert(!all_offered_range(tags, i, tags.len() as int)) by {
                assert(0 <= i < tags.len());
                assert(!(tags[i].name.len() == 0 || tags[i].is_offered));
            };
        }
    }
}

pub proof fn scan_none_iff_all_offered(tags: Seq<ScannedTag>)
    ensures
        first_unoffered_scan(tags).is_none()
            <==> all_offered_range(tags, 0, tags.len() as int),
{
    scan_none_at(tags, 0);
}

/// An accepted scan result names a non-empty, unoffered tag in the list.
pub proof fn scan_some_is_unoffered(
    tags: Seq<ScannedTag>,
    i: int,
)
    requires
        0 <= i <= tags.len(),
    ensures
        scan_first(tags, i).is_some() ==> exists|j: int|
            0 <= j && i <= j < tags.len()
            && tags[j].name.len() > 0
            && !tags[j].is_offered,
    decreases tags.len() - i,
{
    if i >= tags.len() {
    } else if tags[i].name.len() == 0 {
        scan_some_is_unoffered(tags, i + 1);
        if scan_first(tags, i + 1).is_some() {
            let j = choose|j: int|
                0 <= j && i + 1 <= j < tags.len()
                && tags[j].name.len() > 0
                && !tags[j].is_offered;
            assert(0 <= j && i <= j);
        }
    } else if !tags[i].is_offered {
        assert(exists|j: int|
            0 <= j && i <= j < tags.len()
            && tags[j].name.len() > 0
            && !tags[j].is_offered) by {
            assert(0 <= i && i <= i < tags.len());
        };
    } else {
        scan_some_is_unoffered(tags, i + 1);
        if scan_first(tags, i + 1).is_some() {
            let j = choose|j: int|
                0 <= j && i + 1 <= j < tags.len()
                && tags[j].name.len() > 0
                && !tags[j].is_offered;
            assert(0 <= j && i <= j);
        }
    }
}

// ── `transform` gate, restore and return value ───────────────────────

pub open spec fn target_is_rust(target: Target) -> bool {
    match target {
        Target::None => false,
        Target::Some { name, .. } => {
            name == seq!['r', 's'] || name == seq!['r', 'u', 's', 't']
        }
    }
}

/// The gate of `transform`: explicit opt-in or the Rust target offer.
pub open spec fn transform_gate(enabled: Seq<char>, target: Target) -> bool {
    opt_in(enabled) || target_is_rust(target)
}

pub proof fn rs_target_opens_gate(enabled: Seq<char>, manifest: Seq<Seq<char>>)
    requires
        !opt_in(enabled),
    ensures
        transform_gate(enabled, Target::Some {
            name: seq!['r', 's'],
            manifest,
        }),
{
}

pub proof fn rust_target_opens_gate(enabled: Seq<char>, manifest: Seq<Seq<char>>)
    requires
        !opt_in(enabled),
    ensures
        transform_gate(enabled, Target::Some {
            name: seq!['r', 'u', 's', 't'],
            manifest,
        }),
{
}

pub proof fn other_target_stays_closed(
    enabled: Seq<char>,
    name: Seq<char>,
    manifest: Seq<Seq<char>>,
)
    requires
        !opt_in(enabled),
        name != seq!['r', 's'],
        name != seq!['r', 'u', 's', 't'],
    ensures
        !transform_gate(enabled, Target::Some { name, manifest }),
{
}

pub proof fn unset_target_stays_closed(enabled: Seq<char>)
    requires
        !opt_in(enabled),
    ensures
        !transform_gate(enabled, Target::None),
{
}

pub proof fn opt_in_opens_gate(enabled: Seq<char>, target: Target)
    requires
        opt_in(enabled),
    ensures
        transform_gate(enabled, target),
{
}

/// One statement as the transform loop sees it.
pub struct StmtModel {
    /// Identity of the statement before lowering (the `keep` clone).
    pub orig: int,
    /// Identity of the statement after `lower_stmt`.
    pub lowered: int,
    /// The `first_unoffered` result on the lowered statement.
    pub unoffered: Option<Seq<char>>,
    /// Number of `next_seq()` calls made during this statement's lowering.
    pub ticks: nat,
}

/// Result kept for one statement when the gate is open: restore the
/// original on an unoffered tag, else keep the lowered statement.
pub open spec fn out_of(m: StmtModel) -> int {
    match m.unoffered {
        Some(_) => m.orig,
        None => m.lowered,
    }
}

/// Index-wise result of the transform over `stmts` (the output list model).
pub open spec fn out_i(gate_open: bool, stmts: Seq<StmtModel>, i: int) -> int {
    if gate_open {
        out_of(stmts[i])
    } else {
        stmts[i].orig
    }
}

/// Sum of sequence-counter increments from index `i` to the end.
pub open spec fn ticks_from(stmts: Seq<StmtModel>, i: int) -> nat
    decreases stmts.len() - i,
{
    if i >= stmts.len() {
        0
    } else {
        stmts[i].ticks + ticks_from(stmts, i + 1)
    }
}

pub open spec fn total_ticks(stmts: Seq<StmtModel>) -> nat {
    ticks_from(stmts, 0)
}

/// `transform`'s return value: the gate is open and the counter increased.
pub open spec fn transform_ret(
    gate_open: bool,
    stmts: Seq<StmtModel>,
    before: nat,
) -> bool {
    gate_open && before + total_ticks(stmts) > before
}

/// Closed gate: returns false.
pub proof fn closed_gate_returns_false(stmts: Seq<StmtModel>, before: nat) {
    assert(transform_ret(false, stmts, before) == false);
}

/// Closed gate: every statement keeps its original identity.
pub proof fn closed_gate_keeps_original(
    stmts: Seq<StmtModel>,
    i: int,
)
    requires
        0 <= i < stmts.len(),
    ensures
        out_i(false, stmts, i) == stmts[i].orig,
{
}

/// Open gate: an unoffered rewrite restores the exact original.
pub proof fn unoffered_rewrite_restores(stmts: Seq<StmtModel>, i: int)
    requires
        0 <= i < stmts.len(),
        stmts[i].unoffered.is_some(),
    ensures
        out_i(true, stmts, i) == stmts[i].orig,
{
    match stmts[i].unoffered {
        Some(_) => {
            assert(out_of(stmts[i]) == stmts[i].orig);
        }
        None => {
            assert(false);
        }
    }
}

/// Open gate: an offered rewrite keeps the lowered statement.
pub proof fn offered_rewrite_is_kept(stmts: Seq<StmtModel>, i: int)
    requires
        0 <= i < stmts.len(),
        stmts[i].unoffered.is_none(),
    ensures
        out_i(true, stmts, i) == stmts[i].lowered,
{
    match stmts[i].unoffered {
        Some(_) => {
            assert(false);
        }
        None => {
            assert(out_of(stmts[i]) == stmts[i].lowered);
        }
    }
}

/// The restored statement is chosen exactly from `unoffered` and `lowered`.
pub proof fn restored_is_original_or_lowered(m: StmtModel)
    ensures
        match m.unoffered {
            Some(_) => out_of(m) == m.orig,
            None => out_of(m) == m.lowered,
        },
{
    match m.unoffered {
        Some(_) => {
            assert(out_of(m) == m.orig);
        }
        None => {
            assert(out_of(m) == m.lowered);
        }
    }
}

/// No ticks anywhere: the return value is false even with the gate open.
pub proof fn no_ticks_returns_false(stmts: Seq<StmtModel>, before: nat)
    requires
        total_ticks(stmts) == 0,
    ensures
        transform_ret(true, stmts, before) == false,
{
}

/// Any tick: the return value is true with the gate open.
pub proof fn any_tick_returns_true(stmts: Seq<StmtModel>, before: nat)
    requires
        total_ticks(stmts) > 0,
    ensures
        transform_ret(true, stmts, before) == true,
{
}

/// A positive tick at one index makes the total positive.
pub proof fn positive_tick_makes_total_positive(
    stmts: Seq<StmtModel>,
    i: int,
    j: int,
)
    requires
        0 <= i <= j < stmts.len(),
        stmts[j].ticks > 0,
    ensures
        ticks_from(stmts, i) > 0,
    decreases j - i,
{
    if i == j {
        assert(ticks_from(stmts, i) == stmts[i].ticks + ticks_from(stmts, i + 1));
    } else {
        positive_tick_makes_total_positive(stmts, i + 1, j);
        assert(ticks_from(stmts, i) == stmts[i].ticks + ticks_from(stmts, i + 1));
    }
}

// ── pins: opt_in ─────────────────────────────────────────────────────

pub proof fn opt_in_accepted_pins() {
    // exact "text-ops"
    assert(opt_in(seq!['t', 'e', 'x', 't', '-', 'o', 'p', 's'])) by (compute);
    // "text-ops,arith-forms"
    assert(opt_in(seq![
        't', 'e', 'x', 't', '-', 'o', 'p', 's',
        ',', 'a', 'r', 'i', 't', 'h', '-', 'f', 'o', 'r', 'm', 's',
    ])) by (compute);
    // " arith-forms , text-ops "
    assert(opt_in(seq![
        ' ', 'a', 'r', 'i', 't', 'h', '-', 'f', 'o', 'r', 'm', 's',
        ' ', ',', ' ', 't', 'e', 'x', 't', '-', 'o', 'p', 's', ' ',
    ])) by (compute);
}

pub proof fn opt_in_refused_pins() {
    // "text-ops2"
    assert(!opt_in(seq![
        't', 'e', 'x', 't', '-', 'o', 'p', 's', '2',
    ])) by (compute);
    // ""
    assert(!opt_in(Seq::<char>::empty())) by (compute);
    // "text-ops-x"
    assert(!opt_in(seq![
        't', 'e', 'x', 't', '-', 'o', 'p', 's', '-', 'x',
    ])) by (compute);
}

// ── pins: offered ────────────────────────────────────────────────────

pub proof fn offered_pins() {
    // Opt-in overrides an unlisted tag on a set target.
    assert(offered_spec(
        seq!['W', 'a', 'l', 'k', 'D', 'i', 'r'],
        seq!['t', 'e', 'x', 't', '-', 'o', 'p', 's'],
        Target::Some {
            name: seq!['z', 's', 'h'],
            manifest: seq![seq!['S', 't', 'r', 'L', 'e', 'n']],
        },
    )) by (compute);
    // With no opt-in, unset target offers everything.
    assert(offered_spec(
        seq!['W', 'a', 'l', 'k', 'D', 'i', 'r'],
        Seq::<char>::empty(),
        Target::None,
    )) by (compute);
    // With no opt-in, a set target offers listed tags only.
    assert(offered_spec(
        seq!['S', 't', 'r', 'L', 'e', 'n'],
        Seq::<char>::empty(),
        Target::Some {
            name: seq!['z', 's', 'h'],
            manifest: seq![seq!['S', 't', 'r', 'L', 'e', 'n']],
        },
    )) by (compute);
    assert(!offered_spec(
        seq!['W', 'a', 'l', 'k', 'D', 'i', 'r'],
        Seq::<char>::empty(),
        Target::Some {
            name: seq!['z', 's', 'h'],
            manifest: seq![seq!['S', 't', 'r', 'L', 'e', 'n']],
        },
    )) by (compute);
    // Empty manifest offers nothing without opt-in.
    assert(!offered_spec(
        seq!['S', 't', 'r', 'L', 'e', 'n'],
        Seq::<char>::empty(),
        Target::Some {
            name: seq!['z', 's', 'h'],
            manifest: Seq::<Seq<char>>::empty(),
        },
    )) by (compute);
}

// ── pins: first_unoffered scan ───────────────────────────────────────

pub proof fn first_unoffered_pins() {
    // Empty name is skipped; the first unoffered tag wins.
    assert(first_unoffered_scan(seq![
        ScannedTag { name: Seq::<char>::empty(), is_offered: false },
        ScannedTag { name: seq!['A', 'B'], is_offered: true },
        ScannedTag { name: seq!['S', 't', 'r', 'L', 'e', 'n'], is_offered: false },
        ScannedTag { name: seq!['C'], is_offered: false },
    ]) == Some(seq!['S', 't', 'r', 'L', 'e', 'n'])) by (compute);
    // All offered (or empty) -> None.
    assert(first_unoffered_scan(seq![
        ScannedTag { name: Seq::<char>::empty(), is_offered: false },
        ScannedTag { name: seq!['A', 'B'], is_offered: true },
        ScannedTag { name: seq!['S', 't', 'r', 'L', 'e', 'n'], is_offered: true },
    ]).is_none()) by (compute);
    // Empty list -> None.
    assert(first_unoffered_scan(Seq::<ScannedTag>::empty()).is_none()) by (compute);
    // First element unoffered -> immediate answer.
    assert(first_unoffered_scan(seq![
        ScannedTag { name: seq!['S', 't', 'r', 'L', 'e', 'n'], is_offered: false },
        ScannedTag { name: seq!['A', 'B'], is_offered: false },
    ]) == Some(seq!['S', 't', 'r', 'L', 'e', 'n'])) by (compute);
}

// ── pins: transform gate and restoration ─────────────────────────────

pub proof fn transform_gate_pins() {
    // Rust target opens the gate without opt-in; other targets do not.
    assert(transform_gate(
        Seq::<char>::empty(),
        Target::Some { name: seq!['r', 's'], manifest: Seq::<Seq<char>>::empty() },
    )) by (compute);
    assert(transform_gate(
        Seq::<char>::empty(),
        Target::Some { name: seq!['r', 'u', 's', 't'], manifest: Seq::<Seq<char>>::empty() },
    )) by (compute);
    assert(!transform_gate(
        Seq::<char>::empty(),
        Target::Some { name: seq!['p', 'y'], manifest: Seq::<Seq<char>>::empty() },
    )) by (compute);
    assert(!transform_gate(Seq::<char>::empty(), Target::None)) by (compute);
    // Explicit opt-in opens the gate for any target.
    assert(transform_gate(
        seq!['t', 'e', 'x', 't', '-', 'o', 'p', 's'],
        Target::Some { name: seq!['p', 'y'], manifest: Seq::<Seq<char>>::empty() },
    )) by (compute);
    assert(transform_gate(
        seq!['t', 'e', 'x', 't', '-', 'o', 'p', 's'],
        Target::None,
    )) by (compute);
}

pub proof fn transform_restore_pins() {
    // Refused rewrite restores the original; accepted keeps the lowered form.
    assert(out_of(StmtModel {
        orig: 7,
        lowered: 9,
        unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
        ticks: 1,
    }) == 7) by (compute);
    assert(out_of(StmtModel {
        orig: 7,
        lowered: 9,
        unoffered: None,
        ticks: 1,
    }) == 9) by (compute);
    assert(out_i(true, seq![
        StmtModel {
            orig: 7,
            lowered: 9,
            unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
            ticks: 1,
        },
        StmtModel { orig: 7, lowered: 9, unoffered: None, ticks: 1 },
    ], 0) == 7) by (compute);
    assert(out_i(true, seq![
        StmtModel {
            orig: 7,
            lowered: 9,
            unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
            ticks: 1,
        },
        StmtModel { orig: 7, lowered: 9, unoffered: None, ticks: 1 },
    ], 1) == 9) by (compute);
    // Closed gate leaves every original in place.
    assert(out_i(false, seq![
        StmtModel {
            orig: 7,
            lowered: 9,
            unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
            ticks: 1,
        },
        StmtModel { orig: 7, lowered: 9, unoffered: None, ticks: 1 },
    ], 0) == 7) by (compute);
    assert(out_i(false, seq![
        StmtModel {
            orig: 7,
            lowered: 9,
            unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
            ticks: 1,
        },
        StmtModel { orig: 7, lowered: 9, unoffered: None, ticks: 1 },
    ], 1) == 7) by (compute);
    // Any tick -> return true; no ticks -> return false.
    assert(transform_ret(true, seq![
        StmtModel {
            orig: 7,
            lowered: 9,
            unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
            ticks: 1,
        },
        StmtModel { orig: 7, lowered: 9, unoffered: None, ticks: 1 },
    ], 5)) by (compute);
    assert(!transform_ret(true, seq![
        StmtModel { orig: 7, lowered: 7, unoffered: None, ticks: 0 },
    ], 5)) by (compute);
    assert(!transform_ret(false, seq![
        StmtModel {
            orig: 7,
            lowered: 9,
            unoffered: Some(seq!['W', 'a', 'l', 'k', 'D', 'i', 'r']),
            ticks: 1,
        },
        StmtModel { orig: 7, lowered: 9, unoffered: None, ticks: 1 },
    ], 5)) by (compute);
}

fn main() {}
}
