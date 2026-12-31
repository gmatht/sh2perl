// REAL-CODE PROOF of `src/shir_passes/trap_exit.rs` — the shipped pass file
// is compiled with `#[path = ...]` and its real `parse_exit_handler` (plus the
// scan/split/step helpers it calls) carries `verus_spec` contracts.
//
// PROVED (for every handler body):
//   * `parse_exit_handler(body)` is `Some(steps)` exactly when the literal
//     parser accepts the body: `split_commands` balanced quotes, each trimmed
//     part tokenises with `split_words`, and every part is either `echo` with
//     no option-like/glob word after the head (joined with one space), or `rm`
//     with only `-r`/`-R`/`-f` flags, `--` ending options, and at least one
//     non-option literal/glob path.
//   * Refusals: unbalanced quotes (`split_commands` None), shell-active
//     characters/control characters in words (`split_words` None), unknown
//     heads, `echo` options/globs, `rm` bad flags/option-looking operands
//     reject; empty/whitespace bodies produce no steps and are refused.
//   * The contracts above are stated against the exact `spec_*` characters /
//     scanner tables in this file; there are no separate fidelity-pin proof
//     functions in this proof slice (the source unit tests exercise the same
//     accepted/refused cases on the normal Rust build).
//
// SOURCE EDITS (semantics-preserving):
//   * `split_commands`, `split_words`, `scan_squote`, `scan_dquote`,
//     `scan_word`, `scan_flags`, `rm_fuel`, `parse_parts_fuel` are rewritten
//     as fuel-recursive scans with the same branches/order; the public
//     `parse_exit_handler` wrapper and all results are unchanged.
//   * std primitives `char::is_whitespace`, `char::is_control`, `str::trim`,
//     `str::starts_with('-')` and `join(" ")` are wrapped with contracts.
//
// TRUSTED BOUNDARY (not proved here):
//   * the std wrappers above (`is_ws`, `is_ctl`, `trimmed`, `starts_dash`,
//     `is_double_dash`, `is_echo`, `is_rm`, `join_echo_words`): their
//     interpreter/standard library behaviour is assumed via the `spec_is_ws`,
//     `spec_is_ctl`, `spec_trim`, `spec_starts_dash`, `spec_join_echo` specs
//     and the `--` / `echo` / `rm` string equalities (the source tests tie
//     the std behaviour to the same rules); `is_dash_option` is proved from
//     its chars loop;
//   * vstd specs for String/str/Vec/char primitives and `matches!` desugaring.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/trap_exit_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

verus! {

// ---- character tables ----------------------------------------------------

pub open spec fn spec_is_ws(c: char) -> bool {
    c == '\t' || c == '\n' || c == '\u{0b}' || c == '\u{0c}' || c == '\r'
        || c == ' ' || c == '\u{85}' || c == '\u{a0}' || c == '\u{1680}'
        || ('\u{2000}' <= c && c <= '\u{200a}')
        || c == '\u{2028}' || c == '\u{2029}' || c == '\u{202f}'
        || c == '\u{205f}' || c == '\u{3000}'
}

/// Unicode General Category Cc.
pub open spec fn spec_is_ctl(c: char) -> bool {
    ('\u{0000}' <= c && c <= '\u{001f}')
        || ('\u{007f}' <= c && c <= '\u{009f}')
}

pub open spec fn spec_forbidden_unquoted(c: char) -> bool {
    c == '$' || c == '`' || c == '\\' || c == '|' || c == '&' || c == '<'
        || c == '>' || c == '(' || c == ')' || c == '{' || c == '}' || c == ';'
        || c == '#' || c == '~'
}

pub open spec fn spec_starts_dash(s: Seq<char>) -> bool {
    s.len() > 0 && s[0] == '-'
}

pub open spec fn spec_is_dash_option(s: Seq<char>) -> bool {
    s.len() > 1 && s[0] == '-'
}

pub open spec fn spec_trim_start(s: Seq<char>) -> Seq<char>
    decreases s.len(),
{
    if s.len() > 0 && spec_is_ws(s[0]) {
        spec_trim_start(s.drop_first())
    } else {
        s
    }
}

pub open spec fn spec_trim_end(s: Seq<char>) -> Seq<char>
    decreases s.len(),
{
    if s.len() > 0 && spec_is_ws(s[s.len() - 1]) {
        spec_trim_end(s.subrange(0, s.len() - 1))
    } else {
        s
    }
}

pub open spec fn spec_trim(s: Seq<char>) -> Seq<char> {
    spec_trim_end(spec_trim_start(s))
}

// ---- views ---------------------------------------------------------------

pub open spec fn spec_views(v: Seq<String>) -> Seq<Seq<char>>
    decreases v.len(),
{
    if v.len() == 0 {
        Seq::empty()
    } else {
        seq![v[0]@].add(spec_views(v.drop_first()))
    }
}

pub open spec fn spec_word_pairs(v: Seq<real::Word>) -> Seq<(Seq<char>, bool)>
    decreases v.len(),
{
    if v.len() == 0 {
        Seq::empty()
    } else {
        seq![(v[0].text@, v[0].glob)].add(spec_word_pairs(v.drop_first()))
    }
}

pub open spec fn spec_paths(v: Seq<real::TrapPath>) -> Seq<(Seq<char>, bool)>
    decreases v.len(),
{
    if v.len() == 0 {
        Seq::empty()
    } else {
        seq![(v[0].text@, v[0].glob)].add(spec_paths(v.drop_first()))
    }
}

pub enum StepSpec {
    Echo(Seq<char>),
    Rm { recursive: bool, force: bool, paths: Seq<(Seq<char>, bool)> },
}

pub open spec fn spec_step_of(step: real::TrapStep) -> StepSpec {
    match step {
        real::TrapStep::Echo(s) => StepSpec::Echo(s@),
        real::TrapStep::Rm { recursive, force, paths } => StepSpec::Rm {
            recursive,
            force,
            paths: spec_paths(paths@),
        },
    }
}

pub open spec fn spec_steps(v: Seq<real::TrapStep>) -> Seq<StepSpec>
    decreases v.len(),
{
    if v.len() == 0 {
        Seq::empty()
    } else {
        seq![spec_step_of(v[0])].add(spec_steps(v.drop_first()))
    }
}

pub open spec fn spec_step_matches(step: real::TrapStep, spec: StepSpec) -> bool {
    match (step, spec) {
        (real::TrapStep::Echo(s), StepSpec::Echo(t)) => s@ == t,
        (real::TrapStep::Rm { recursive, force, paths },
         StepSpec::Rm { recursive: sr, force: sf, paths: sp }) => {
            recursive == sr && force == sf
                && spec_paths(paths@).len() == sp.len()
                && (forall|j: int| 0 <= j < sp.len()
                    ==> spec_paths(paths@)[j] == sp[j])
        }
        _ => false,
    }
}

pub open spec fn spec_steps_match(v: Seq<real::TrapStep>, s: Seq<StepSpec>) -> bool {
    v.len() == s.len()
        && (forall|j: int| 0 <= j < v.len() ==> spec_step_matches(v[j], s[j]))
}

pub open spec fn spec_opt_steps_match(r: Option<Vec<real::TrapStep>>, spec: Option<Seq<StepSpec>>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => spec_steps_match(v@, s),
        },
    }
}

pub open spec fn spec_opt_step_match(r: Option<real::TrapStep>, spec: Option<StepSpec>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => spec_step_matches(v, s),
        },
    }
}

pub open spec fn spec_opt_strings_match(r: Option<Vec<String>>, spec: Option<Seq<Seq<char>>>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => v@.len() == s.len()
                && (forall|j: int| 0 <= j < s.len() ==> v@[j]@ == s[j]),
        },
    }
}

pub open spec fn spec_opt_words_match(r: Option<Vec<real::Word>>, spec: Option<Seq<(Seq<char>, bool)>>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => v@.len() == s.len()
                && (forall|j: int| 0 <= j < s.len()
                    ==> v@[j].text@ == s[j].0 && v@[j].glob == s[j].1),
        },
    }
}

pub open spec fn spec_opt_text_pos_match(r: Option<(String, usize)>, spec: Option<(Seq<char>, int)>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => v.0@ == s.0 && v.1 as int == s.1,
        },
    }
}

pub open spec fn spec_opt_word_pos_match(r: Option<(real::Word, usize)>, spec: Option<(Seq<char>, bool, int)>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => v.0.text@ == s.0 && v.0.glob == s.1 && v.1 as int == s.2,
        },
    }
}

pub open spec fn spec_opt_flags_match(r: Option<(bool, bool)>, spec: Option<(bool, bool)>) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => v.0 == s.0 && v.1 == s.1,
        },
    }
}

pub open spec fn spec_opt_rm_match(
    r: Option<(bool, bool, Vec<real::TrapPath>)>,
    spec: Option<(bool, bool, Seq<(Seq<char>, bool)>)>,
) -> bool {
    match r {
        None => spec is None,
        Some(v) => match spec {
            None => false,
            Some(s) => v.0 == s.0 && v.1 == s.1
                && spec_paths(v.2@).len() == s.2.len()
                && (forall|j: int| 0 <= j < s.2.len()
                    ==> spec_paths(v.2@)[j] == s.2[j]),
        },
    }
}

// ---- split_commands ------------------------------------------------------

pub open spec fn spec_split_cmd_fuel(
    cs: Seq<char>,
    i: int,
    q: Option<char>,
    cur: Seq<char>,
    parts: Seq<Seq<char>>,
    fuel: nat,
) -> Option<Seq<Seq<char>>>
    decreases fuel,
{
    if fuel == 0 || i >= cs.len() {
        if q is Some {
            None
        } else {
            Some(parts.push(cur))
        }
    } else {
        let c = cs[i];
        match q {
            Some(qc) => {
                if c == qc {
                    spec_split_cmd_fuel(cs, i + 1, None, cur.push(c), parts, (fuel - 1) as nat)
                } else {
                    spec_split_cmd_fuel(cs, i + 1, q, cur.push(c), parts, (fuel - 1) as nat)
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    spec_split_cmd_fuel(cs, i + 1, Some(c), cur.push(c), parts, (fuel - 1) as nat)
                } else if c == ';' || c == '\n' {
                    spec_split_cmd_fuel(cs, i + 1, None, Seq::empty(), parts.push(cur), (fuel - 1) as nat)
                } else {
                    spec_split_cmd_fuel(cs, i + 1, None, cur.push(c), parts, (fuel - 1) as nat)
                }
            }
        }
    }
}

pub open spec fn spec_split_commands(s: Seq<char>) -> Option<Seq<Seq<char>>> {
    spec_split_cmd_fuel(s, 0, None, Seq::empty(), Seq::empty(), usize::MAX as nat)
}

// ---- split_words ---------------------------------------------------------

pub open spec fn spec_scan_squote_fuel(
    cs: Seq<char>,
    i: int,
    text: Seq<char>,
    fuel: nat,
) -> Option<(Seq<char>, int)>
    decreases fuel,
{
    if fuel == 0 || i >= cs.len() {
        None
    } else {
        let c = cs[i];
        if c == '\'' {
            Some((text, i + 1))
        } else if spec_is_ctl(c) {
            None
        } else {
            spec_scan_squote_fuel(cs, i + 1, text.push(c), (fuel - 1) as nat)
        }
    }
}

pub open spec fn spec_scan_dquote_fuel(
    cs: Seq<char>,
    i: int,
    text: Seq<char>,
    fuel: nat,
) -> Option<(Seq<char>, int)>
    decreases fuel,
{
    if fuel == 0 || i >= cs.len() {
        None
    } else {
        let c = cs[i];
        if c == '"' {
            Some((text, i + 1))
        } else if c == '$' || c == '`' || c == '\\' || spec_is_ctl(c) {
            None
        } else {
            spec_scan_dquote_fuel(cs, i + 1, text.push(c), (fuel - 1) as nat)
        }
    }
}

pub open spec fn spec_scan_word_fuel(
    cs: Seq<char>,
    i: int,
    text: Seq<char>,
    glob: bool,
    fuel: nat,
) -> Option<(Seq<char>, bool, int)>
    decreases fuel,
{
    if fuel == 0 {
        None
    } else if i >= cs.len() || spec_is_ws(cs[i]) {
        Some((text, glob, i))
    } else {
        let c = cs[i];
        if c == '\'' {
            match spec_scan_squote_fuel(cs, i + 1, text, (fuel - 1) as nat) {
                None => None,
                Some((text2, j)) => {
                    spec_scan_word_fuel(cs, j, text2, glob, (fuel - 1) as nat)
                }
            }
        } else if c == '"' {
            match spec_scan_dquote_fuel(cs, i + 1, text, (fuel - 1) as nat) {
                None => None,
                Some((text2, j)) => {
                    spec_scan_word_fuel(cs, j, text2, glob, (fuel - 1) as nat)
                }
            }
        } else if spec_forbidden_unquoted(c) || spec_is_ctl(c) {
            None
        } else {
            spec_scan_word_fuel(
                cs,
                i + 1,
                text.push(c),
                glob || c == '*' || c == '?' || c == '[',
                (fuel - 1) as nat,
            )
        }
    }
}

pub open spec fn spec_split_words_fuel(
    cs: Seq<char>,
    i: int,
    out: Seq<(Seq<char>, bool)>,
    fuel: nat,
) -> Option<Seq<(Seq<char>, bool)>>
    decreases fuel,
{
    if fuel == 0 {
        None
    } else if i >= cs.len() {
        Some(out)
    } else if spec_is_ws(cs[i]) {
        spec_split_words_fuel(cs, i + 1, out, (fuel - 1) as nat)
    } else {
        match spec_scan_word_fuel(cs, i, Seq::empty(), false, (fuel - 1) as nat) {
            None => None,
            Some((t, g, j)) => {
                spec_split_words_fuel(cs, j, out.push((t, g)), (fuel - 1) as nat)
            }
        }
    }
}

pub open spec fn spec_split_words(cs: Seq<char>) -> Option<Seq<(Seq<char>, bool)>> {
    spec_split_words_fuel(cs, 0, Seq::empty(), usize::MAX as nat)
}

// ---- flags and rm --------------------------------------------------------

pub open spec fn spec_scan_flags_fuel(
    cs: Seq<char>,
    i: int,
    recursive: bool,
    force: bool,
    fuel: nat,
) -> Option<(bool, bool)>
    decreases fuel,
{
    if fuel == 0 {
        None
    } else if i >= cs.len() {
        Some((recursive, force))
    } else if cs[i] == 'r' || cs[i] == 'R' {
        spec_scan_flags_fuel(cs, i + 1, true, force, (fuel - 1) as nat)
    } else if cs[i] == 'f' {
        spec_scan_flags_fuel(cs, i + 1, recursive, true, (fuel - 1) as nat)
    } else {
        None
    }
}

pub open spec fn spec_rm_fuel(
    ws: Seq<(Seq<char>, bool)>,
    idx: int,
    opts: bool,
    recursive: bool,
    force: bool,
    paths: Seq<(Seq<char>, bool)>,
    fuel: nat,
) -> Option<(bool, bool, Seq<(Seq<char>, bool)>)>
    decreases fuel,
{
    if fuel == 0 || idx >= ws.len() {
        if fuel == 0 && idx < ws.len() {
            None
        } else {
            Some((recursive, force, paths))
        }
    } else {
        let text = ws[idx].0;
        if opts && text == "--"@ {
            spec_rm_fuel(ws, idx + 1, false, recursive, force, paths, (fuel - 1) as nat)
        } else if opts && spec_is_dash_option(text) {
            match spec_scan_flags_fuel(text, 1, recursive, force, usize::MAX as nat) {
                None => None,
                Some((r, f)) => {
                    spec_rm_fuel(ws, idx + 1, true, r, f, paths, (fuel - 1) as nat)
                }
            }
        } else {
            if text.len() == 0 || spec_is_dash_option(text) {
                None
            } else {
                spec_rm_fuel(
                    ws, idx + 1, false, recursive, force,
                    paths.push((text, ws[idx].1)), (fuel - 1) as nat,
                )
            }
        }
    }
}

// ---- step builders -------------------------------------------------------

pub open spec fn spec_join_echo_from(ws: Seq<(Seq<char>, bool)>, idx: int) -> Seq<char>
    decreases ws.len() - idx,
{
    if idx >= ws.len() {
        Seq::empty()
    } else if idx == 1 {
        ws[1].0.add(spec_join_echo_from(ws, idx + 1))
    } else {
        seq![' '].add(ws[idx].0).add(spec_join_echo_from(ws, idx + 1))
    }
}

pub open spec fn spec_join_echo(ws: Seq<(Seq<char>, bool)>) -> Seq<char> {
    spec_join_echo_from(ws, 1)
}

pub open spec fn spec_echo_step(ws: Seq<(Seq<char>, bool)>) -> Option<StepSpec> {
    if exists|j: int| 1 <= j < ws.len()
        && (spec_starts_dash(ws[j].0) || ws[j].1)
    {
        None
    } else {
        Some(StepSpec::Echo(spec_join_echo(ws)))
    }
}

pub open spec fn spec_rm_step(ws: Seq<(Seq<char>, bool)>) -> Option<StepSpec> {
    match spec_rm_fuel(ws, 1, true, false, false, Seq::empty(), usize::MAX as nat) {
        None => None,
        Some((r, f, paths)) => {
            if paths.len() == 0 {
                None
            } else {
                Some(StepSpec::Rm { recursive: r, force: f, paths })
            }
        }
    }
}

// ---- whole handler -------------------------------------------------------

pub open spec fn spec_parse_parts_fuel(
    parts: Seq<Seq<char>>,
    idx: int,
    steps: Seq<StepSpec>,
    fuel: nat,
) -> Option<Seq<StepSpec>>
    decreases fuel,
{
    if fuel == 0 || idx >= parts.len() {
        if fuel == 0 && idx < parts.len() {
            None
        } else if steps.len() == 0 {
            None
        } else {
            Some(steps)
        }
    } else {
        let part = spec_trim(parts[idx]);
        if part.len() == 0 {
            spec_parse_parts_fuel(parts, idx + 1, steps, (fuel - 1) as nat)
        } else {
            match spec_split_words(part) {
                None => None,
                Some(ws) => {
                    if ws.len() == 0 {
                        spec_parse_parts_fuel(parts, idx + 1, steps, (fuel - 1) as nat)
                    } else if ws[0].0 == "echo"@ {
                        match spec_echo_step(ws) {
                            None => None,
                            Some(st) => {
                                spec_parse_parts_fuel(parts, idx + 1, steps.push(st), (fuel - 1) as nat)
                            }
                        }
                    } else if ws[0].0 == "rm"@ {
                        match spec_rm_step(ws) {
                            None => None,
                            Some(st) => {
                                spec_parse_parts_fuel(parts, idx + 1, steps.push(st), (fuel - 1) as nat)
                            }
                        }
                    } else {
                        None
                    }
                }
            }
        }
    }
}

pub open spec fn spec_parse_handler(s: Seq<char>) -> Option<Seq<StepSpec>> {
    match spec_split_commands(s) {
        None => None,
        Some(parts) => spec_parse_parts_fuel(parts, 0, Seq::empty(), usize::MAX as nat),
    }
}

// ---- proof helpers -------------------------------------------------------

proof fn lemma_views_len(v: Seq<String>)
    ensures spec_views(v).len() == v.len(),
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        lemma_views_len(v.drop_first());
        assert(spec_views(v) == seq![v[0]@].add(spec_views(v.drop_first())));
    }
}

proof fn lemma_views_self(v: Seq<String>)
    ensures
        v.len() == spec_views(v).len(),
        forall|j: int| 0 <= j < v.len() ==> v[j]@ == spec_views(v)[j],
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        lemma_views_self(v.drop_first());
        assert(spec_views(v) == seq![v[0]@].add(spec_views(v.drop_first())));
        assert forall|j: int| 0 <= j < v.len() implies v[j]@ == spec_views(v)[j] by {
            if j == 0 {
            } else {
                assert(v.drop_first()[j - 1] == v[j]);
                assert(spec_views(v.drop_first())[j - 1] == spec_views(v)[j]);
            }
        };
    }
}

proof fn lemma_views_push(v: Seq<String>, x: String)
    ensures spec_views(v.push(x)) =~= spec_views(v).push(x@),
    decreases v.len(),
{
    reveal_with_fuel(spec_views, 3);
    if v.len() == 0 {
        assert(v.push(x) =~= seq![x]);
        assert(v.push(x).len() == 1);
        assert(spec_views(v.push(x)) =~= seq![x@]);
        assert(spec_views(v).push(x@) =~= seq![x@]);
    } else {
        assert(v.push(x).len() == v.len() + 1);
        assert(v.push(x)[0] == v[0]);
        assert(v.push(x).drop_first() =~= v.drop_first().push(x));
        lemma_views_push(v.drop_first(), x);
        assert(spec_views(v.push(x))
            =~= seq![v[0]@].add(spec_views(v.drop_first().push(x))));
        assert(spec_views(v).push(x@)
            =~= seq![v[0]@].add(spec_views(v.drop_first()).push(x@)));
    }
    assert(spec_views(v.push(x)) =~= spec_views(v).push(x@));
}

proof fn lemma_word_pairs_push(v: Seq<real::Word>, x: real::Word)
    ensures spec_word_pairs(v.push(x)) =~= spec_word_pairs(v).push((x.text@, x.glob)),
    decreases v.len(),
{
    reveal_with_fuel(spec_word_pairs, 3);
    if v.len() == 0 {
        assert(v.push(x) =~= seq![x]);
        assert(v.push(x).len() == 1);
        assert(spec_word_pairs(v.push(x)) =~= seq![(x.text@, x.glob)]);
        assert(spec_word_pairs(v).push((x.text@, x.glob)) =~= seq![(x.text@, x.glob)]);
    } else {
        assert(v.push(x).len() == v.len() + 1);
        assert(v.push(x)[0] == v[0]);
        assert(v.push(x).drop_first() =~= v.drop_first().push(x));
        lemma_word_pairs_push(v.drop_first(), x);
        assert(spec_word_pairs(v.push(x))
            =~= seq![(v[0].text@, v[0].glob)].add(spec_word_pairs(v.drop_first().push(x))));
        assert(spec_word_pairs(v).push((x.text@, x.glob))
            =~= seq![(v[0].text@, v[0].glob)].add(spec_word_pairs(v.drop_first()).push((x.text@, x.glob))));
    }
    assert(spec_word_pairs(v.push(x)) =~= spec_word_pairs(v).push((x.text@, x.glob)));
}

proof fn lemma_paths_push(v: Seq<real::TrapPath>, x: real::TrapPath)
    ensures spec_paths(v.push(x)) =~= spec_paths(v).push((x.text@, x.glob)),
    decreases v.len(),
{
    reveal_with_fuel(spec_paths, 3);
    if v.len() == 0 {
        assert(v.push(x) =~= seq![x]);
        assert(v.push(x).len() == 1);
        assert(spec_paths(v.push(x)) =~= seq![(x.text@, x.glob)]);
        assert(spec_paths(v).push((x.text@, x.glob)) =~= seq![(x.text@, x.glob)]);
    } else {
        assert(v.push(x).len() == v.len() + 1);
        assert(v.push(x)[0] == v[0]);
        assert(v.push(x).drop_first() =~= v.drop_first().push(x));
        lemma_paths_push(v.drop_first(), x);
        assert(spec_paths(v.push(x))
            =~= seq![(v[0].text@, v[0].glob)].add(spec_paths(v.drop_first().push(x))));
        assert(spec_paths(v).push((x.text@, x.glob))
            =~= seq![(v[0].text@, v[0].glob)].add(spec_paths(v.drop_first()).push((x.text@, x.glob))));
    }
    assert(spec_paths(v.push(x)) =~= spec_paths(v).push((x.text@, x.glob)));
}

proof fn lemma_views_match(v: Seq<String>, s: Seq<Seq<char>>)
    requires
        v.len() == s.len(),
        forall|j: int| 0 <= j < s.len() ==> v[j]@ == s[j],
    ensures spec_views(v) =~= s,
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        assert(v[0]@ == s[0]);
        lemma_views_match(v.drop_first(), s.drop_first());
        assert(spec_views(v) == seq![v[0]@].add(spec_views(v.drop_first())));
        assert(s =~= seq![s[0]].add(s.drop_first()));
    }
}

proof fn lemma_words_self(v: Seq<real::Word>)
    ensures
        v.len() == spec_word_pairs(v).len(),
        forall|j: int| 0 <= j < v.len()
            ==> v[j].text@ == spec_word_pairs(v)[j].0
                && v[j].glob == spec_word_pairs(v)[j].1,
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        lemma_words_self(v.drop_first());
        assert(spec_word_pairs(v) == seq![(v[0].text@, v[0].glob)].add(spec_word_pairs(v.drop_first())));
        assert forall|j: int| 0 <= j < v.len()
            implies v[j].text@ == spec_word_pairs(v)[j].0
                && v[j].glob == spec_word_pairs(v)[j].1 by {
            if j == 0 {
            } else {
                assert(v.drop_first()[j - 1] == v[j]);
                assert(spec_word_pairs(v.drop_first())[j - 1] == spec_word_pairs(v)[j]);
            }
        };
    }
}

proof fn lemma_paths_self(v: Seq<real::TrapPath>)
    ensures
        v.len() == spec_paths(v).len(),
        forall|j: int| 0 <= j < v.len()
            ==> v[j].text@ == spec_paths(v)[j].0
                && v[j].glob == spec_paths(v)[j].1,
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        lemma_paths_self(v.drop_first());
        assert(spec_paths(v) == seq![(v[0].text@, v[0].glob)].add(spec_paths(v.drop_first())));
        assert forall|j: int| 0 <= j < v.len()
            implies v[j].text@ == spec_paths(v)[j].0
                && v[j].glob == spec_paths(v)[j].1 by {
            if j == 0 {
            } else {
                assert(v.drop_first()[j - 1] == v[j]);
                assert(spec_paths(v.drop_first())[j - 1] == spec_paths(v)[j]);
            }
        };
    }
}

proof fn lemma_steps_self(v: Seq<real::TrapStep>)
    ensures spec_steps_match(v, spec_steps(v)),
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        lemma_steps_self(v.drop_first());
        assert(spec_steps(v) == seq![spec_step_of(v[0])].add(spec_steps(v.drop_first())));
        assert(spec_step_matches(v[0], spec_step_of(v[0])));
        assert forall|j: int| 0 <= j < v.len()
            implies spec_step_matches(v[j], spec_steps(v)[j]) by {
            if j == 0 {
            } else {
                assert(v.drop_first()[j - 1] == v[j]);
                assert(spec_steps(v.drop_first())[j - 1] == spec_steps(v)[j]);
            }
        };
    }
}

proof fn lemma_step_of_matches(step: real::TrapStep, spec: StepSpec)
    requires spec_step_matches(step, spec)
    ensures spec_step_of(step) == spec
{
    match step {
        real::TrapStep::Echo(s) => {
            match spec {
                StepSpec::Echo(t) => { assert(s@ == t); }
                _ => {}
            }
        }
        real::TrapStep::Rm { recursive, force, paths } => {
            match spec {
                StepSpec::Rm { recursive: sr, force: sf, paths: sp } => {
                    assert(spec_paths(paths@) =~= sp);
                }
                _ => {}
            }
        }
    }
}

proof fn lemma_spec_steps_push(v: Seq<real::TrapStep>, x: real::TrapStep)
    ensures
        spec_steps(v.push(x)) =~= spec_steps(v).push(spec_step_of(x)),
    decreases v.len(),
{
    reveal_with_fuel(spec_steps, 3);
    if v.len() == 0 {
        assert(v.push(x) =~= seq![x]);
        assert(v.push(x).len() == 1);
        assert(spec_steps(v.push(x)) =~= seq![spec_step_of(x)]);
        assert(spec_steps(v).push(spec_step_of(x)) =~= seq![spec_step_of(x)]);
    } else {
        assert(v.push(x).len() == v.len() + 1);
        assert(v.push(x)[0] == v[0]);
        assert(v.push(x).drop_first() =~= v.drop_first().push(x));
        lemma_spec_steps_push(v.drop_first(), x);
        assert(spec_steps(v.push(x))
            =~= seq![spec_step_of(v[0])].add(spec_steps(v.drop_first().push(x))));
        assert(spec_steps(v).push(spec_step_of(x))
            =~= seq![spec_step_of(v[0])].add(spec_steps(v.drop_first()).push(spec_step_of(x))));
    }
    assert(spec_steps(v.push(x)) =~= spec_steps(v).push(spec_step_of(x)));
}

proof fn lemma_words_pairs_ext(v: Seq<real::Word>, s: Seq<(Seq<char>, bool)>)
    requires
        v.len() == s.len(),
        forall|j: int| 0 <= j < s.len() ==> v[j].text@ == s[j].0 && v[j].glob == s[j].1,
    ensures
        spec_word_pairs(v) =~= s,
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        assert(v[0].text@ == s[0].0 && v[0].glob == s[0].1);
        lemma_words_pairs_ext(v.drop_first(), s.drop_first());
        assert(spec_word_pairs(v) == seq![(v[0].text@, v[0].glob)].add(spec_word_pairs(v.drop_first())));
        assert(s =~= seq![s[0]].add(s.drop_first()));
    }
}

proof fn lemma_paths_ext(v: Seq<real::TrapPath>, s: Seq<(Seq<char>, bool)>)
    requires
        v.len() == s.len(),
        forall|j: int| 0 <= j < s.len() ==> v[j].text@ == s[j].0 && v[j].glob == s[j].1,
    ensures
        spec_paths(v) =~= s,
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        assert(v[0].text@ == s[0].0 && v[0].glob == s[0].1);
        lemma_paths_ext(v.drop_first(), s.drop_first());
        assert(spec_paths(v) == seq![(v[0].text@, v[0].glob)].add(spec_paths(v.drop_first())));
        assert(s =~= seq![s[0]].add(s.drop_first()));
    }
}

proof fn lemma_steps_ext(v: Seq<real::TrapStep>, s: Seq<StepSpec>)
    requires spec_steps_match(v, s)
    ensures spec_steps(v) =~= s
    decreases v.len(),
{
    if v.len() == 0 {
    } else {
        assert(spec_step_matches(v[0], s[0]));
        lemma_step_of_matches(v[0], s[0]);
        lemma_steps_ext(v.drop_first(), s.drop_first());
        assert(spec_steps(v) == seq![spec_step_of(v[0])].add(spec_steps(v.drop_first())));
        assert(s =~= seq![s[0]].add(s.drop_first()));
        assert(spec_step_of(v[0]) == s[0]);
    }
}

#[path = "../../src/shir_passes/trap_exit.rs"]
mod real;

} // verus!

fn main() {}
