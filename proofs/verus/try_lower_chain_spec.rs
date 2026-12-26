// PROOF OF THE REAL `try_lower_chain` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_chain` folds a pipeline of any length left-to-right:
//
//   * fewer than 2 stages refuses;
//   * exactly 2 stages delegates to `try_lower_pipeline_bodies`;
//   * for 3+ stages, stage 1 must yield a text source, every later stage
//     body must parse as one `exec`/`builtin` command with the
//     `[Str(name), Array(args)]` shape, every intermediate command must
//     satisfy `stage_keeps_text` (tr, sed, sort, uniq, head, tail, cut,
//     xargs — not wc/grep/cat), every stage's `lower_text_cmd` must
//     succeed, and only the LAST stage gets `stmt_level` (intermediates
//     get false).  The final stage may be any command.
//
// The line-structured flag of a stage is:
//
//   sort | uniq | (sed && sed_is_line_structured(args))
//
// `sed_is_line_structured` returns false for `-n`, `--quiet`, `--silent`,
// or for any `s/...` word whose part after the last `/` contains `p`;
// non-string arguments are ignored and otherwise the answer is true.
//
// Literal propagation: each stage's source `is_literal` is
// `line_structured || previous is_literal`; after an intermediate stage the
// next source sets `is_literal: false`.  So for 3+ stages the last stage's
// source literal flag is exactly the last stage's own line-structured flag
// (proved below).
//
// NOT MODELLED: IR extraction (`extract_text_from_stage`, `Arrow` bodies),
// exact per-command `lower_text_cmd` semantics (each stage carries an
// abstract raw helper-acceptance bit; the `grep` stmt-level guard is
// modelled because it is the one guard that depends on `stmt_level`), the
// node construction, and the two-stage body decision (an `Option` input).

use vstd::prelude::*;

verus! {

// (parsed, command name, args, raw helper accepts)
pub type Stage = (bool, Seq<char>, Seq<Option<Seq<char>>>, bool);

// (final command name, final args, stmt_level passed, final source literal)
pub type ChainCfg = (Seq<char>, Seq<Option<Seq<char>>>, bool, bool);

// ── stage predicates ─────────────────────────────────────────────────

/// The source's `stage_keeps_text` allowlist.
pub open spec fn stage_keeps_text_cmd(cmd: Seq<char>) -> bool {
    cmd == seq!['t', 'r']
        || cmd == seq!['s', 'e', 'd']
        || cmd == seq!['s', 'o', 'r', 't']
        || cmd == seq!['u', 'n', 'i', 'q']
        || cmd == seq!['h', 'e', 'a', 'd']
        || cmd == seq!['t', 'a', 'i', 'l']
        || cmd == seq!['c', 'u', 't']
        || cmd == seq!['x', 'a', 'r', 'g', 's']
}

/// `s.starts_with("s/")`.
pub open spec fn starts_s_slash(s: Seq<char>) -> bool {
    if s.len() >= 2 {
        s[0] == 's' && s[1] == '/'
    } else {
        false
    }
}

/// Index of the last `/` in `s`, or -1 when there is none.
pub open spec fn last_slash_scan(s: Seq<char>, i: int, last: int) -> int
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        last
    } else if s[i] == '/' {
        last_slash_scan(s, i + 1, i)
    } else {
        last_slash_scan(s, i + 1, last)
    }
}

/// Does `s` contain a `p` at or after index `i`?
pub open spec fn has_p_from(s: Seq<char>, i: int) -> bool
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        false
    } else if s[i] == 'p' {
        true
    } else {
        has_p_from(s, i + 1)
    }
}

/// `s.rsplit('/').next().unwrap_or("").chars().any(|c| c == 'p')`.
pub open spec fn sed_flags_have_p(s: Seq<char>) -> bool {
    let idx = last_slash_scan(s, 0, -1);
    if idx < 0 {
        has_p_from(s, 0)
    } else {
        has_p_from(s, idx + 1)
    }
}

/// The source's `for a in args` scan in `sed_is_line_structured` over
/// literal-argument options (non-string arguments are ignored).
pub open spec fn sed_is_line_structured_args(args: Seq<Option<Seq<char>>>, i: int) -> bool
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        true
    } else {
        match args[i] {
            Some(s) => {
                if s == seq!['-', 'n']
                    || s == seq!['-', '-', 'q', 'u', 'i', 'e', 't']
                    || s == seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't']
                {
                    false
                } else if starts_s_slash(s) && sed_flags_have_p(s) {
                    false
                } else {
                    sed_is_line_structured_args(args, i + 1)
                }
            }
            None => sed_is_line_structured_args(args, i + 1),
        }
    }
}

/// sort/uniq are always line-structured; sed only when its args take the
/// per-line path; every other command is not line-structured.
pub open spec fn stage_line_structured(s: Stage) -> bool {
    s.1 == seq!['s', 'o', 'r', 't']
        || s.1 == seq!['u', 'n', 'i', 'q']
        || (s.1 == seq!['s', 'e', 'd']
            && sed_is_line_structured_args(s.2, 0))
}

/// Every stage in `i..len` parsed as an `exec`/`builtin` call.
pub open spec fn all_stages_parsed(stages: Seq<Stage>, i: int) -> bool
    decreases (stages.len() - i) as nat,
{
    if i >= stages.len() {
        true
    } else {
        let s = stages[i];
        s.0 && all_stages_parsed(stages, i + 1)
    }
}

/// Every stage STRICTLY BEFORE the last one keeps a text value.
pub open spec fn intermediates_keep_text(stages: Seq<Stage>, i: int) -> bool
    decreases (stages.len() - i) as nat,
{
    if i + 1 >= stages.len() {
        true
    } else {
        let s = stages[i];
        stage_keeps_text_cmd(s.1) && intermediates_keep_text(stages, i + 1)
    }
}

/// The helper verdict: raw acceptance, except `grep` refuses at statement
/// level (the one `lower_text_cmd` guard that depends on `stmt_level`).
pub open spec fn helper_accepts_stage(cmd: Seq<char>, stmt: bool, raw: bool) -> bool {
    if cmd == seq!['g', 'r', 'e', 'p'] && stmt {
        false
    } else {
        raw
    }
}

/// Every stage's helper call succeeds.  Intermediates get `stmt = false`;
/// the last stage gets `stmt_level`.
pub open spec fn all_helpers_ok(stages: Seq<Stage>, stmt_level: bool, i: int) -> bool
    decreases (stages.len() - i) as nat,
{
    if i >= stages.len() {
        true
    } else {
        let s = stages[i];
        let stmt = if i + 1 == stages.len() { stmt_level } else { false };
        helper_accepts_stage(s.1, stmt, s.3) && all_helpers_ok(stages, stmt_level, i + 1)
    }
}

/// The source's literal-flag propagation from stage `i` (source literal
/// `cur`) to the last stage.  An intermediate resets the next source's
/// literal flag to false.
pub open spec fn chain_literal(stages: Seq<Stage>, i: int, cur: bool) -> bool
    decreases (stages.len() - i) as nat,
{
    if i >= stages.len() {
        cur
    } else {
        let lit = stage_line_structured(stages[i]) || cur;
        if i + 1 >= stages.len() {
            lit
        } else {
            chain_literal(stages, i + 1, false)
        }
    }
}

// ── the try_lower_chain decision ─────────────────────────────────────

pub open spec fn try_lower_chain_spec(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
) -> Option<ChainCfg> {
    if stages.len() < 2 {
        None
    } else if stages.len() == 2 {
        two_stage_result
    } else if !stage1_ok {
        None
    } else if !all_stages_parsed(stages, 1) {
        None
    } else if !intermediates_keep_text(stages, 1) {
        None
    } else if !all_helpers_ok(stages, stmt_level, 1) {
        None
    } else {
        let last = stages[stages.len() - 1];
        Some((last.1, last.2, stmt_level, chain_literal(stages, 1, src_literal)))
    }
}

// ── general laws ─────────────────────────────────────────────────────

pub proof fn short_chain_refuses(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() < 2,
    ensures
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_none(),
{
}

pub proof fn two_stage_delegates(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() == 2,
    ensures
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level)
            == two_stage_result,
{
}

pub proof fn accepted_implies_stage1_ok(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_some(),
    ensures
        stage1_ok,
{
}

pub proof fn accepted_implies_parsed(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_some(),
    ensures
        all_stages_parsed(stages, 1),
{
}

pub proof fn accepted_implies_intermediates_keep_text(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_some(),
    ensures
        intermediates_keep_text(stages, 1),
{
}

pub proof fn accepted_implies_helpers_ok(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_some(),
    ensures
        all_helpers_ok(stages, stmt_level, 1),
{
}

pub proof fn stage1_refuses(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        !stage1_ok,
    ensures
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_none(),
{
}

pub proof fn parse_refuses(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        !all_stages_parsed(stages, 1),
    ensures
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_none(),
{
}

pub proof fn non_text_intermediate_refuses(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        !intermediates_keep_text(stages, 1),
    ensures
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_none(),
{
}

pub proof fn helper_refuses(
    stages: Seq<Stage>,
    stage1_ok: bool,
    two_stage_result: Option<ChainCfg>,
    src_literal: bool,
    stmt_level: bool,
)
    requires
        stages.len() > 2,
        !all_helpers_ok(stages, stmt_level, 1),
    ensures
        try_lower_chain_spec(stages, stage1_ok, two_stage_result, src_literal, stmt_level).is_none(),
{
}

/// Once an intermediate stage runs, the following source literal flag is
/// false, so from stage index `i` the final literal flag is just the last
/// stage's line-structured flag.
pub proof fn chain_literal_false_from_any(stages: Seq<Stage>, i: int)
    requires
        1 <= i < stages.len(),
    ensures
        chain_literal(stages, i, false) == stage_line_structured(stages[stages.len() - 1]),
    decreases (stages.len() - i) as nat,
{
    if i + 1 >= stages.len() {
        assert(i == stages.len() - 1);
    } else {
        chain_literal_false_from_any(stages, i + 1);
    }
}

/// For any 3+ stage chain, the last stage's source literal flag is exactly
/// the last stage's line-structured flag (the incoming literal is cleared
/// by the first intermediate).
pub proof fn final_source_literal_law(stages: Seq<Stage>, src_literal: bool)
    requires
        stages.len() >= 3,
    ensures
        chain_literal(stages, 1, src_literal)
            == stage_line_structured(stages[stages.len() - 1]),
{
    chain_literal_false_from_any(stages, 2);
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub open spec fn mk_stage(
    parsed: bool,
    cmd: Seq<char>,
    args: Seq<Option<Seq<char>>>,
    raw_helper: bool,
) -> Stage {
    (parsed, cmd, args, raw_helper)
}

pub proof fn accepted_pins() {
    reveal_with_fuel(all_stages_parsed, 16);
    reveal_with_fuel(intermediates_keep_text, 16);
    reveal_with_fuel(all_helpers_ok, 16);
    reveal_with_fuel(chain_literal, 16);

    let echo = mk_stage(true, seq!['e', 'c', 'h', 'o'], Seq::empty(), true);
    let tr = mk_stage(true, seq!['t', 'r'], Seq::empty(), true);
    let sort = mk_stage(true, seq!['s', 'o', 'r', 't'], Seq::empty(), true);
    let head = mk_stage(true, seq!['h', 'e', 'a', 'd'], Seq::empty(), true);

    // Two stages delegate to the two-stage result (accepted and refused).
    assert(try_lower_chain_spec(
        seq![echo, head],
        true,
        Some((seq!['h', 'e', 'a', 'd'], Seq::empty(), false, true)),
        false,
        true,
    ) == Some((seq!['h', 'e', 'a', 'd'], Seq::empty(), false, true)));
    assert(try_lower_chain_spec(
        seq![echo, head],
        true,
        None,
        false,
        true,
    ).is_none());

    // Three stages: echo | tr | sort.  The intermediate `tr` keeps text;
    // the last `sort` is line-structured, so the final source literal is
    // true and `stmt_level` reaches the last stage.
    assert(try_lower_chain_spec(
        seq![echo, tr, sort],
        true,
        None,
        false,
        true,
    ) == Some((seq!['s', 'o', 'r', 't'], Seq::empty(), true, true)));

    // Three stages: echo | sort | head.  The intermediate `sort` resets the
    // literal flag; the last `head` is not line-structured, so the final
    // source literal is false even when stage 1's source literal was true.
    assert(try_lower_chain_spec(
        seq![echo, sort, head],
        true,
        None,
        true,
        true,
    ) == Some((seq!['h', 'e', 'a', 'd'], Seq::empty(), true, false)));

    // `stmt_level` is forwarded to the last stage only.  With a non-grep
    // last stage it changes only the recorded flag, not acceptance.
    assert(try_lower_chain_spec(
        seq![echo, sort, head],
        true,
        None,
        true,
        false,
    ) == Some((seq!['h', 'e', 'a', 'd'], Seq::empty(), false, false)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(all_stages_parsed, 16);
    reveal_with_fuel(intermediates_keep_text, 16);
    reveal_with_fuel(all_helpers_ok, 16);
    reveal_with_fuel(chain_literal, 16);

    let echo = mk_stage(true, seq!['e', 'c', 'h', 'o'], Seq::empty(), true);
    let tr = mk_stage(true, seq!['t', 'r'], Seq::empty(), true);
    let sort = mk_stage(true, seq!['s', 'o', 'r', 't'], Seq::empty(), true);
    let head = mk_stage(true, seq!['h', 'e', 'a', 'd'], Seq::empty(), true);
    let grep = mk_stage(true, seq!['g', 'r', 'e', 'p'], Seq::empty(), true);

    // Fewer than two stages refuses.
    assert(try_lower_chain_spec(seq![], true, None, false, false).is_none());
    assert(try_lower_chain_spec(seq![echo], true, Some((seq!['h', 'e', 'a', 'd'], Seq::empty(), false, false)), false, false).is_none());

    // Stage 1 must yield text.
    assert(try_lower_chain_spec(seq![echo, tr, head], false, None, false, false).is_none());

    // A stage whose body is not a single exec/builtin command refuses
    // (middle or last).
    let bad_mid = mk_stage(false, seq!['t', 'r'], Seq::empty(), true);
    let bad_last = mk_stage(false, seq!['h', 'e', 'a', 'd'], Seq::empty(), true);
    assert(try_lower_chain_spec(seq![echo, bad_mid, head], true, None, false, false).is_none());
    assert(try_lower_chain_spec(seq![echo, tr, bad_last], true, None, false, false).is_none());

    // Intermediate commands that do not keep text refuse: wc, grep, cat.
    let wc = mk_stage(true, seq!['w', 'c'], Seq::empty(), true);
    let cat = mk_stage(true, seq!['c', 'a', 't'], Seq::empty(), true);
    assert(try_lower_chain_spec(seq![echo, wc, head], true, None, false, false).is_none());
    assert(try_lower_chain_spec(seq![echo, grep, head], true, None, false, false).is_none());
    assert(try_lower_chain_spec(seq![echo, cat, head], true, None, false, false).is_none());

    // An extra stage after a non-text command refuses too.
    let echo2 = mk_stage(true, seq!['e', 'c', 'h', 'o'], Seq::empty(), true);
    assert(try_lower_chain_spec(seq![echo, tr, wc, head], true, None, false, false).is_none());
    assert(try_lower_chain_spec(seq![echo, cat, tr, head], true, None, false, false).is_none());
    let _ = echo2;

    // A helper refusal at an intermediate or last stage refuses.
    let bad_helper_mid = mk_stage(true, seq!['t', 'r'], Seq::empty(), false);
    let bad_helper_last = mk_stage(true, seq!['h', 'e', 'a', 'd'], Seq::empty(), false);
    assert(try_lower_chain_spec(seq![echo, bad_helper_mid, head], true, None, false, false).is_none());
    assert(try_lower_chain_spec(seq![echo, tr, bad_helper_last], true, None, false, false).is_none());

    // The last command may be grep, but only below statement level: at
    // stmt_level=true the grep guard refuses even with raw helper true.
    assert(try_lower_chain_spec(seq![echo, sort, grep], true, None, false, true).is_none());
    assert(try_lower_chain_spec(seq![echo, sort, grep], true, None, false, false).is_some());

    // `parse_field_spec` is unrelated; this just keeps `sort` used.
    assert(try_lower_chain_spec(seq![echo, tr, sort], true, None, false, false).is_some());
}

// ── pins: line-structured flag (sed scan) ─────────────────────────────

pub proof fn structured_pins() {
    reveal_with_fuel(sed_is_line_structured_args, 16);
    reveal_with_fuel(last_slash_scan, 32);
    reveal_with_fuel(has_p_from, 32);

    let sort = mk_stage(true, seq!['s', 'o', 'r', 't'], Seq::empty(), true);
    let uniq = mk_stage(true, seq!['u', 'n', 'i', 'q'], Seq::empty(), true);
    let tr = mk_stage(true, seq!['t', 'r'], Seq::empty(), true);
    assert(stage_line_structured(sort));
    assert(stage_line_structured(uniq));
    assert(!stage_line_structured(tr));

    // Plain sed s/// is per-line; -n/--quiet/--silent and p-flag scripts
    // are not.
    let sed_plain = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['s', '/', 'a', '/', 'b', '/'])],
        true,
    );
    assert(stage_line_structured(sed_plain));

    let sed_n = mk_stage(true, seq!['s', 'e', 'd'], seq![Some(seq!['-', 'n'])], true);
    let sed_quiet = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['-', '-', 'q', 'u', 'i', 'e', 't'])],
        true,
    );
    let sed_silent = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'])],
        true,
    );
    assert(!stage_line_structured(sed_n));
    assert(!stage_line_structured(sed_quiet));
    assert(!stage_line_structured(sed_silent));

    let sed_p = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['s', '/', 'a', '/', 'b', '/', 'p'])],
        true,
    );
    let sed_g = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['s', '/', 'a', '/', 'b', '/', 'g'])],
        true,
    );
    let sed_pg = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['s', '/', 'a', '/', 'b', '/', 'p', 'g'])],
        true,
    );
    // Quirk: only the part after the last `/` is checked, so `s/a/p/b`
    // has flags `b` and is accepted as line-structured.
    let sed_mid_p = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['s', '/', 'a', '/', 'p', '/', 'b'])],
        true,
    );
    assert(!stage_line_structured(sed_p));
    assert(stage_line_structured(sed_g));
    assert(!stage_line_structured(sed_pg));
    assert(stage_line_structured(sed_mid_p));

    // Non-string arguments are ignored by the scan; a `p` outside `s/` is
    // not a flag.
    let sed_none_then_n = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![None, Some(seq!['-', 'n'])],
        true,
    );
    let sed_none_then_ok = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![None, Some(seq!['s', '/', 'x', '/', 'y', '/'])],
        true,
    );
    let sed_word_p = mk_stage(
        true,
        seq!['s', 'e', 'd'],
        seq![Some(seq!['p'])],
        true,
    );
    assert(!stage_line_structured(sed_none_then_n));
    assert(stage_line_structured(sed_none_then_ok));
    assert(stage_line_structured(sed_word_p));
}

fn main() {}

} // verus!
