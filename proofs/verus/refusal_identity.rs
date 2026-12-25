//! # Refusal identity — the other half of every fold law
//!
//! Every other model here proves what happens when a fold FIRES: the node it
//! rewrites means the same thing as the shell text it replaces. Bash safety has
//! a second half. A fold that declines must leave the program exactly as it
//! was — no half rewrite, no lost word, no dropped status. Today the fold
//! models state that arm as "out of scope", each in its own file, so a reader
//! must trust 100+ local comments.
//!
//! This file states the refusal law ONCE, over the protocol every fold in the
//! tree uses, then instantiates it for the fold families whose refusal arms are
//! called out of scope elsewhere:
//!
//!   family            the source guard that refuses              model
//!   ----------------  -----------------------------------------  ----------------
//!   native pipeline   `native_constant_pipeline`: every stage is  `Fold::Pipeline`
//!                     `exec|builtin` of `true`/`false`, no words
//!   rm/sort file      the `2>/dev/null` or `|| true` shape only   `Fold::RmSort`
//!   C `let` arith     the word must parse as arithmetic           `Fold::CLet`
//!   test lowering     a condition that reads `$?` is refused       `Fold::TestLower`
//!
//! ## The protocol (checked in the source)
//!
//! A fold is `fn(&mut Node) -> Option<Node>`: it returns `Some(new)` only when
//! it rewrites. The caller writes back only on `Some` and otherwise returns
//! `false`, so "no change" is the identity on the node. That is literally the
//! shape at every call site, e.g. `src/transforms/grep_o.rs`:
//!
//! ```text
//!     if let Some(new) = lift_expr(e) { *e = new; true } else { false }
//! ```
//!
//! and `src/transforms/text_filter_lift.rs`:
//!
//! ```text
//!     if let Some(new) = lift_stmt(st) { *st = new; return true; }
//! ```
//!
//! The pass driver `src/transforms.rs::apply` adds the changed flag with
//! `changed |= tf(stmts)`, so a fold that refuses contributes `false` and
//! changes nothing.
//!
//! ## What is proved here, and what is not
//!
//! Proved: `refusal_is_identity` (any fold that answers `None` leaves the node
//! alone — this is the "one reusable theorem"), `accept_is_the_fold` (a fold
//! that answers `Some` is its own result), `refusal_composes` (a whole run of
//! folds that all refuse changes nothing), the four family refusal theorems,
//! and the four family FIRE theorems that show each refusal predicate is not
//! "always refuses" (so no refusal law is vacuous).
//!
//! NOT modelled: the node's payload semantics (a `Node` is a tag plus the
//! fields the refusal guard reads), the traversal that finds the node, the
//! argument that a refused node means the same in bash, and the renderer. Those
//! are the accepted-case laws of the family models; this file is only the
//! refused case, which is why it can be stated once.
//!
//! ## Negative control (checked red)
//!
//! Making `run_fold` fire on the refused shape — `(Fold::RmSort, Node::Guarded(g))
//! => Some(Node::Native)`, dropping the `if g` — makes
//! `guarded_refusal_keeps_the_program` fail. See the README section for the
//! measured run.

use vstd::prelude::*;

verus! {

/// One stage of a shell pipeline, as the constant-pipeline fold sees it: a
/// literal `true`/`false` with no words, or anything else (which refuses).
pub enum Stage {
    Lit(bool),
    Other,
}

/// The fold families this file instantiates. A family is one source guard.
pub enum Fold {
    Pipeline,
    RmSort,
    CLet,
    TestLower,
}

/// The node a fold looks at. Only the fields the refusal guard reads are
/// modelled; the payload is the family model's job.
pub enum Node {
    /// A pipeline statement, stage by stage.
    Pipeline(Seq<Stage>),
    /// The rm/sort file-statement shape: `true` = the fold's guard holds
    /// (`2>/dev/null` or `|| true` for `rm`; the literal-file shape for `sort`).
    Guarded(bool),
    /// The text of a C-backend `let` word.
    LetText(Seq<char>),
    /// A condition node; `reads_status` is the test-lowering refusal guard.
    Test { reads_status: bool },
    /// The node a fire produces.
    Native,
    /// A folded status value (the value itself is the family model's law;
    /// only the fact that the fold fired matters here).
    Status,
}

// ───────────────────────────── the family guards (mirror the source) ────────

/// `native_constant_pipeline` fires only when every stage is `exec|builtin` of
/// `true`/`false` with an empty word list, and the pipeline is non-empty.
pub open spec fn all_lit(ss: Seq<Stage>) -> bool
    decreases ss.len(),
{
    if ss.len() == 0 {
        true
    } else {
        match ss[0] {
            Stage::Lit(_) => all_lit(ss.drop_first()),
            Stage::Other => false,
        }
    }
}

/// One character the C `let` arithmetic parser accepts. A `$` is the source's
/// `$x1` lookahead refusal; a space is `let "foo bar"`, which the source
/// refuses rather than guess.
pub open spec fn arith_char(c: char) -> bool {
    ('0' <= c && c <= '9')
        || ('a' <= c && c <= 'z')
        || ('A' <= c && c <= 'Z')
        || c == '+'
        || c == '-'
        || c == '*'
        || c == '/'
        || c == '%'
        || c == '='
        || c == '('
        || c == ')'
}

/// The arithmetic-text guard: non-empty and every character is arithmetic.
pub open spec fn arith_text(t: Seq<char>) -> bool {
    t.len() > 0 && forall|i: int| 0 <= i < t.len() ==> arith_char(t[i])
}

// ────────────────────────────────── the fold protocol ──────────────────────

/// A fold: `None` is a refusal, `Some(new)` is a rewrite.
pub open spec fn run_fold(k: Fold, n: Node) -> Option<Node> {
    match (k, n) {
        (Fold::Pipeline, Node::Pipeline(ss)) => if ss.len() > 0 && all_lit(ss) {
            Some(Node::Status)
        } else {
            None
        },
        (Fold::RmSort, Node::Guarded(g)) => if g {
            Some(Node::Native)
        } else {
            None
        },
        (Fold::CLet, Node::LetText(t)) => if arith_text(t) {
            Some(Node::Native)
        } else {
            None
        },
        (Fold::TestLower, Node::Test { reads_status }) => if reads_status {
            None
        } else {
            Some(Node::Native)
        },
        _ => None,
    }
}

/// The caller's shape: write back on `Some`, keep the node on `None`.
pub open spec fn apply(k: Fold, n: Node) -> Node {
    match run_fold(k, n) {
        Some(m) => m,
        None => n,
    }
}

/// A whole pass: every enabled fold, in order.
pub open spec fn apply_all(ks: Seq<Fold>, n: Node) -> Node
    decreases ks.len(),
{
    if ks.len() == 0 {
        n
    } else {
        apply_all(ks.drop_first(), apply(ks[0], n))
    }
}

/// Every fold in the list refuses the same node. Because a refusal leaves the
/// node alone (the theorem below), this is exactly "the run changes nothing".
pub open spec fn all_refuse(ks: Seq<Fold>, n: Node) -> bool
    decreases ks.len(),
{
    if ks.len() == 0 {
        true
    } else {
        run_fold(ks[0], n) is None && all_refuse(ks.drop_first(), n)
    }
}

// ──────────────────────────── the one reusable theorem ─────────────────────

/// **The refusal law.** A fold that answers `None` leaves the node alone, so
/// the refusal arm of every family is the identity. This is the reusable half
/// the family models cite instead of restating.
pub proof fn refusal_is_identity(k: Fold, n: Node)
    ensures run_fold(k, n) is None ==> apply(k, n) == n,
{
}

/// The other side, so `apply` is not the constant function: a fold that fires
/// IS its result.
pub proof fn accept_is_the_fold(k: Fold, n: Node, m: Node)
    requires run_fold(k, n) == Some(m),
    ensures apply(k, n) == m,
{
}

/// **The whole-pass law.** If every enabled fold refuses, the run of folds is
/// the identity — the program the pass started with is the program it ends
/// with, byte for byte, because nothing was written back.
pub proof fn refusal_composes(ks: Seq<Fold>, n: Node)
    requires all_refuse(ks, n),
    ensures apply_all(ks, n) == n,
    decreases ks.len(),
{
    if ks.len() == 0 {
    } else {
        refusal_is_identity(ks[0], n);
        refusal_composes(ks.drop_first(), n);
    }
}

// ───────────────────── family 1: the native constant pipeline ──────────────

/// The pipeline fold refuses any non-literal stage: the statement is unchanged.
pub proof fn pipeline_refusal_keeps_the_program(ss: Seq<Stage>)
    requires !(ss.len() > 0 && all_lit(ss)),
    ensures apply(Fold::Pipeline, Node::Pipeline(ss)) == Node::Pipeline(ss),
{
    refusal_is_identity(Fold::Pipeline, Node::Pipeline(ss));
}

/// The refusal predicate is not "always refuses": an all-literal pipeline
/// fires (this is why the law above is not vacuous).
pub proof fn pipeline_fires_when_all_literal(ss: Seq<Stage>)
    requires ss.len() > 0 && all_lit(ss),
    ensures run_fold(Fold::Pipeline, Node::Pipeline(ss)) is Some,
{
}

// ────────────────────── family 2: the rm/sort file statement ───────────────

/// Without the guard shape (`2>/dev/null` or `|| true`), the rm/sort fold
/// refuses and the statement is unchanged.
pub proof fn guarded_refusal_keeps_the_program(g: bool)
    requires !g,
    ensures apply(Fold::RmSort, Node::Guarded(g)) == Node::Guarded(g),
{
    refusal_is_identity(Fold::RmSort, Node::Guarded(g));
}

pub proof fn guarded_fires_when_the_guard_holds(g: bool)
    requires g,
    ensures run_fold(Fold::RmSort, Node::Guarded(g)) is Some,
{
}

// ──────────────────────────── family 3: the C `let` arith ─────────────────

/// A `let` word that does not parse as arithmetic (it contains a `$`, the
/// source's `$x1` lookahead) is refused: the statement is unchanged.
pub proof fn let_refusal_keeps_the_program(t: Seq<char>)
    requires !arith_text(t),
    ensures apply(Fold::CLet, Node::LetText(t)) == Node::LetText(t),
{
    refusal_is_identity(Fold::CLet, Node::LetText(t));
}

pub proof fn let_fires_on_arith_text(t: Seq<char>)
    requires arith_text(t),
    ensures run_fold(Fold::CLet, Node::LetText(t)) is Some,
{
}

/// The source test `let_with_non_arith_arg_is_left_alone` runs the REAL
/// transform on `let "foo bar"`, checks the IR JSON is identical before and
/// after, and that the transform reports `false`. The model's word is that
/// same text: the refusal is the identity and the changed flag stays false.
pub proof fn pin_a_non_arith_word_is_unchanged()
    ensures apply(Fold::CLet, Node::LetText(seq!['f', 'o', 'o', ' ', 'b', 'a', 'r']))
        == Node::LetText(seq!['f', 'o', 'o', ' ', 'b', 'a', 'r']),
{
    let_refusal_keeps_the_program(seq!['f', 'o', 'o', ' ', 'b', 'a', 'r']);
}

// ────────────────────────── family 4: test lowering ────────────────────────

/// A condition that reads `$?` is refused (the post-exit facts cannot see
/// through it): the test is unchanged.
pub proof fn test_refusal_keeps_the_program(reads: bool)
    requires reads,
    ensures apply(Fold::TestLower, Node::Test { reads_status: reads })
        == (Node::Test { reads_status: reads }),
{
    refusal_is_identity(Fold::TestLower, Node::Test { reads_status: reads });
}

pub proof fn test_fires_when_nothing_reads_status(reads: bool)
    requires !reads,
    ensures run_fold(Fold::TestLower, Node::Test { reads_status: reads }) is Some,
{
}

} // verus!

fn main() {}
