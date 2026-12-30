// PROOF OF THE REAL `try_lower_find_wc` AND `walk_dir_count`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_find_wc` decides whether `find ARGS | wc -l` folds to the
// streaming directory walk `walk_dir_count(path, tf, md, nf)`.
//
// Requirements from the source:
//   - stage 1 must be exactly one `exec`/`builtin` call `find` with the
//     argument shape `[Str("find"), Array(a)]`,
//   - stage 2 must be exactly one `exec`/`builtin` call `wc -l` (one literal
//     argument `-l`, nothing else),
//   - `parse_find_args(a)` must accept (its decision is modelled as the input
//     `parsed: Option<FindParsed>`; its own proof is `parse_find_args_spec.rs`).
//
// The accepted result is `walk_dir_count(Str(path), tf, md.map(Int), nf)`.
// `walk_dir_count_spec` models its emitted block shape: a fresh counter is
// initialised to zero, a `WalkDir` node scans the source with the three
// filters and increments that counter for every entry, and the block ends by
// printing `getVar(counter)` with a newline.
//
// NOT MODELLED: the IR extraction beyond command shape, literal `next_seq()`
// name formatting (the single fresh id `k` stands for both generated names),
// construction of the `IrStmt`/`IrExpr` nodes themselves, the `parse_find_args`
// decision, and runtime execution.

use vstd::prelude::*;

verus! {

/// One argument of a command: a literal string, or anything else.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (is_exec, name, argv).
/// Both `exec` and `builtin` are accepted; the flag only records which.
pub type Cmd = (bool, Seq<char>, Seq<Arg>);

/// The output of `parse_find_args`: (path, -type, -maxdepth, -name).
/// `-type` and `-name` are literal strings; `-maxdepth` is an integer.
pub type FindParsed = (Seq<char>, Option<Seq<char>>, Option<int>, Option<Seq<char>>);

/// One statement of the `walk_dir_count` model block.
pub enum WalkStep {
    InitZero(nat),
    Scan {
        source: Seq<char>,
        type_filter: Option<Seq<char>>,
        maxdepth: Option<int>,
        name_filter: Option<Seq<char>>,
        path_var: nat,
        counter_var: nat,
    },
    Print { var: nat, newline: bool },
}

/// The emitted block of `walk_dir_count`.
pub type DirCount = Seq<WalkStep>;

// ── source primitives over `Seq<char>` ───────────────────────────────

/// Stage 1 is `exec`/`builtin` `find` with the `[Str, Array]` argv shape.
/// `Some(a)` is the extracted argument vector `a`.
pub open spec fn find_stage(stage1: Option<Cmd>) -> Option<Seq<Arg>> {
    match stage1 {
        Some(c) => {
            if c.1 == seq!['f', 'i', 'n', 'd'] {
                Some(c.2)
            } else {
                None
            }
        }
        None => None,
    }
}

/// Stage 2 is exactly `wc -l`: one literal argv `-l`.
pub open spec fn wc_l_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => {
            c.1 == seq!['w', 'c']
                && c.2.len() == 1
                && c.2[0] == Arg::Str(seq!['-', 'l'])
        }
        None => false,
    }
}

/// The acceptance overlay before `walk_dir_count`: both stages must have the
/// required shape and `parse_find_args` must accept. Accepted result is the
/// parsed `(path, tf, md, nf)` forwarded to `walk_dir_count`.
pub open spec fn accepted_scan(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
) -> Option<FindParsed> {
    if !wc_l_stage(stage2) {
        None
    } else {
        match find_stage(stage1) {
            None => None,
            Some(_a) => parsed,
        }
    }
}

/// The `walk_dir_count` model: initialise counter `k` to 0, walk `source`
/// with the filters (incrementing `k` per entry), then print `k` + newline.
pub open spec fn walk_dir_count_spec(k: nat, p: FindParsed) -> DirCount {
    seq![
        WalkStep::InitZero(k),
        WalkStep::Scan {
            source: p.0,
            type_filter: p.1,
            maxdepth: p.2,
            name_filter: p.3,
            path_var: k,
            counter_var: k,
        },
        WalkStep::Print { var: k, newline: true },
    ]
}

/// The try_lower_find_wc decision: returns the directory-count block when
/// accepted.
pub open spec fn try_lower_find_wc_spec(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
) -> Option<DirCount> {
    match accepted_scan(stage1, stage2, parsed) {
        None => None,
        Some(p) => Some(walk_dir_count_spec(k, p)),
    }
}

// ── general laws: accepted shapes ─────────────────────────────────────

/// Anything accepted has the required `find` stage-1 shape.
pub proof fn accepted_means_find_stage(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_some()
            ==> find_stage(stage1).is_some(),
{
}

/// Anything accepted has the required `wc -l` stage-2 shape.
pub proof fn accepted_means_wc_l(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_some()
            ==> wc_l_stage(stage2),
{
}

/// Anything accepted had a successful `parse_find_args`.
pub proof fn accepted_means_parse_ok(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_some()
            ==> parsed.is_some(),
{
}

/// Anything accepted emits exactly the `walk_dir_count` block for the parsed
/// filters and the fresh counter id.
pub proof fn accepted_returns_walk(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_some()
            ==> exists|p: FindParsed|
                parsed == Some(p)
                    && try_lower_find_wc_spec(stage1, stage2, parsed, k)
                        == Some(walk_dir_count_spec(k, p)),
{
}

/// Any non-`wc -l` stage 2 refuses.
pub proof fn no_wc_l_refuses(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    requires
        !wc_l_stage(stage2),
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_none(),
{
}

/// Any bad `find` stage refuses.
pub proof fn no_find_stage_refuses(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    requires
        find_stage(stage1).is_none(),
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_none(),
{
}

/// A failed `parse_find_args` refuses.
pub proof fn parse_refusal_refuses(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    k: nat,
)
    ensures
        try_lower_find_wc_spec(stage1, stage2, None, k).is_none(),
{
}

/// Refusal is exactly the negation of the acceptance condition.
pub proof fn accepted_iff(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    parsed: Option<FindParsed>,
    k: nat,
)
    ensures
        try_lower_find_wc_spec(stage1, stage2, parsed, k).is_some()
            <==> wc_l_stage(stage2)
                && find_stage(stage1).is_some()
                && parsed.is_some(),
{
}

// ── general laws: walk_dir_count shape ────────────────────────────────

/// The walk block has the three ordered steps: zero init, scan, print.
pub proof fn walk_emits_three_steps(k: nat, p: FindParsed)
    ensures
        walk_dir_count_spec(k, p).len() == 3,
        walk_dir_count_spec(k, p)[0] == WalkStep::InitZero(k),
        walk_dir_count_spec(k, p)[1] == (WalkStep::Scan {
            source: p.0,
            type_filter: p.1,
            maxdepth: p.2,
            name_filter: p.3,
            path_var: k,
            counter_var: k,
        }),
        walk_dir_count_spec(k, p)[2] == (WalkStep::Print { var: k, newline: true }),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let find_dot: Option<Cmd> = Some((true, seq!['f', 'i', 'n', 'd'],
        seq![Arg::Str(seq!['.'])]));
    let wc_l: Option<Cmd> = Some((true, seq!['w', 'c'],
        seq![Arg::Str(seq!['-', 'l'])]));

    // `find . | wc -l` with parse_find_args accepting the default walk.
    let p1: FindParsed = (seq!['.'], None, None, None);
    assert(try_lower_find_wc_spec(find_dot, wc_l, Some(p1), 7)
        == Some(seq![
            WalkStep::InitZero(7),
            WalkStep::Scan {
                source: seq!['.'],
                type_filter: None,
                maxdepth: None,
                name_filter: None,
                path_var: 7,
                counter_var: 7,
            },
            WalkStep::Print { var: 7, newline: true },
        ]));

    // `builtin` is accepted the same as `exec`.
    assert(try_lower_find_wc_spec(
        Some((false, seq!['f', 'i', 'n', 'd'],
            seq![Arg::Str(seq!['.'])])),
        Some((false, seq!['w', 'c'], seq![Arg::Str(seq!['-', 'l'])])),
        Some(p1), 3) == Some(walk_dir_count_spec(3, p1)));

    // All three filters are forwarded: path, -type f, -maxdepth 2, -name.
    let p2: FindParsed = (
        seq!['/', 't', 'm', 'p'],
        Some(seq!['f']),
        Some(2),
        Some(seq!['*', '.', 'r', 's']),
    );
    assert(try_lower_find_wc_spec(
        Some((true, seq!['f', 'i', 'n', 'd'], Seq::empty())),
        wc_l, Some(p2), 0)
        == Some(seq![
            WalkStep::InitZero(0),
            WalkStep::Scan {
                source: seq!['/', 't', 'm', 'p'],
                type_filter: Some(seq!['f']),
                maxdepth: Some(2),
                name_filter: Some(seq!['*', '.', 'r', 's']),
                path_var: 0,
                counter_var: 0,
            },
            WalkStep::Print { var: 0, newline: true },
        ]));

    // `-name` alone with an empty path still uses the parsed default path
    // supplied by parse_find_args.
    let p3: FindParsed = (seq!['.'], None, None, Some(seq!['*', '.', 't', 'x', 't']));
    assert(try_lower_find_wc_spec(find_dot, wc_l, Some(p3), 1)
        == Some(walk_dir_count_spec(1, p3)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let find_dot: Option<Cmd> = Some((true, seq!['f', 'i', 'n', 'd'],
        seq![Arg::Str(seq!['.'])]));
    let wc_l: Option<Cmd> = Some((true, seq!['w', 'c'],
        seq![Arg::Str(seq!['-', 'l'])]));
    let p1: FindParsed = (seq!['.'], None, None, None);

    // Stage 1 shape: not a call, wrong command name.
    assert(try_lower_find_wc_spec(None, wc_l, Some(p1), 0).is_none());
    assert(try_lower_find_wc_spec(
        Some((true, seq!['l', 's'], seq![Arg::Str(seq!['.'])])),
        wc_l, Some(p1), 0).is_none());
    assert(seq!['f', 'i', 'n', 'd', 's'] != seq!['f', 'i', 'n', 'd']) by (compute);
    assert(try_lower_find_wc_spec(
        Some((true, seq!['f', 'i', 'n', 'd', 's'], seq![Arg::Str(seq!['.'])])),
        wc_l, Some(p1), 0).is_none());

    // Stage 2 shape: not a call, wrong command, extra flag, wrong flag,
    // non-literal flag, empty argv.
    assert(try_lower_find_wc_spec(find_dot, None, Some(p1), 0).is_none());
    assert(try_lower_find_wc_spec(
        find_dot,
        Some((true, seq!['s', 'o', 'r', 't'],
            seq![Arg::Str(seq!['-', 'l'])])),
        Some(p1), 0).is_none());
    assert(try_lower_find_wc_spec(
        find_dot,
        Some((true, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'l']), Arg::Str(seq!['-', 'w'])])),
        Some(p1), 0).is_none());
    assert(try_lower_find_wc_spec(
        find_dot,
        Some((true, seq!['w', 'c'], seq![Arg::Str(seq!['-', 'w'])])),
        Some(p1), 0).is_none());
    assert(try_lower_find_wc_spec(
        find_dot,
        Some((true, seq!['w', 'c'], seq![Arg::Other])),
        Some(p1), 0).is_none());
    assert(try_lower_find_wc_spec(
        find_dot,
        Some((true, seq!['w', 'c'], Seq::empty())),
        Some(p1), 0).is_none());

    // parse_find_args refused.
    assert(try_lower_find_wc_spec(find_dot, wc_l, None, 0).is_none());
}

fn main() {}

} // verus!
