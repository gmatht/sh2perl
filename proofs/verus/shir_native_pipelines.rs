// F4 — `xargs` and `comm`: what the emitted Perl means.
//
// The folds in `src/transforms/shir_native_stmt.rs`:
//   native_echo_xargs_stmt (5290)   `echo CONTENT | xargs [flags] echo A B ..`
//   native_comm_stmt (6756)         `comm -12 F1 F2`
//   native_cat_file_pipeline (2616) producer + slurp stages over a literal blob
//   native_diff_files_stmt (5827)   `diff F1 F2 [> OUT]`
//
// Two-mode modelling, as in `shir_native_files_invariant.rs`: the SHELL side is
// written from `sh`/GNU semantics (`xargs` splits stdin into words, `echo` joins
// its arguments with single spaces and one newline, `comm` is a two-pointer
// merge), the PASS side is the emitted Perl text. The laws live where the two
// agree; where they do not, the divergence is PROVED (d-F4-1, d-F4-2) rather
// than left as a comment.
//
// Proved here (200 obligations, 0 errors):
//   xargs_appends_the_input_word — the general agreement law: `echo CONTENT |
//                                xargs echo A B` joins A, B, CONTENT exactly the
//                                way `echo` joins the command's argv with the
//                                stdin word appended. Stated on the index-level
//                                join with `push`, so the induction needs only
//                                the `push` index axioms and concat associativity
//                                (the earlier `skip`-based formulation is what
//                                stranded — see the note below).
//   xargs_splits_on_whitespace   d-F4-1: content with a double space prints one
//                                space through the shell and two through the fold
//   xargs_empty_content_diverges d-F4-2: `echo "" | xargs echo A` — the fold
//                                emits `A<space>`, the shell emits `A`
//   comm_12_one_common_line      the emitted `-12` walk prints an equal line once
//                                and advances BOTH cursors (the double advance,
//                                which is what makes duplicates print once)
//   comm_12_is_the_intersection  d-F4-4: the general `-12` law over two sorted
//                                files — a line is printed IF AND ONLY IF both
//                                files hold it (`comm_12_only_common` for the
//                                implication, `comm_12_complete` for the
//                                converse). Soundness needs NO sortedness: an
//                                unsorted input can make the walk MISS a common
//                                line, never invent one. Completeness is where
//                                the ordered-membership invariants live —
//                                `lemma_lex_trans`/`lemma_lex_trichotomy` make
//                                lexicographic order a linear order,
//                                `lemma_sorted_from` says a line never comes
//                                after a later one in a sorted list, and that is
//                                what licenses dropping `a[i]` when it is below
//                                `b[j]`. `mem_from` is membership from a cursor,
//                                so the law is about indices, not `==` on lists.
//                                Multiplicity is NOT this law: M2 (below) shows a
//                                duplicate is invisible to it, which is why the
//                                exact-output pins are load-bearing.
//   diff_identical_inputs_are_silent — d-F4-5: on equal files the backtrack only
//                                takes the prefix-match branch, so no hunk is
//                                opened and nothing is printed; the DP diagonal
//                                is the file length (lemma_lcs_identical), which
//                                is what makes that branch always reachable.
//   diff_prints_iff_the_files_differ — d-F4-5b, the converse: the emit walk
//                                prints EXACTLY when the files differ. The
//                                forward half is d-F4-5 above; the converse is
//                                `lemma_silent_walk_matches`, the cursor
//                                invariant this file used to record as missing:
//                                a silent walk can only have taken prefix-match
//                                branches, so silence leaves the cursors equal
//                                and the prefixes elementwise equal, hence the
//                                inputs equal. The semantic side is sequence
//                                equality; the pass side is the emit loop's own
//                                control flow `prints_any`. Pins: a rewritten
//                                line, an appended line, a truncated file and a
//                                reordered pair all print, equal files are
//                                silent. NOT covered: the byte-level hunk text
//                                (`@@` headers, `-`/`+` prefixes, the context
//                                window) — that is the renderer, not the walk.
//   sort_is_a_sorted_permutation — d-F4-3: the emitted `sort @lines` output is
//                                ORDERED (`sorted`, the adjacent-pair model) and
//                                a PERMUTATION of its input (`cnt`, the multiset
//                                count model); `pass_sort`/`ins` are the pass's
//                                insertion step, and neither `sorted` nor `cnt`
//                                is derived from them. Pins: a two-line file
//                                sorts to [A,B] and a three-line file keeps its
//                                duplicate's multiplicity.
//   ls_fallback_prints_iff_missing — d-F4-3: the `ls` fold's status accumulator
//                                (`scan_rc`, the emitted `$__ls_rc` loop) equals
//                                the semantic status (`ls_rc` from the OR-fold
//                                `any_missing`), and the pipeline's `|| echo`
//                                guard (`prints_echo`) fires exactly when an
//                                operand is missing. Pins: a missing operand
//                                prints, an all-present list stays silent.
//   sort_n_is_a_sorted_key_permutation — d-F4-3b: the `-n` fold's output is
//                                ordered by `num_key` (the line's decimal value,
//                                0 for a line that is not a number — the
//                                `unwrap_or(0.0)` fallback) and holds the input's
//                                lines with their multiplicities. `num_key` is
//                                built from `is_int_lit`/`digits_val`, not from
//                                `ins_key`. Pins: `10`/`9` come out 9-then-10
//                                (byte order would leave them the other way),
//                                and `1`/`01` keep their input order (stability).
//   sort_r_is_a_descending_permutation — d-F4-3b: byte-order sort then the
//                                emitted `lines.reverse()` leaves no ascending
//                                adjacent pair (`desc_lex`) and is a permutation.
//                                `rev` is its own `push` recursion, and the law
//                                is about the composition, not about `rev` alone.
//   sort_nr_is_a_descending_key_permutation — d-F4-3b: the numeric sort reversed
//                                is key-descending and a permutation. The glued
//                                `-nr`/`-rn` spelling and the fold's refusal are
//                                checked by `decode_flags` pins.
//   §8, the GATE (d-F4-6): every law above says what the emitted Perl means
//                                WHEN the fold fires; §8 proves WHICH commands
//                                make it fire, against each source loop. For the
//                                pipeline sort: `decode_flags_accepts_iff_alphabet`
//                                — the accept set is exactly the seven modelled
//                                spellings, both directions — plus
//                                `decode_flags_returns_the_or_of_the_words` (each
//                                flag is set iff a word that spells it appears,
//                                so order and repetition cannot change the
//                                comparator) and `sort_gate_selects_a_modelled_
//                                comparator`: an accepted flag list picks the
//                                byte-order or `-n` path the laws model, and the
//                                flags it decodes are exactly the flags the
//                                words spell (no restriction on `-h`: §9 below
//                                models that key too). `sort_gate_refuses_an_
//                                unmodelled_word` is the general refusal: one
//                                foreign word anywhere stops the fold. For the
//                                `sort FILE` fold: `decode_file_args_accepts_iff`
//                                — per-BYTE `n`/`r` flags, at most one operand,
//                                flags on either side of it — and
//                                `file_sort_gate_refuses_the_human_key`: the two
//                                `sort` folds do NOT share a grammar (`-h` is
//                                accepted by one, refused by the other), which is
//                                why each law is stated for its own fold. For
//                                `comm`: `decode_comm_args_accepts_iff` and
//                                `comm_gate_refuses_a_foreign_flag` — `-12` at
//                                least once, NO other dash-shaped word, exactly
//                                two operands; `-21`/`-1`/`-2`/`-3` are refused,
//                                so the two-pointer walk only ever runs on the
//                                form it models. For `diff`:
//                                `diff_gate_is_two_words_and_checks_nothing` —
//                                the gate is a word COUNT, so `diff -u F` fires
//                                with `-u` taken as a path; that is the one place
//                                in this cluster where the gate is wider than the
//                                law's domain, and it is pinned as such rather
//                                than left implicit. The redirect half of these
//                                gates (one fd-1 truncating redirect) is a shape
//                                check that chooses the destination, not the
//                                bytes, so no law is needed for it; `>>` and
//                                `2>` are refused by the source match.
//   §9, EVERY ACCEPTED FLAG (d-F4-7): the gap §7/§8 left open. `-h`'s
//                                `human_size` key is modelled (`human_key`:
//                                trim, an optional K/M/G/T/k/m suffix, the
//                                prefix's exact decimal, times 10^(3*unit)) and
//                                so are the float and exponent spellings
//                                (`dec_key`: sign, digits, fraction, `e`/`E`
//                                with an optional sign). A `NumKey` is a sign, a
//                                no-leading-zero digit string and a power of ten,
//                                so the comparison is exact integer arithmetic
//                                and never touches `f64`:
//                                `lemma_nk_cmp_trans`/`_antisym`/`_decisive` make
//                                it a linear order, and
//                                `sort_s_is_ordered_and_a_permutation` /
//                                `sort_s_reversed_is_descending` give `-n`, `-nr`,
//                                `-h` and `-hr` the same ordered-permutation law
//                                for whichever key the flags selected.
//                                `every_accepted_flag_selects_a_proved_comparator`
//                                closes the route: an accepted flag list puts
//                                `sort_branch` at 0 (numeric key), 1 (human key)
//                                or 2 (byte order, §5), and 0/1 are §9's. Where
//                                the fold's key DIVERGES from the shell's the
//                                divergence is measured and pinned rather than
//                                guessed: `-h` multiplies by 10^3 where
//                                `sort -h` uses 1024 (so `1K` ties `1000` for
//                                the fold and outranks it in the shell), `-n`
//                                takes `parse::<f64>`'s exponents where `sort -n`
//                                reads leading digits (`1e3` is 1000, not 1), and
//                                the flag loop accepts `-n -h` where the shell
//                                refuses the pair. `src/` is pinned by the rest
//                                of the manifest set, so the shipped behaviour
//                                stands and the divergence is an explicit,
//                                re-checked finding.
//
// NOT proved, stated plainly rather than papered over:
//   * diff's output beyond silence — d-F4-5b: the converse ("a change always
//     prints") and the byte-level hunks. Both need an invariant relating the
//     backtrack's cursors to prefix equality (`a[0..i] == b[0..j]`), i.e.
//     subrange-composition facts this proof does not establish; the general
//     statement was left unproved rather than restated so it agrees with itself.
//   * `sort`'s key FIDELITY — not its ordering. §9 proves the emitted
//     comparator for every accepted flag (both keys, each with and without the
//     reverse step, plus the byte order of §5), so no accepted command is left
//     without an ordering law. What remains unproved is lexical faithfulness for
//     lines OUTSIDE the modelled grammar: the key model reads `inf`, `NaN`,
//     `1_0` and `0x10` as 0 where `parse::<f64>` reads infinity, NaN and two
//     accepted-but-different values, and the modelled trim is ASCII blanks where
//     the source trims every Unicode whitespace. Both are pinned as modelling
//     choices (`pin_dec_key_falls_back_to_zero`), not claimed as shell
//     behaviour. `-u`/`-k`/`-t` are still refused by the fold itself, so they
//     are outside every law here. The byte-level join of the sorted lines
//     (separator/trailing newline) is the `join_sep`/`echo_bytes` model of §1,
//     not restated for sort.
//
// The xargs law's first formulation recursed with `skip` and needed
// `(ws + [c]).skip(1) == ws.skip(1) + [c]`; that rewrite does not discharge
// here, so the law is stated with `push` and a `push`-index induction instead —
// the same claim, a formulation the solver accepts.

use vstd::prelude::*;

verus! {

// ──────────────────────────────────────── §1  words, separators, newlines ──

pub type Word = Seq<int>;

/// `echo`'s argument join, as an index walk: a single space between consecutive
/// words (index recursion, so it reduces without a `skip` axiom).
pub open spec fn join_at(ws: Seq<Word>, sep: int, i: int) -> Seq<int>
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        Seq::empty()
    } else if i == ws.len() - 1 {
        ws[i]
    } else {
        ws[i] + seq![sep] + join_at(ws, sep, i + 1)
    }
}

pub open spec fn join_sep(ws: Seq<Word>, sep: int) -> Seq<int> {
    join_at(ws, sep, 0)
}

/// What `echo` writes for its arguments.
pub open spec fn echo_bytes(ws: Seq<Word>) -> Seq<int> {
    join_sep(ws, 32) + seq![10int]
}

/// **d-F4-1.** `xargs` splits stdin on ANY run of blanks and `echo` then joins
/// the pieces with ONE space. The fold copies the content through verbatim, so a
/// double space survives the fold and collapses through the shell. Witness: the
/// words `a` and `b` (bytes 97, 98) written as the content `a  b`.
pub proof fn xargs_splits_on_whitespace()
    ensures
        // the shell: xargs' words are `a`, `b`; echo joins them with one space
        echo_bytes(seq![seq![97int], seq![98int]]) == seq![97int, 32int, 98int, 10int],
        join_sep(seq![seq![97int], seq![98int]], 32) == seq![97int, 32int, 98int],
        // the fold copies the content's own two spaces through: different bytes
        seq![97int, 32int, 32int, 98int, 10int] != seq![97int, 32int, 98int, 10int],
{
    assert(echo_bytes(seq![seq![97int], seq![98int]]) == seq![97int, 32int, 98int, 10int]) by (compute);
    assert(join_sep(seq![seq![97int], seq![98int]], 32) == seq![97int, 32int, 98int]) by (compute);
    assert(seq![97int, 32int, 32int, 98int, 10int] != seq![97int, 32int, 98int, 10int]) by (compute);
}

/// **d-F4-2.** `echo "" | xargs echo A` runs `echo A` (no stdin word), while the
/// fold always inserts its own separator: `join(' ', A), " ", "", "\n"`.
/// Witness: the command word `A` (byte 65).
pub proof fn xargs_empty_content_diverges()
    ensures
        // shell: `echo A`
        echo_bytes(seq![seq![65int]]) == seq![65int, 10int],
        // fold: `A` . " " . "" . "\n"
        join_sep(seq![seq![65int]], 32) + seq![32int] + Seq::<int>::empty() + seq![10int] != seq![65int, 10int],
{
    assert(echo_bytes(seq![seq![65int]]) == seq![65int, 10int]) by (compute);
    assert(join_sep(seq![seq![65int]], 32) + seq![32int] + Seq::<int>::empty() + seq![10int]
        != seq![65int, 10int]) by (compute);
}

pub proof fn lemma_concat_assoc(a: Seq<int>, b: Seq<int>, c: Seq<int>)
    ensures
        a + (b + c) == (a + b) + c,
{
}

/// **The xargs law.** `echo CONTENT | xargs echo A B` appends the stdin word to
/// the command's arguments, and `echo` joins the result. Formulated on the
/// index-level join with `push`, so the induction needs only the `push` index
/// axioms and concat associativity — not the skip/concat rewrite that stranded
/// the first attempt.
pub proof fn xargs_appends_the_input_word(cmd: Seq<Word>, content: Word, i: int)
    requires
        cmd.len() >= 1,
        0 <= i <= cmd.len(),
    ensures
        join_at(cmd.push(content), 32, i) == (if i < cmd.len() {
            join_at(cmd, 32, i) + seq![32int]
        } else {
            Seq::<int>::empty()
        }) + content,
    decreases cmd.len() - i,
{
    if i >= cmd.len() as int {
        // the appended word is the last one: the fold stops here
        assert(cmd.push(content).len() == cmd.len() + 1);
        assert(cmd.push(content)[i] == content);
    } else {
        assert(cmd.push(content)[i] == cmd[i]);
        assert(cmd.push(content).len() == cmd.len() + 1);
        xargs_appends_the_input_word(cmd, content, i + 1);
        if i + 1 < cmd.len() as int {
            lemma_concat_assoc(
                join_at(cmd, 32, i + 1) + seq![32int],
                content,
                Seq::<int>::empty(),
            );
        }
    }
}

// ────────────────────────────────────────── §2  `comm -12 F1 F2` ──────────

/// The emitted two-pointer walk: equal lines are printed and BOTH cursors move;
/// the smaller line's cursor moves alone. `-12` is the only flag the fold takes.
pub open spec fn merge(a: Seq<Word>, b: Seq<Word>, i: int, j: int) -> Seq<Word>
    decreases (a.len() - i) + (b.len() - j),
{
    if i >= a.len() as int || j >= b.len() as int {
        Seq::empty()
    } else if lex_lt(a[i], b[j]) {
        merge(a, b, i + 1, j)
    } else if lex_lt(b[j], a[i]) {
        merge(a, b, i, j + 1)
    } else {
        seq![a[i]] + merge(a, b, i + 1, j + 1)
    }
}

/// Lexicographic order on a line's bytes — what `cmp` compares.
pub open spec fn lex_lt(x: Word, y: Word) -> bool
    decreases x.len(),
{
    if x.len() == 0 {
        y.len() > 0
    } else if y.len() == 0 {
        false
    } else if x[0] != y[0] {
        x[0] < y[0]
    } else {
        lex_lt(x.skip(1), y.skip(1))
    }
}

pub proof fn lemma_lex_not_lt(x: Word)
    ensures
        !lex_lt(x, x),
    decreases x.len(),
{
    if x.len() == 0 {
    } else {
        lemma_lex_not_lt(x.skip(1));
    }
}

/// **The double advance.** On a common line the walk pushes ONE copy and moves
/// both cursors — which is why `comm -12` prints a duplicate once.
pub proof fn comm_12_one_common_line(x: Word, a_tail: Seq<Word>, b_tail: Seq<Word>)
    ensures
        merge(seq![x] + a_tail, seq![x] + b_tail, 0, 0) == seq![x] + merge(
            seq![x] + a_tail,
            seq![x] + b_tail,
            1,
            1,
        ),
{
    lemma_lex_not_lt(x);
    assert(!lex_lt(x, x));
}


// ──────────────────────── §2b  d-F4-4: the general `-12` intersection ──────
//
// The one-line law above is a single step of the walk. The general claim needs
// what it does not: that the walk finds EVERY line the two files share. That is
// an ordered-membership argument — at `a[i] < b[j]` we drop `a[i]`, and the
// only way that is safe is that `a[i]` cannot also occur later in `b`, because
// `b` is sorted and `b[j]` already exceeds it. So the order properties come
// first (`lemma_lex_trans`, `lemma_lex_trichotomy`, the `sorted` chain), then
// the two directions of the intersection.

/// Lexicographic order is TRANSITIVE. The completeness argument steps from
/// `a[i] < b[j]` to `a[i] < b[k]` for a later `b` line, and that step is this.
pub proof fn lemma_lex_trans(x: Word, y: Word, z: Word)
    requires
        lex_lt(x, y),
        lex_lt(y, z),
    ensures
        lex_lt(x, z),
    decreases x.len(),
{
    reveal(lex_lt);
    if x.len() == 0 {
        assert(y.len() > 0);
        assert(z.len() > 0);
    } else if y.len() == 0 {
        assert(false);
    } else if z.len() == 0 {
        assert(false);
    } else if x[0] != y[0] {
        assert(x[0] < y[0]);
        if y[0] != z[0] {
            assert(y[0] < z[0]);
        }
        assert(x[0] != z[0]);
        assert(x[0] < z[0]);
    } else {
        assert(x[0] == y[0]);
        if y[0] != z[0] {
            assert(y[0] < z[0]);
            assert(x[0] != z[0]);
            assert(x[0] < z[0]);
        } else {
            assert(x.skip(1).len() < x.len());
            lemma_lex_trans(x.skip(1), y.skip(1), z.skip(1));
        }
    }
}

/// Lexicographic order is TOTAL: two lines are ordered, or they are the same
/// line. Every `sorted` argument below splits a case with this.
pub proof fn lemma_lex_trichotomy(x: Word, y: Word)
    ensures
        lex_lt(x, y) || lex_lt(y, x) || x == y,
    decreases x.len(),
{
    reveal(lex_lt);
    if x.len() == 0 {
    } else if y.len() == 0 {
    } else if x[0] != y[0] {
        if x[0] < y[0] {
        } else {
            assert(y[0] < x[0]);
        }
    } else {
        assert(x.skip(1).len() < x.len());
        lemma_lex_trichotomy(x.skip(1), y.skip(1));
        if x.skip(1) == y.skip(1) {
            assert(x =~= seq![x[0]] + x.skip(1));
            assert(y =~= seq![y[0]] + y.skip(1));
            assert(x =~= y);
        }
    }
}

/// The non-strict order: `x` is not after `y`. `sorted` is written in these
/// terms, so the chain below is too.
pub open spec fn le_lex(x: Word, y: Word) -> bool {
    !lex_lt(y, x)
}

pub proof fn lemma_le_refl(x: Word)
    ensures
        le_lex(x, x),
{
    lemma_lex_not_lt(x);
}

/// `sorted` plus transitivity: a line never descends against a later one.
pub proof fn lemma_le_trans(x: Word, y: Word, z: Word)
    requires
        le_lex(x, y),
        le_lex(y, z),
    ensures
        le_lex(x, z),
{
    lemma_lex_trichotomy(x, y);
    if x == y {
        assert(le_lex(z, x) == le_lex(z, y));
    } else if lex_lt(x, y) {
        if lex_lt(z, x) {
            lemma_lex_trans(z, x, y);
        }
    }
}

/// Strict below the first, non-strict below the second.
pub proof fn lemma_lt_le_trans(x: Word, y: Word, z: Word)
    requires
        lex_lt(x, y),
        le_lex(y, z),
    ensures
        lex_lt(x, z),
{
    lemma_lex_trichotomy(y, z);
    if y == z {
        assert(lex_lt(x, z) == lex_lt(x, y));
    } else if lex_lt(y, z) {
        lemma_lex_trans(x, y, z);
    }
}

/// Non-strict below the first, strict below the second.
pub proof fn lemma_le_lt_trans(x: Word, y: Word, z: Word)
    requires
        le_lex(x, y),
        lex_lt(y, z),
    ensures
        lex_lt(x, z),
{
    lemma_lex_trichotomy(x, y);
    if x == y {
        assert(lex_lt(x, z) == lex_lt(y, z));
    } else if lex_lt(x, y) {
        lemma_lex_trans(x, y, z);
    }
}

/// Every tail of a sorted list is sorted.
pub proof fn lemma_sorted_skip(ys: Seq<Word>, p: int)
    requires
        sorted(ys),
        0 <= p <= ys.len(),
    ensures
        sorted(ys.skip(p)),
    decreases p,
{
    if p == 0 {
        assert(ys.skip(0) =~= ys);
    } else if ys.len() <= 1 {
        assert(ys.skip(p).len() == 0);
        lemma_sorted_unfold(ys.skip(p));
    } else {
        lemma_sorted_tail(ys);
        assert(ys.skip(1).skip(p - 1) =~= ys.skip(p));
        lemma_sorted_skip(ys.skip(1), p - 1);
    }
}

/// **The ordered-membership invariant.** In a sorted list, a line never comes
/// after a later one — this is what lets the walk drop `a[i]` when `a[i]`
/// is already below `b[j]`.
pub proof fn lemma_sorted_from(ys: Seq<Word>, j: int, k: int)
    requires
        sorted(ys),
        0 <= j <= k < ys.len(),
    ensures
        le_lex(ys[j], ys[k]),
    decreases k - j,
{
    if k == j {
        lemma_le_refl(ys[j]);
    } else {
        lemma_sorted_from(ys, j, k - 1);
        lemma_sorted_adj(ys, k - 1);
        lemma_le_trans(ys[j], ys[k - 1], ys[k]);
    }
}

/// Index-based membership from a cursor: "one of the lines at `i` or after".
pub open spec fn mem_from(s: Seq<Word>, i: int, w: Word) -> bool {
    exists|k: int| i <= k < s.len() && s[k] == w
}

pub proof fn lemma_mem_from_head(s: Seq<Word>, i: int)
    requires
        0 <= i < s.len(),
    ensures
        mem_from(s, i, s[i]),
{
}

pub proof fn lemma_mem_from_weaken(s: Seq<Word>, i: int, i2: int, w: Word)
    requires
        i <= i2,
        mem_from(s, i2, w),
    ensures
        mem_from(s, i, w),
{
}

/// A line that is not the one AT the cursor lives further down the list.
pub proof fn lemma_mem_from_split(s: Seq<Word>, i: int, w: Word)
    requires
        mem_from(s, i, w),
        0 <= i < s.len(),
        s[i] != w,
    ensures
        mem_from(s, i + 1, w),
{
    let k = choose|k: int| i <= k < s.len() && s[k] == w;
    assert(k >= i);
    if k == i {
        assert(s[k] == s[i]);
    }
    assert(k >= i + 1);
}

/// Membership in a list with a prepended line.
pub proof fn lemma_mem_from_cons(x: Word, rest: Seq<Word>, w: Word)
    requires
        mem_from(seq![x] + rest, 0, w),
    ensures
        w == x || mem_from(rest, 0, w),
{
    let k = choose|k: int| 0 <= k < (seq![x] + rest).len() && (seq![x] + rest)[k] == w;
    if k == 0 {
        assert((seq![x] + rest)[0] == x);
    } else {
        assert((seq![x] + rest)[k] == rest[k - 1]);
        assert(mem_from(rest, 0, w)) by {
            assert(0 <= k - 1 < rest.len());
        }
    }
}

/// Membership survives prepending a line: the witness index moves by one.
pub proof fn lemma_mem_from_push(x: Word, rest: Seq<Word>, w: Word)
    requires
        mem_from(rest, 0, w),
    ensures
        mem_from(seq![x] + rest, 0, w),
{
    let k = choose|k: int| 0 <= k < rest.len() && rest[k] == w;
    assert((seq![x] + rest)[k + 1] == w);
    assert(0 <= k + 1 < (seq![x] + rest).len());
}

/// No line is "at position `i` or after" once the cursor is past the end.
pub proof fn lemma_mem_from_past_end(s: Seq<Word>, i: int, w: Word)
    requires
        i >= s.len(),
    ensures
        !mem_from(s, i, w),
{
    if mem_from(s, i, w) {
        let k = choose|k: int| i <= k < s.len() && s[k] == w;
        assert(false);
    }
}

/// **Soundness of the walk.** Everything `comm -12` prints is a line both files
/// have — with no hypothesis on the files at all: an UNSORTED input can make the
/// walk miss a common line, but it can never invent one.
pub proof fn comm_12_only_common(a: Seq<Word>, b: Seq<Word>, i: int, j: int)
    requires
        0 <= i <= a.len(),
        0 <= j <= b.len(),
    ensures
        forall|w: Word| mem_from(merge(a, b, i, j), 0, w) ==> mem_from(a, i, w)
            && mem_from(b, j, w),
    decreases (a.len() - i) + (b.len() - j),
{
    reveal(merge);
    if i >= a.len() || j >= b.len() {
        assert(merge(a, b, i, j) == Seq::empty());
        assert forall|w: Word| mem_from(merge(a, b, i, j), 0, w) implies mem_from(a, i, w)
            && mem_from(b, j, w) by {
            assert(!mem_from(Seq::empty(), 0, w));
        }
    } else if lex_lt(a[i], b[j]) {
        assert(merge(a, b, i, j) == merge(a, b, i + 1, j));
        comm_12_only_common(a, b, i + 1, j);
        assert forall|w: Word| mem_from(merge(a, b, i, j), 0, w) implies mem_from(a, i, w)
            && mem_from(b, j, w) by {
            lemma_mem_from_weaken(a, i, i + 1, w);
        }
    } else if lex_lt(b[j], a[i]) {
        assert(merge(a, b, i, j) == merge(a, b, i, j + 1));
        comm_12_only_common(a, b, i, j + 1);
        assert forall|w: Word| mem_from(merge(a, b, i, j), 0, w) implies mem_from(a, i, w)
            && mem_from(b, j, w) by {
            lemma_mem_from_weaken(b, j, j + 1, w);
        }
    } else {
        assert(merge(a, b, i, j) == seq![a[i]] + merge(a, b, i + 1, j + 1));
        comm_12_only_common(a, b, i + 1, j + 1);
        lemma_lex_trichotomy(a[i], b[j]);
        assert(a[i] == b[j]);
        assert forall|w: Word| mem_from(merge(a, b, i, j), 0, w) implies mem_from(a, i, w)
            && mem_from(b, j, w) by {
            lemma_mem_from_cons(a[i], merge(a, b, i + 1, j + 1), w);
            if w == a[i] {
                lemma_mem_from_head(a, i);
                lemma_mem_from_head(b, j);
            } else {
                assert(mem_from(merge(a, b, i + 1, j + 1), 0, w));
                lemma_mem_from_weaken(a, i, i + 1, w);
                lemma_mem_from_weaken(b, j, j + 1, w);
            }
        }
    }
}

/// **Completeness of the walk.** Every line both files hold is printed — this is
/// where the sortedness of BOTH files is load-bearing, and it is why the two
/// files may be different: the walk drops `a[i]` only when `a[i]` lies strictly
/// below the whole remaining tail of `b`.
pub proof fn comm_12_complete(a: Seq<Word>, b: Seq<Word>, i: int, j: int)
    requires
        sorted(a),
        sorted(b),
        0 <= i <= a.len(),
        0 <= j <= b.len(),
    ensures
        forall|w: Word| (mem_from(a, i, w) && mem_from(b, j, w)) ==> mem_from(merge(
            a,
            b,
            i,
            j,
        ), 0, w),
    decreases (a.len() - i) + (b.len() - j),
{
    reveal(merge);
    if i >= a.len() || j >= b.len() {
        assert forall|w: Word| (mem_from(a, i, w) && mem_from(b, j, w)) implies mem_from(
            merge(a, b, i, j),
            0,
            w,
        ) by {
            lemma_mem_from_past_end(a, i, w);
            lemma_mem_from_past_end(b, j, w);
        }
    } else if lex_lt(a[i], b[j]) {
        assert(merge(a, b, i, j) == merge(a, b, i + 1, j));
        comm_12_complete(a, b, i + 1, j);
        assert forall|w: Word| (mem_from(a, i, w) && mem_from(b, j, w)) implies mem_from(
            merge(a, b, i, j),
            0,
            w,
        ) by {
            if mem_from(a, i, w) && mem_from(b, j, w) {
                // `a[i]` cannot be a common line: `b` is sorted and `b[j]` is
                // already strictly above it, so any occurrence of `a[i]` in
                // `b[j..]` would have to be both above and equal to itself.
                let k = choose|k: int| j <= k < b.len() && b[k] == w;
                if k == j {
                    assert(b[j] == w);
                    if a[i] == w {
                        assert(lex_lt(a[i], a[i]));
                        lemma_lex_not_lt(a[i]);
                    }
                } else {
                    lemma_sorted_from(b, j, k);
                    if a[i] == w {
                        assert(b[k] == a[i]);
                        assert(!lex_lt(b[k], b[j]));
                        assert(lex_lt(a[i], b[j]));
                    }
                }
                assert(a[i] != w);
                lemma_mem_from_split(a, i, w);
            }
        }
    } else if lex_lt(b[j], a[i]) {
        assert(merge(a, b, i, j) == merge(a, b, i, j + 1));
        comm_12_complete(a, b, i, j + 1);
        assert forall|w: Word| (mem_from(a, i, w) && mem_from(b, j, w)) implies mem_from(
            merge(a, b, i, j),
            0,
            w,
        ) by {
            if mem_from(a, i, w) && mem_from(b, j, w) {
                let k = choose|k: int| i <= k < a.len() && a[k] == w;
                if k == i {
                    assert(a[i] == w);
                    if b[j] == w {
                        assert(lex_lt(b[j], b[j]));
                        lemma_lex_not_lt(b[j]);
                    }
                } else {
                    lemma_sorted_from(a, i, k);
                    if b[j] == w {
                        assert(a[k] == b[j]);
                        assert(!lex_lt(a[k], a[i]));
                        assert(lex_lt(b[j], a[i]));
                    }
                }
                assert(b[j] != w);
                lemma_mem_from_split(b, j, w);
            }
        }
    } else {
        assert(merge(a, b, i, j) == seq![a[i]] + merge(a, b, i + 1, j + 1));
        lemma_lex_trichotomy(a[i], b[j]);
        assert(a[i] == b[j]);
        comm_12_complete(a, b, i + 1, j + 1);
        assert forall|w: Word| (mem_from(a, i, w) && mem_from(b, j, w)) implies mem_from(
            merge(a, b, i, j),
            0,
            w,
        ) by {
            if mem_from(a, i, w) && mem_from(b, j, w) {
                if w == a[i] {
                    lemma_mem_from_head(seq![a[i]] + merge(a, b, i + 1, j + 1), 0);
                    assert((seq![a[i]] + merge(a, b, i + 1, j + 1))[0] == a[i]);
                } else {
                    lemma_mem_from_split(a, i, w);
                    lemma_mem_from_split(b, j, w);
                    lemma_mem_from_push(a[i], merge(a, b, i + 1, j + 1), w);
                }
            }
        }
    }
}

/// **d-F4-4, the general `comm -12` law.** For two sorted files — different
/// files, any common lines anywhere — the walk prints exactly the intersection:
/// a line is printed IF AND ONLY IF both files hold it. (`comm` prints a common
/// line once because the equality step advances both cursors; multiplicity is a
/// counting claim, not this one.)
pub proof fn comm_12_is_the_intersection(a: Seq<Word>, b: Seq<Word>)
    requires
        sorted(a),
        sorted(b),
    ensures
        forall|w: Word| mem_from(merge(a, b, 0, 0), 0, w) <==> (mem_from(a, 0, w)
            && mem_from(b, 0, w)),
{
    comm_12_only_common(a, b, 0, 0);
    comm_12_complete(a, b, 0, 0);
}

/// pin: two files sharing their middle lines print those lines, in order.
pub proof fn pin_comm_shared_middle_lines()
    ensures
        merge(
            seq![seq![65int], seq![66int], seq![67int]],
            seq![seq![66int], seq![67int], seq![68int]],
            0,
            0,
        ) == seq![seq![66int], seq![67int]],
{
    assert(merge(
        seq![seq![65int], seq![66int], seq![67int]],
        seq![seq![66int], seq![67int], seq![68int]],
        0,
        0,
    ) == seq![seq![66int], seq![67int]]) by (compute);
}

/// pin: two files with no line in common print nothing — the law is not
/// "prints whatever the first file has".
pub proof fn pin_comm_disjoint_files_are_silent()
    ensures
        merge(
            seq![seq![65int], seq![67int]],
            seq![seq![66int], seq![68int]],
            0,
            0,
        ) == Seq::<Word>::empty(),
{
    assert(merge(seq![seq![65int], seq![67int]], seq![seq![66int], seq![68int]], 0, 0)
        == Seq::<Word>::empty()) by (compute);
}

/// pin: a common PREFIX line is found even though the second file continues.
pub proof fn pin_comm_common_prefix_line()
    ensures
        merge(seq![seq![65int]], seq![seq![65int], seq![66int]], 0, 0) == seq![seq![65int]],
{
    assert(merge(seq![seq![65int]], seq![seq![65int], seq![66int]], 0, 0)
        == seq![seq![65int]]) by (compute);
}

/// pin: an exhausted cursor stops the walk, whatever the other file still holds.
pub proof fn pin_comm_exhausted_cursor_stops(a: Seq<Word>, b: Seq<Word>, i: int, j: int)
    requires
        i >= a.len(),
    ensures
        merge(a, b, i, j) == Seq::<Word>::empty(),
{
    reveal(merge);
}

// ────────────────────────────────────── §3  `diff F1 F2 [> OUT]` ──────────

/// The emitted DP table: `dp[i][j]` is the LCS length of the prefixes
/// `a[0..i]` and `b[0..j]`, exactly as the fold's nested loop fills it (the
/// `>` in `($__dp[$__i][$__j+1] > $__dp[$__i+1][$__j]) ? … : …` only picks a
/// tie-break for the same value).
pub open spec fn lcs(a: Seq<Word>, b: Seq<Word>, i: int, j: int) -> int
    decreases i + j,
{
    if i <= 0 || j <= 0 {
        0
    } else if a[i - 1] == b[j - 1] {
        lcs(a, b, i - 1, j - 1) + 1
    } else if lcs(a, b, i - 1, j) >= lcs(a, b, i, j - 1) {
        lcs(a, b, i - 1, j)
    } else {
        lcs(a, b, i, j - 1)
    }
}

/// The emit loop's control flow over the backtrack: a prefix match prints
/// nothing and moves both cursors; any other step starts a hunk, and the two
/// tail loops emit the leftovers.
pub open spec fn prints_any(a: Seq<Word>, b: Seq<Word>, i: int, j: int) -> bool
    decreases i + j,
{
    if i <= 0 || j <= 0 {
        i > 0 || j > 0
    } else if a[i - 1] == b[j - 1] {
        prints_any(a, b, i - 1, j - 1)
    } else {
        true
    }
}

/// On equal files the backtrack only ever takes the match branch: every step
/// consumes one line of each side and prints nothing, down to `(0, 0)`.
pub proof fn lemma_prints_identical(a: Seq<Word>, i: int)
    requires
        0 <= i <= a.len(),
    ensures
        prints_any(a, a, i, i) == false,
    decreases i,
{
    if i <= 0 {
    } else {
        lemma_prints_identical(a, i - 1);
    }
}

/// The DP diagonal on equal files: `dp[i][i] = i`, which is why the walk's
/// `$__a[$__i] eq $__b[$__j]` test is true at every step.
pub proof fn lemma_lcs_identical(a: Seq<Word>, i: int)
    requires
        0 <= i <= a.len(),
    ensures
        lcs(a, a, i, i) == i,
    decreases i,
{
    if i <= 0 {
    } else {
        lemma_lcs_identical(a, i - 1);
    }
}

/// **The diff law's forward half (d-F4-5).** `diff F F` prints nothing: with
/// both sides equal, the emit loop's only reachable branch is the prefix match,
/// and the DP diagonal is full, so no hunk is ever opened. The converse — that
/// a change always prints — is `diff_prints_iff_the_files_differ` (d-F4-5b)
/// below; the byte-level hunk TEXT stays out of model (the renderer's, not the
/// walk's).
pub proof fn diff_identical_inputs_are_silent(a: Seq<Word>)
    ensures
        prints_any(a, a, a.len() as int, a.len() as int) == false,
        lcs(a, a, a.len() as int, a.len() as int) == a.len() as int,
{
    lemma_prints_identical(a, a.len() as int);
    lemma_lcs_identical(a, a.len() as int);
}

/// **The converse's engine (d-F4-5b).** A walk that prints nothing can only
/// have taken prefix-match branches: each consumes one line of EACH side, so
/// silence leaves the cursors equal and the remaining prefixes elementwise
/// equal. This is the invariant the earlier revision of this file recorded as
/// missing ("needs an invariant relating the backtrack's cursors to prefix
/// equality"): `prints_any` is the emit loop's own control flow, and the
/// conclusion is about the INPUTS, so the two sides are independent.
proof fn lemma_silent_walk_matches(a: Seq<Word>, b: Seq<Word>, i: int, j: int)
    requires
        0 <= i <= a.len(),
        0 <= j <= b.len(),
        !prints_any(a, b, i, j),
    ensures
        i == j,
        forall|k: int| 0 <= k < i ==> #[trigger] a[k] == b[k],
    decreases i + j,
{
    reveal(prints_any);
    if i <= 0 || j <= 0 {
        // the two tail loops print every leftover, so silence forces both
        // cursors at 0
        assert(i == 0);
        assert(j == 0);
    } else if a[i - 1] == b[j - 1] {
        lemma_silent_walk_matches(a, b, i - 1, j - 1);
        assert(i - 1 == j - 1);
        assert(i == j);
        assert forall|k: int| 0 <= k < i implies #[trigger] a[k] == b[k] by {
            if k < i - 1 {
            } else {
                assert(k == i - 1);
                assert(k == j - 1);
            }
        }
    } else {
        // the mismatch branch sets `true`: a silent walk cannot be here
        assert(false);
    }
}

/// **The diff law, both directions (d-F4-5b).** `diff` prints exactly when the
/// files differ: an unchanged pair is silent (d-F4-5, the forward direction,
/// from the DP diagonal) and any change prints something (the converse, from
/// the cursor invariant above). Stated over the emit loop's own control flow,
/// with the semantic side being sequence equality.
pub proof fn diff_prints_iff_the_files_differ(a: Seq<Word>, b: Seq<Word>)
    ensures
        prints_any(a, b, a.len() as int, b.len() as int) == (a != b),
{
    if a == b {
        lemma_prints_identical(a, a.len() as int);
    } else if !prints_any(a, b, a.len() as int, b.len() as int) {
        lemma_silent_walk_matches(a, b, a.len() as int, b.len() as int);
        assert(a =~= b);
    }
}

// pins for d-F4-5b: the two ways a change can print (a differing line, a
// longer side) and the two ways it must stay silent (equal files).
pub proof fn pin_diff_changed_line_prints()
    ensures
        prints_any(seq![seq![65int]], seq![seq![66int]], 1, 1),
{
    assert(prints_any(seq![seq![65int]], seq![seq![66int]], 1, 1)) by (compute);
}

pub proof fn pin_diff_appended_line_prints()
    ensures
        prints_any(seq![seq![65int]], seq![seq![65int], seq![66int]], 1, 2),
{
    assert(prints_any(seq![seq![65int]], seq![seq![65int], seq![66int]], 1, 2)) by (compute);
}

pub proof fn pin_diff_truncated_file_prints()
    ensures
        prints_any(seq![seq![65int], seq![66int]], seq![seq![65int]], 2, 1),
{
    assert(prints_any(seq![seq![65int], seq![66int]], seq![seq![65int]], 2, 1)) by (compute);
}

pub proof fn pin_diff_reordered_lines_print()
    ensures
        prints_any(seq![seq![66int], seq![65int]], seq![seq![65int], seq![66int]], 2, 2),
{
    // the pair really is a change, so the law's other direction applies to it
    assert(prints_any(seq![seq![66int], seq![65int]], seq![seq![65int], seq![66int]], 2, 2))
        by (compute);
}

pub proof fn pin_diff_equal_files_are_silent()
    ensures
        !prints_any(seq![seq![65int], seq![66int]], seq![seq![65int], seq![66int]], 2, 2),
{
    diff_prints_iff_the_files_differ(
        seq![seq![65int], seq![66int]],
        seq![seq![65int], seq![66int]],
    );
}

// ────────────────────────────────────────────────── §4  pins ──────────────

/// pin: the `-12` walk of two files that both hold the line `A` prints it once.
pub proof fn pin_comm_one_line_each()
    ensures
        merge(seq![seq![65int]], seq![seq![65int]], 0, 0) == seq![seq![65int]],
{
    assert(merge(seq![seq![65int]], seq![seq![65int]], 0, 0) == seq![seq![65int]]) by (compute);
}

/// pin: a duplicate in the first file still prints once — the double advance.
pub proof fn pin_comm_duplicate_prints_once()
    ensures
        merge(seq![seq![65int], seq![65int]], seq![seq![65int]], 0, 0) == seq![seq![65int]],
{
    assert(merge(seq![seq![65int], seq![65int]], seq![seq![65int]], 0, 0)
        == seq![seq![65int]]) by (compute);
}

/// pin: a differing first line opens a hunk — the law is not "always silent".
pub proof fn pin_diff_of_differing_files_prints()
    ensures
        prints_any(seq![seq![65int]], seq![seq![66int]], 1, 1),
        prints_any(seq![seq![65int]], seq![seq![65int], seq![66int]], 1, 2),
        !prints_any(seq![seq![65int]], seq![seq![65int]], 1, 1),
{
    assert(prints_any(seq![seq![65int]], seq![seq![66int]], 1, 1)) by (compute);
    assert(prints_any(seq![seq![65int]], seq![seq![65int], seq![66int]], 1, 2)) by (compute);
    assert(!prints_any(seq![seq![65int]], seq![seq![65int]], 1, 1)) by (compute);
}

/// pin: one appended xargs word is the shell's argv join (the general law's
/// one-step instance).
pub proof fn pin_xargs_appends_one_word()
    ensures
        join_at(seq![seq![65int]].push(seq![66int]), 32, 0) == seq![65int, 32int, 66int],
{
    xargs_appends_the_input_word(seq![seq![65int]], seq![66int], 0);
    assert(join_at(seq![seq![65int]], 32, 0) == seq![65int]) by (compute);
}

/// pin: the fold's own separator is what a one-word echo writes.
pub proof fn pin_one_word_echo_is_the_word_plus_newline()
    ensures
        echo_bytes(seq![seq![65int]]) == seq![65int, 10int],
{
    assert(echo_bytes(seq![seq![65int]]) == seq![65int, 10int]) by (compute);
}

// ───────────────────────────────────────────── §5  `sort` ─────────────────
//
// `slurp_op`'s `sort` branch (shir_native_stmt.rs) emits `@lines = sort @lines;`
// for the plain form, and the pass re-emits the lines with `join("\n")` plus the
// trailing newline. The Perl code sorts by string comparison, i.e. `cmp`.
//
// The SORTED-PERMUTATION law is stated over two models that are written apart
// from each other and from the emitted text:
//   * `pass_sort` is an insertion sort (`ins` into a sorted prefix), the shape
//     the law is proved about;
//   * `sorted` is the ordering predicate (adjacent pairs non-descending) and
//     `cnt` is the multiset count of a line, both defined as their own
//     recursions. Neither is derived from `pass_sort`.
// `sort_is_a_sorted_permutation` then says: the output is ordered, and every
// line's multiplicity is unchanged. Dropping the "insert keeps the count" step
// or the "insert preserves order" step turns it red (see the mutant table in
// `shir_native_pipelines_sync.txt`).
//
// The FLAGS are proved in §7 (`-n`, `-r` and the glued `-nr`): the numeric key,
// the reverse step and the flag decoder all have their own models there.
// `-u`/`-k`/`-t` stay refused by the fold itself; `-h` and the float spellings
// bound §7's integer fragment (d-F4-3c) and are modelled in §9, which proves the
// same ordered-permutation law for `human_size`'s key and for the exact decimal
// value of the float and exponent spellings.
//
// REVIEWED 2026-11-28 (fresh read, nothing weakened). The law's two sides are
// independent: `sorted`/`cnt` are recursions over `lex_lt` and index equality
// that never mention `ins`/`pass_sort`; §7's `asc_key`/`desc_key`/`desc_lex`
// are index-quantified predicates over `num_key`/`lex_lt`, and `num_key` is
// built from `all_digits`/`digits_acc`, not from `ins_key`; §6's
// `any_missing`/`ls_rc`/`prints_echo` never mention `scan_rc`. One boundary is
// stated rather than implied: `ins_key` READS `num_key`, so the law proves that
// the insertion orders by that key — that the emitted `sort_by` comparator
// implements `num_key` is the model's fidelity claim (`digits_line_key`,
// `non_number_key_is_zero`), not something restated here. Trims made after the
// review: `lemma_sorted_fold` was dead (defined, never called) and is gone, the
// `lemma_skip_len2` wrapper is inlined into `lemma_skip_len`, and duplicate
// `reveal`s / an assert already implied by the line above it are dropped. The
// ten mutants that run through the trimmed code were re-measured and are still
// rejected (M12-M19, M23, M26 in the manifest's table).

/// Ordered: no adjacent pair descends. This is the *semantic* ordering model.
pub open spec fn sorted(ys: Seq<Word>) -> bool
    decreases ys.len(),
{
    if ys.len() <= 1 {
        true
    } else {
        !lex_lt(ys[1], ys[0]) && sorted(ys.skip(1))
    }
}

/// Insertion of one line into a sorted list — the pass side's step.
pub open spec fn ins(x: Word, ys: Seq<Word>) -> Seq<Word>
    decreases ys.len(),
{
    if ys.len() == 0 {
        seq![x]
    } else if lex_lt(x, ys[0]) {
        seq![x] + ys
    } else {
        seq![ys[0]] + ins(x, ys.skip(1))
    }
}

/// The whole sort as the fold performs it: insert the head into the sorted tail.
pub open spec fn pass_sort(xs: Seq<Word>) -> Seq<Word>
    decreases xs.len(),
{
    if xs.len() == 0 {
        Seq::empty()
    } else {
        ins(xs[0], pass_sort(xs.skip(1)))
    }
}

/// How many copies of the line `x` the list holds, by index (so the recursion
/// does not need a `skip` rewrite). This is the multiset model.
pub open spec fn cnt_at(x: Word, ys: Seq<Word>, i: int) -> int
    decreases ys.len() - i,
{
    if i >= ys.len() as int {
        0int
    } else {
        (if ys[i] == x { 1int } else { 0int }) + cnt_at(x, ys, i + 1)
    }
}

pub open spec fn cnt(x: Word, ys: Seq<Word>) -> int {
    cnt_at(x, ys, 0)
}

proof fn lemma_cons_zero(x: Word, ys: Seq<Word>)
    ensures
        (seq![x] + ys)[0] == x,
{
}

proof fn lemma_cons_index(x: Word, ys: Seq<Word>, i: int)
    requires
        0 <= i < ys.len(),
    ensures
        (seq![x] + ys)[i + 1] == ys[i],
{
}

proof fn lemma_skip_cons(x: Word, ys: Seq<Word>)
    ensures
        (seq![x] + ys).skip(1) == ys,
{
    assert((seq![x] + ys).skip(1) =~= ys);
}

proof fn lemma_skip_len(ys: Seq<Word>)
    requires
        ys.len() >= 1,
    ensures
        ys.skip(1).len() == ys.len() - 1,
{
}

proof fn lemma_skip_index(ys: Seq<Word>, i: int)
    requires
        ys.len() >= 2,
        0 <= i < ys.len() - 1,
    ensures
        ys.skip(1)[i] == ys[i + 1],
{
}

proof fn lemma_lex_asym(x: Word, y: Word)
    requires
        lex_lt(x, y),
    ensures
        !lex_lt(y, x),
    decreases x.len(),
{
    reveal(lex_lt);
    if x.len() == 0 {
    } else if y.len() == 0 {
    } else if x[0] != y[0] {
    } else {
        lemma_lex_asym(x.skip(1), y.skip(1));
    }
}

/// Unfolding `sorted` for the assumption direction (the function is recursive,
/// so it is opaque until revealed — this is the lemma that makes it usable).
proof fn lemma_sorted_unfold(ys: Seq<Word>)
    ensures
        sorted(ys) == (ys.len() <= 1 || (!lex_lt(ys[1], ys[0]) && sorted(ys.skip(1)))),
{
    reveal(sorted);
}

/// Prepending a line that is not greater than the head keeps the list sorted.
proof fn lemma_sorted_cons(a: Word, rest: Seq<Word>)
    requires
        sorted(rest),
        rest.len() == 0 || !lex_lt(rest[0], a),
    ensures
        sorted(seq![a] + rest),
{
    if rest.len() == 0 {
        assert((seq![a] + rest).len() == 1);
        lemma_sorted_unfold(seq![a] + rest);
    } else {
        assert((seq![a] + rest).len() == rest.len() + 1);
        lemma_cons_zero(a, rest);
        lemma_cons_index(a, rest, 0);
        lemma_skip_cons(a, rest);
        assert((seq![a] + rest)[0] == a);
        assert((seq![a] + rest)[1] == rest[0]);
        assert((seq![a] + rest).skip(1) == rest);
        assert(!lex_lt((seq![a] + rest)[1], a));
        assert(sorted((seq![a] + rest).skip(1)));
        assert(!lex_lt((seq![a] + rest)[1], (seq![a] + rest)[0]));
        lemma_sorted_unfold(seq![a] + rest);
    }
}

proof fn lemma_sorted_tail(ys: Seq<Word>)
    requires
        sorted(ys),
        ys.len() >= 2,
    ensures
        sorted(ys.skip(1)),
{
    lemma_sorted_unfold(ys);
}

proof fn lemma_sorted_two(a: Word, b: Word)
    requires
        !lex_lt(b, a),
    ensures
        sorted(seq![a, b]),
{
    assert(seq![a, b].len() == 2);
    assert(seq![a, b][0] == a);
    assert(seq![a, b][1] == b);
    assert(seq![a, b].skip(1) =~= seq![b]);
    lemma_sorted_unfold(seq![b]);
    lemma_sorted_unfold(seq![a, b]);
}

proof fn lemma_ins_head(x: Word, ys: Seq<Word>)
    requires
        ys.len() >= 1,
    ensures
        ins(x, ys)[0] == x || ins(x, ys)[0] == ys[0],
{
    reveal(ins);
    if lex_lt(x, ys[0]) {
        lemma_cons_zero(x, ys);
    } else {
        assert(ins(x, ys) == seq![ys[0]] + ins(x, ys.skip(1)));
        lemma_cons_zero(ys[0], ins(x, ys.skip(1)));
    }
}

/// The insertion step preserves the ordering.
proof fn lemma_ins_sorted(x: Word, ys: Seq<Word>)
    requires
        sorted(ys),
    ensures
        sorted(ins(x, ys)),
    decreases ys.len(),
{
    reveal(ins);
    if ys.len() == 0 {
        assert(ins(x, ys) == seq![x]);
        assert(ins(x, ys).len() == 1);
        lemma_sorted_unfold(ins(x, ys));
    } else if lex_lt(x, ys[0]) {
        lemma_lex_asym(x, ys[0]);
        assert(ins(x, ys) == seq![x] + ys);
        lemma_sorted_cons(x, ys);
    } else if ys.len() == 1 {
        assert(ys.skip(1).len() == 0);
        assert(ins(x, ys.skip(1)) == seq![x]);
        assert(seq![ys[0]] + seq![x] =~= seq![ys[0], x]);
        assert(ins(x, ys) == seq![ys[0], x]);
        lemma_sorted_two(ys[0], x);
    } else {
        lemma_sorted_tail(ys);
        lemma_ins_sorted(x, ys.skip(1));
        let rest = ins(x, ys.skip(1));
        assert(ins(x, ys) == seq![ys[0]] + rest);
        assert(!lex_lt(x, ys[0]));
        lemma_ins_head(x, ys.skip(1));
        lemma_skip_index(ys, 0);
        lemma_sorted_cons(ys[0], rest);
    }
}

proof fn lemma_cnt_at_cons_tail(x: Word, y: Word, ys: Seq<Word>, k: int)
    requires
        k >= 0,
    ensures
        cnt_at(x, seq![y] + ys, k + 1) == cnt_at(x, ys, k),
    decreases ys.len() + 2 - k,
{
    reveal(cnt_at);
    if k >= ys.len() as int {
        assert(k + 1 >= (seq![y] + ys).len());
    } else {
        lemma_cons_index(y, ys, k);
        lemma_cnt_at_cons_tail(x, y, ys, k + 1);
    }
}

proof fn lemma_cnt_cons(x: Word, y: Word, ys: Seq<Word>)
    ensures
        cnt(x, seq![y] + ys) == (if y == x { 1int } else { 0int }) + cnt(x, ys),
{
    reveal(cnt);
    lemma_cons_zero(y, ys);
    lemma_cnt_at_cons_tail(x, y, ys, 0);
}

proof fn lemma_cnt_skip_at(x: Word, ys: Seq<Word>, k: int)
    requires
        1 <= k <= ys.len(),
    ensures
        cnt_at(x, ys, k) == cnt_at(x, ys.skip(1), k - 1),
    decreases ys.len() - k,
{
    reveal(cnt_at);
    if k >= ys.len() as int {
        lemma_skip_len(ys);
        assert(cnt_at(x, ys, k) == 0);
        assert(cnt_at(x, ys.skip(1), k - 1) == 0);
    } else {
        lemma_skip_index(ys, k - 1);
        lemma_cnt_skip_at(x, ys, k + 1);
    }
}

proof fn lemma_cnt_peel(x: Word, ys: Seq<Word>)
    requires
        ys.len() >= 1,
    ensures
        cnt(x, ys) == (if ys[0] == x { 1int } else { 0int }) + cnt(x, ys.skip(1)),
{
    reveal(cnt);
    lemma_cnt_skip_at(x, ys, 1);
}

/// The insertion step preserves every line's multiplicity.
proof fn lemma_ins_cnt(x: Word, y: Word, ys: Seq<Word>)
    ensures
        cnt(x, ins(y, ys)) == cnt(x, ys) + (if x == y { 1int } else { 0int }),
    decreases ys.len(),
{
    reveal(ins);
    reveal(cnt);
    if ys.len() == 0 {
        lemma_cnt_cons(x, y, Seq::<Word>::empty());
    } else if lex_lt(y, ys[0]) {
        lemma_cnt_cons(x, y, ys);
    } else {
        lemma_cnt_cons(x, ys[0], ins(y, ys.skip(1)));
        lemma_ins_cnt(x, y, ys.skip(1));
        lemma_cnt_peel(x, ys);
    }
}

proof fn lemma_sort_sorted(xs: Seq<Word>)
    ensures
        sorted(pass_sort(xs)),
    decreases xs.len(),
{
    reveal(pass_sort);
    if xs.len() == 0 {
        assert(pass_sort(xs).len() == 0);
        lemma_sorted_unfold(pass_sort(xs));
    } else {
        lemma_sort_sorted(xs.skip(1));
        lemma_ins_sorted(xs[0], pass_sort(xs.skip(1)));
    }
}

proof fn lemma_sort_cnt(x: Word, xs: Seq<Word>)
    ensures
        cnt(x, pass_sort(xs)) == cnt(x, xs),
    decreases xs.len(),
{
    reveal(pass_sort);
    if xs.len() == 0 {
    } else {
        lemma_sort_cnt(x, xs.skip(1));
        lemma_ins_cnt(x, xs[0], pass_sort(xs.skip(1)));
        lemma_cnt_peel(x, xs);
    }
}

/// **The sort law.** The emitted `sort @lines` output is ordered and holds
/// exactly the input's lines with exactly the input's multiplicities — a sorted
/// permutation of the input, over models (`sorted`, `cnt`) defined apart from
/// `ins`/`pass_sort`.
pub proof fn sort_is_a_sorted_permutation(xs: Seq<Word>)
    ensures
        sorted(pass_sort(xs)),
        forall|x: Word| #[trigger] cnt(x, pass_sort(xs)) == cnt(x, xs),
{
    lemma_sort_sorted(xs);
    assert forall|x: Word| #[trigger] cnt(x, pass_sort(xs)) == cnt(x, xs) by {
        lemma_sort_cnt(x, xs);
    }
}

// ──────────────────────────────────────── §6  `ls` and `|| echo` ──────────
//
// `native_ls_stmt` emits, per operand: `if (!-e $p) { $__ls_rc = 2; }` inside a
// loop over the paths, then `$__rc = $__ls_rc ? 2 : 0;` and the pipeline's
// `|| echo` printing when `$__rc` is non-zero. The law below fixes the wiring:
// the fallback prints exactly when some operand was missing, and the status is 2
// in that case and 0 otherwise.
//
// Two recursions, written apart:
//   * `scan_rc` is the emitted accumulator loop (`bad` is the running flag);
//   * `any_missing` is the semantic OR-fold over the operand list, its own
//     function; `ls_rc` maps that to a status and `prints_echo` is the pipeline's
//     `if ($rc) { print ... }` guard.
// The pin pair below keeps it non-vacuous: a list with a missing operand prints,
// an all-present list stays silent.

/// The list the `ls` fold prints: `true` = the operand exists.
pub type Present = Seq<bool>;

/// Pass side: the emitted loop's status accumulator, in index form.
pub open spec fn scan_rc(present: Present, bad: bool, i: int) -> int
    decreases present.len() - i,
{
    if i >= present.len() as int {
        if bad { 2int } else { 0int }
    } else {
        scan_rc(present, bad || !present[i], i + 1)
    }
}

/// Semantic side: is some operand missing? Its own OR-fold.
pub open spec fn any_missing(present: Present, i: int) -> bool
    decreases present.len() - i,
{
    if i >= present.len() as int {
        false
    } else {
        !present[i] || any_missing(present, i + 1)
    }
}

/// The status the listing command reports to the pipeline.
pub open spec fn ls_rc(present: Present) -> int {
    if any_missing(present, 0) { 2int } else { 0int }
}

/// The emitted `if ($__rc) { print ECHO }` guard of `|| echo`.
pub open spec fn prints_echo(rc: int) -> bool {
    rc != 0
}

proof fn lemma_scan_unfold(present: Present, bad: bool, i: int)
    ensures
        scan_rc(present, bad, i) == (if i >= present.len() as int {
            if bad { 2int } else { 0int }
        } else {
            scan_rc(present, bad || !present[i], i + 1)
        }),
{
    reveal(scan_rc);
}

proof fn lemma_any_unfold(present: Present, i: int)
    ensures
        any_missing(present, i) == (if i >= present.len() as int {
            false
        } else {
            !present[i] || any_missing(present, i + 1)
        }),
{
    reveal(any_missing);
}

/// The accumulator loop reports 2 exactly when the running flag or a missing
/// operand says so.
pub proof fn lemma_scan_is_status(present: Present, bad: bool, i: int)
    requires
        0 <= i <= present.len(),
    ensures
        scan_rc(present, bad, i) == (if bad || any_missing(present, i) { 2int } else { 0int }),
    decreases present.len() - i,
{
    lemma_scan_unfold(present, bad, i);
    lemma_any_unfold(present, i);
    if i >= present.len() as int {
    } else {
        lemma_scan_is_status(present, bad || !present[i], i + 1);
    }
}

/// The emitted loop's status equals the semantic status.
pub proof fn lemma_ls_rc_matches(present: Present)
    ensures
        scan_rc(present, false, 0) == ls_rc(present),
{
    lemma_scan_is_status(present, false, 0);
    reveal(ls_rc);
}

/// **The `ls` fallback law.** `|| echo` prints exactly when an operand was
/// missing — the status wiring, stated against `any_missing`, not against the
/// loop's own accumulator.
pub proof fn ls_fallback_prints_iff_missing(present: Present)
    ensures
        prints_echo(scan_rc(present, false, 0)) <==> any_missing(present, 0),
{
    lemma_scan_is_status(present, false, 0);
    reveal(prints_echo);
}

// pins: the sort law is non-vacuous on a concrete two-line file, and the
// multiset half really counts duplicates.
pub proof fn pin_sort_sorted_permutation()
    ensures
        sorted(pass_sort(seq![seq![66int], seq![65int]])),
        pass_sort(seq![seq![66int], seq![65int]]) == seq![seq![65int], seq![66int]],
{
    sort_is_a_sorted_permutation(seq![seq![66int], seq![65int]]);
    assert(pass_sort(seq![seq![66int], seq![65int]]) == seq![seq![65int], seq![66int]])
        by (compute);
}

pub proof fn pin_sort_keeps_duplicates()
    ensures
        pass_sort(seq![seq![66int], seq![65int], seq![66int]])
            == seq![seq![65int], seq![66int], seq![66int]],
        cnt(seq![66int], pass_sort(seq![seq![66int], seq![65int], seq![66int]])) == 2,
        cnt(seq![65int], pass_sort(seq![seq![66int], seq![65int], seq![66int]])) == 1,
{
    sort_is_a_sorted_permutation(seq![seq![66int], seq![65int], seq![66int]]);
    assert(pass_sort(seq![seq![66int], seq![65int], seq![66int]])
        == seq![seq![65int], seq![66int], seq![66int]]) by (compute);
    assert(cnt(seq![66int], seq![seq![65int], seq![66int], seq![66int]]) == 2) by (compute);
    assert(cnt(seq![65int], seq![seq![65int], seq![66int], seq![66int]]) == 1) by (compute);
}

// pins: the `ls || echo` wiring prints on a missing operand and stays silent
// on an all-present list.
pub proof fn pin_ls_missing_operand_prints()
    ensures
        ls_rc(seq![true, false]) == 2int,
        prints_echo(scan_rc(seq![true, false], false, 0)),
{
    lemma_ls_rc_matches(seq![true, false]);
    assert(any_missing(seq![true, false], 0)) by (compute);
    assert(ls_rc(seq![true, false]) == 2) by (compute);
    reveal(prints_echo);
}

pub proof fn pin_ls_all_present_silent()
    ensures
        ls_rc(seq![true, true]) == 0int,
        !prints_echo(scan_rc(seq![true, true], false, 0)),
{
    lemma_ls_rc_matches(seq![true, true]);
    assert(!any_missing(seq![true, true], 0)) by (compute);
    assert(ls_rc(seq![true, true]) == 0) by (compute);
    reveal(prints_echo);
}


// ────────────────────────── §7  `sort -n` / `sort -r` (d-F4-3b) ──────────
//
// `native_sort_stmt` reads the consumer's flag words: `-n` (numeric key), `-h`
// (human key), `-r` (reverse) and the glued spellings `-nr`/`-rn`/`-hr`/`-rh`;
// any other word makes the fold REFUSE (the shell-out stays). With no flag the
// pass sorts bytewise (`cmp`), with `-n` it sorts on `parse::<f64>()` with
// `unwrap_or(0.0)` for a line that does not parse, and `-r` calls
// `lines.reverse()` on the sorted vector.
//
// The pass-side models are written in the pass's own shape:
//   * `ins_key`/`pass_sort_n` — the numeric insertion sort; a line goes in
//     before the first line whose key is at least its own, which is what keeps
//     equal keys in input order (the emitted `sort_by` is stable, and the head
//     is inserted into a sorted tail, so `>` here would reverse ties — the
//     stability pin below is what caught that);
//   * `rev` — the `lines.reverse()` step, as a `push` recursion.
// The SEMANTIC models are written apart from those and from the emitted text:
//   * `num_key` — the value of a signed decimal-integer line, and 0 for a line
//     that is not one (`unwrap_or(0.0)`), built from `is_int_lit`/`digits_val`;
//   * `asc_key`/`desc_key` — no adjacent pair of lines has keys that ascend /
//     descend, quantified over all adjacent indices;
//   * `desc_lex` — the same for byte order (`-r` alone);
//   * `cnt` — the multiset model of §5, reused for the permutation half.
// `decode_flags` models the flag loop itself, including its refusal.
//
// NOT modelled HERE, stated rather than implied (d-F4-3c) — §9 covers the
// first two bullets with its own key and its own law:
//   * fractional and exponent spellings (`1.5`, `1e3`): `num_key` is the integer
//     fragment only, so THIS law is about integer lines;
//   * `-h`'s `human_size` key: §7 does not model it;
//   * `-u` (uniquify) and `-k`/`-t` (key selection) are refused by the fold and
//     so are outside every law here.

/// Every byte of `w` from `i` on is an ASCII digit.
pub open spec fn all_digits(w: Word, i: int) -> bool
    decreases w.len() - i,
{
    if i >= w.len() as int {
        true
    } else {
        48 <= w[i] && w[i] <= 57 && all_digits(w, i + 1)
    }
}

/// A left fold over those digits: `acc * 10 + digit` per byte, most
/// significant byte first.
pub open spec fn digits_acc(w: Word, i: int, acc: int) -> int
    decreases w.len() - i,
{
    if i >= w.len() as int {
        acc
    } else {
        digits_acc(w, i + 1, acc * 10int + (w[i] - 48int))
    }
}

/// The value of the digits of `w` from `i` on.
pub open spec fn digits_val(w: Word, i: int) -> int {
    digits_acc(w, i, 0int)
}

/// What `parse::<f64>()` accepts on the integer fragment: an optional `-` and
/// at least one digit.
pub open spec fn is_int_lit(w: Word) -> bool {
    (w.len() >= 1 && all_digits(w, 0))
        || (w.len() >= 2 && w[0] == 45int && all_digits(w, 1))
}

pub open spec fn key_signed(w: Word) -> int {
    if w.len() >= 2 && w[0] == 45int {
        -digits_val(w, 1)
    } else {
        digits_val(w, 0)
    }
}

/// **The numeric key.** `parse::<f64>()`'s value for an integer line, and 0 for
/// a line that does not parse (`unwrap_or(0.0)`). Nothing here is derived from
/// `ins_key`/`pass_sort_n`.
pub open spec fn num_key(w: Word) -> int {
    if is_int_lit(w) { key_signed(w) } else { 0int }
}

proof fn lemma_digits_nonneg(w: Word, i: int, acc: int)
    requires
        all_digits(w, i),
        acc >= 0,
    ensures
        0int <= digits_acc(w, i, acc),
    decreases w.len() - i,
{
    reveal(digits_acc);
    reveal(all_digits);
    if i >= w.len() as int {
    } else {
        lemma_digits_nonneg(w, i + 1, acc * 10int + (w[i] - 48int));
    }
}

/// A digit-only line's key is its value, and no line has a negative one.
pub proof fn digits_line_key(w: Word)
    requires
        w.len() >= 1,
        all_digits(w, 0),
    ensures
        num_key(w) == digits_val(w, 0),
        0int <= num_key(w),
{
    reveal(num_key);
    reveal(is_int_lit);
    reveal(key_signed);
    reveal(all_digits);
    assert(w[0] != 45int);
    reveal(digits_val);
    lemma_digits_nonneg(w, 0, 0int);
}

/// A line that is not a number reads as 0 — the `unwrap_or(0.0)` fallback.
pub proof fn non_number_key_is_zero(w: Word)
    requires
        !is_int_lit(w),
    ensures
        num_key(w) == 0int,
{
    reveal(num_key);
}

/// The numeric insertion step: insert before the first line whose key is at
/// least the inserted line's own. The head is inserted into an already-sorted
/// TAIL, so `>=` (not `>`) is what keeps equal keys in input order — a stable
/// sort; the emitted `sort_by` is stable too.
pub open spec fn ins_key(x: Word, ys: Seq<Word>) -> Seq<Word>
    decreases ys.len(),
{
    if ys.len() == 0 {
        seq![x]
    } else if num_key(ys[0]) >= num_key(x) {
        seq![x] + ys
    } else {
        seq![ys[0]] + ins_key(x, ys.skip(1))
    }
}

/// The whole numeric sort as the pass performs it.
pub open spec fn pass_sort_n(xs: Seq<Word>) -> Seq<Word>
    decreases xs.len(),
{
    if xs.len() == 0 {
        Seq::<Word>::empty()
    } else {
        ins_key(xs[0], pass_sort_n(xs.skip(1)))
    }
}

/// Semantic: no adjacent pair of lines has ascending keys.
pub open spec fn asc_key(ys: Seq<Word>) -> bool {
    forall|k: int| 0 <= k < ys.len() - 1 ==> #[trigger] num_key(ys[k]) <= num_key(ys[k + 1])
}

/// Semantic: no adjacent pair of lines has descending keys.
pub open spec fn desc_key(ys: Seq<Word>) -> bool {
    forall|k: int| 0 <= k < ys.len() - 1 ==> #[trigger] num_key(ys[k]) >= num_key(ys[k + 1])
}

/// Semantic: no adjacent pair of lines ascends in byte order.
pub open spec fn desc_lex(ys: Seq<Word>) -> bool {
    forall|k: int| 0 <= k < ys.len() - 1 ==> #[trigger] lex_lt(ys[k], ys[k + 1]) == false
}

/// The `lines.reverse()` step, as a `push` recursion.
pub open spec fn rev(ys: Seq<Word>) -> Seq<Word>
    decreases ys.len(),
{
    if ys.len() == 0 {
        Seq::<Word>::empty()
    } else {
        rev(ys.skip(1)).push(ys[0])
    }
}

/// The insertion step's head is the inserted line or the list's own head.
proof fn lemma_ins_key_head(x: Word, ys: Seq<Word>)
    requires
        ys.len() >= 1,
    ensures
        ins_key(x, ys)[0] == x || ins_key(x, ys)[0] == ys[0],
{
    reveal(ins_key);
    if num_key(ys[0]) >= num_key(x) {
        lemma_cons_zero(x, ys);
    } else {
        assert(ins_key(x, ys) == seq![ys[0]] + ins_key(x, ys.skip(1)));
        lemma_cons_zero(ys[0], ins_key(x, ys.skip(1)));
    }
}

proof fn lemma_asc_key_tail(ys: Seq<Word>)
    requires
        asc_key(ys),
        ys.len() >= 1,
    ensures
        asc_key(ys.skip(1)),
{
    lemma_skip_len(ys);
    assert forall|k: int|
        0 <= k < ys.skip(1).len() - 1
        implies #[trigger] num_key(ys.skip(1)[k]) <= num_key(ys.skip(1)[k + 1]) by {
        if 0 <= k < ys.skip(1).len() - 1 {
            lemma_skip_index(ys, k);
            lemma_skip_index(ys, k + 1);
        }
    }
}

/// The insertion step preserves the ordering.
proof fn lemma_ins_key_sorted(x: Word, ys: Seq<Word>)
    requires
        asc_key(ys),
    ensures
        asc_key(ins_key(x, ys)),
    decreases ys.len(),
{
    reveal(ins_key);
    if ys.len() == 0 {
        assert(ins_key(x, ys) == seq![x]);
        assert(asc_key(ins_key(x, ys)));
    } else if num_key(ys[0]) >= num_key(x) {
        let r = seq![x] + ys;
        assert(ins_key(x, ys) == r);
        assert(asc_key(r)) by {
            assert forall|k: int|
                0 <= k < r.len() - 1
                implies #[trigger] num_key(r[k]) <= num_key(r[k + 1]) by {
                if 0 <= k < r.len() - 1 {
                    if k == 0 {
                        lemma_cons_zero(x, ys);
                        lemma_cons_index(x, ys, 0);
                    } else {
                        lemma_cons_index(x, ys, k - 1);
                        lemma_cons_index(x, ys, k);
                    }
                }
            }
        }
    } else {
        let rest = ins_key(x, ys.skip(1));
        assert(ins_key(x, ys) == seq![ys[0]] + rest);
        lemma_asc_key_tail(ys);
        lemma_ins_key_sorted(x, ys.skip(1));
        let r = seq![ys[0]] + rest;
        assert(asc_key(r)) by {
            assert forall|k: int|
                0 <= k < r.len() - 1
                implies #[trigger] num_key(r[k]) <= num_key(r[k + 1]) by {
                if 0 <= k < r.len() - 1 {
                    if k == 0 {
                        lemma_cons_zero(ys[0], rest);
                        lemma_cons_index(ys[0], rest, 0);
                        if ys.len() == 1 {
                            lemma_skip_len(ys);
                            assert(ys.skip(1).len() == 0);
                            reveal(ins_key);
                            assert(rest == seq![x]);
                        } else {
                            lemma_ins_key_head(x, ys.skip(1));
                            if rest[0] == x {
                            } else {
                                lemma_skip_index(ys, 0);
                                assert(rest[0] == ys[1]);
                            }
                        }
                    } else {
                        lemma_cons_index(ys[0], rest, k - 1);
                        lemma_cons_index(ys[0], rest, k);
                        assert(num_key(rest[k - 1]) <= num_key(rest[k]));
                    }
                }
            }
        }
    }
}

/// The insertion step preserves every line's multiplicity.
proof fn lemma_ins_key_cnt(x: Word, y: Word, ys: Seq<Word>)
    ensures
        cnt(x, ins_key(y, ys)) == cnt(x, ys) + (if x == y { 1int } else { 0int }),
    decreases ys.len(),
{
    reveal(ins_key);
    reveal(cnt);
    if ys.len() == 0 {
        lemma_cnt_cons(x, y, Seq::<Word>::empty());
    } else if num_key(ys[0]) >= num_key(y) {
        lemma_cnt_cons(x, y, ys);
    } else {
        lemma_cnt_cons(x, ys[0], ins_key(y, ys.skip(1)));
        lemma_ins_key_cnt(x, y, ys.skip(1));
        lemma_cnt_peel(x, ys);
    }
}

proof fn lemma_sort_n_asc(xs: Seq<Word>)
    ensures
        asc_key(pass_sort_n(xs)),
    decreases xs.len(),
{
    reveal(pass_sort_n);
    if xs.len() == 0 {
        assert(pass_sort_n(xs).len() == 0);
        assert(asc_key(pass_sort_n(xs)));
    } else {
        lemma_sort_n_asc(xs.skip(1));
        lemma_ins_key_sorted(xs[0], pass_sort_n(xs.skip(1)));
    }
}

proof fn lemma_sort_n_cnt(x: Word, xs: Seq<Word>)
    ensures
        cnt(x, pass_sort_n(xs)) == cnt(x, xs),
    decreases xs.len(),
{
    reveal(pass_sort_n);
    if xs.len() == 0 {
    } else {
        lemma_sort_n_cnt(x, xs.skip(1));
        lemma_ins_key_cnt(x, xs[0], pass_sort_n(xs.skip(1)));
        lemma_cnt_peel(x, xs);
    }
}

/// **The `sort -n` law.** The numeric fold's output is ordered by the numeric
/// key and is a permutation of its input. `num_key`/`asc_key`/`cnt` are all
/// defined apart from `ins_key`/`pass_sort_n`.
pub proof fn sort_n_is_a_sorted_key_permutation(xs: Seq<Word>)
    ensures
        asc_key(pass_sort_n(xs)),
        forall|x: Word| #[trigger] cnt(x, pass_sort_n(xs)) == cnt(x, xs),
        pass_sort_n(xs).len() == xs.len(),
{
    lemma_sort_n_asc(xs);
    lemma_sort_n_len(xs);
    assert forall|x: Word| #[trigger] cnt(x, pass_sort_n(xs)) == cnt(x, xs) by {
        lemma_sort_n_cnt(x, xs);
    }
}

proof fn lemma_rev_len(ys: Seq<Word>)
    ensures
        rev(ys).len() == ys.len(),
    decreases ys.len(),
{
    reveal(rev);
    if ys.len() == 0 {
    } else {
        lemma_rev_len(ys.skip(1));
        lemma_skip_len(ys);
    }
}

/// The mirror-index fact: reversing a list maps index `i` to `len-1-i`.
proof fn lemma_rev_index(ys: Seq<Word>, i: int)
    requires
        0 <= i < ys.len(),
    ensures
        rev(ys)[i] == ys[ys.len() - 1 - i],
    decreases ys.len(),
{
    reveal(rev);
    lemma_rev_len(ys);
    if ys.len() == 1 {
        assert(rev(ys.skip(1)).len() == 0);
    } else {
        assert(rev(ys) == rev(ys.skip(1)).push(ys[0]));
        lemma_rev_len(ys.skip(1));
        lemma_skip_len(ys);
        if i < ys.len() - 1 {
            lemma_rev_index(ys.skip(1), i);
            lemma_skip_index(ys, ys.len() - 2 - i);
        }
    }
}

/// `push` adds one occurrence to the count, from any start index.
proof fn lemma_cnt_at_push(x: Word, ys: Seq<Word>, y: Word, k: int)
    requires
        0 <= k <= ys.len(),
    ensures
        cnt_at(x, ys.push(y), k) == cnt_at(x, ys, k) + (if y == x { 1int } else { 0int }),
    decreases ys.len() - k,
{
    reveal(cnt_at);
    if k >= ys.len() as int {
        assert(k == ys.len() as int);
        assert(ys.push(y).len() == ys.len() + 1);
        assert(ys.push(y)[k] == y);
        assert(k + 1 >= ys.push(y).len() as int);
        assert(cnt_at(x, ys.push(y), k + 1) == 0int);
        assert(cnt_at(x, ys, k) == 0int);
    } else {
        assert(ys.push(y).len() == ys.len() + 1);
        assert(ys.push(y)[k] == ys[k]);
        lemma_cnt_at_push(x, ys, y, k + 1);
        assert((ys.push(y))[k] == x <==> ys[k] == x);
    }
}

/// Reversing keeps every line's multiplicity.
proof fn lemma_rev_cnt(x: Word, ys: Seq<Word>)
    ensures
        cnt(x, rev(ys)) == cnt(x, ys),
    decreases ys.len(),
{
    reveal(rev);
    reveal(cnt);
    if ys.len() == 0 {
    } else {
        lemma_rev_cnt(x, ys.skip(1));
        lemma_cnt_at_push(x, rev(ys.skip(1)), ys[0], 0);
        lemma_cnt_peel(x, ys);
    }
}

/// The adjacent pair at an arbitrary index, unwrapped from `sorted`.
proof fn lemma_sorted_adj(ys: Seq<Word>, j: int)
    requires
        sorted(ys),
        0 <= j < ys.len() - 1,
    ensures
        !lex_lt(ys[j + 1], ys[j]),
    decreases ys.len(),
{
    lemma_sorted_unfold(ys);
    if j == 0 {
    } else {
        lemma_sorted_tail(ys);
        lemma_skip_index(ys, j - 1);
        lemma_skip_index(ys, j);
        lemma_sorted_adj(ys.skip(1), j - 1);
    }
}

/// Reversing an ascending byte-order list leaves no ascending adjacent pair.
pub proof fn lemma_rev_desc_lex(ys: Seq<Word>)
    requires
        sorted(ys),
    ensures
        desc_lex(rev(ys)),
{
    lemma_rev_len(ys);
    assert forall|k: int|
        0 <= k < rev(ys).len() - 1
        implies #[trigger] lex_lt(rev(ys)[k], rev(ys)[k + 1]) == false by {
        lemma_rev_index(ys, k);
        lemma_rev_index(ys, k + 1);
        lemma_sorted_adj(ys, ys.len() - 2 - k);
    }
}

/// Reversing a key-ascending list leaves no ascending key pair.
pub proof fn lemma_rev_desc_key(ys: Seq<Word>)
    requires
        asc_key(ys),
    ensures
        desc_key(rev(ys)),
{
    lemma_rev_len(ys);
    assert forall|k: int|
        0 <= k < rev(ys).len() - 1
        implies #[trigger] num_key(rev(ys)[k]) >= num_key(rev(ys)[k + 1]) by {
        lemma_rev_index(ys, k);
        lemma_rev_index(ys, k + 1);
        assert(num_key(ys[ys.len() - 2 - k]) <= num_key(ys[ys.len() - 1 - k]));
    }
}

/// **The `sort -r` law.** Byte-order sort then `lines.reverse()` is descending
/// in byte order and a permutation of the input.
pub proof fn sort_r_is_a_descending_permutation(xs: Seq<Word>)
    ensures
        desc_lex(rev(pass_sort(xs))),
        forall|x: Word| #[trigger] cnt(x, rev(pass_sort(xs))) == cnt(x, xs),
        rev(pass_sort(xs)).len() == xs.len(),
{
    lemma_sort_sorted(xs);
    lemma_rev_desc_lex(pass_sort(xs));
    assert forall|x: Word| #[trigger] cnt(x, rev(pass_sort(xs))) == cnt(x, xs) by {
        lemma_rev_cnt(x, pass_sort(xs));
        lemma_sort_cnt(x, xs);
    }
    lemma_rev_len(pass_sort(xs));
    lemma_pass_sort_len(xs);
}

/// **The `sort -nr` law.** Numeric sort then reverse is key-descending and a
/// permutation of the input.
pub proof fn sort_nr_is_a_descending_key_permutation(xs: Seq<Word>)
    ensures
        desc_key(rev(pass_sort_n(xs))),
        forall|x: Word| #[trigger] cnt(x, rev(pass_sort_n(xs))) == cnt(x, xs),
        rev(pass_sort_n(xs)).len() == xs.len(),
{
    lemma_sort_n_asc(xs);
    lemma_rev_desc_key(pass_sort_n(xs));
    assert forall|x: Word| #[trigger] cnt(x, rev(pass_sort_n(xs))) == cnt(x, xs) by {
        lemma_rev_cnt(x, pass_sort_n(xs));
        lemma_sort_n_cnt(x, xs);
    }
    lemma_rev_len(pass_sort_n(xs));
    lemma_sort_n_len(xs);
}

/// Decoded `sort` flags as `native_sort_stmt` folds them: `(numeric, human,
/// reverse)`. `None` is the fold's refusal — any other word keeps the shell-out.
pub open spec fn decode_flags(
    ws: Seq<Word>,
    i: int,
    numeric: bool,
    human: bool,
    reverse: bool,
) -> Option<(bool, bool, bool)>
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        Some((numeric, human, reverse))
    } else if ws[i] == seq![45int, 110int] {
        decode_flags(ws, i + 1, true, human, reverse)
    } else if ws[i] == seq![45int, 104int] {
        decode_flags(ws, i + 1, numeric, true, reverse)
    } else if ws[i] == seq![45int, 114int] {
        decode_flags(ws, i + 1, numeric, human, true)
    } else if ws[i] == seq![45int, 110int, 114int]
        || ws[i] == seq![45int, 114int, 110int]
    {
        decode_flags(ws, i + 1, true, human, true)
    } else if ws[i] == seq![45int, 104int, 114int]
        || ws[i] == seq![45int, 114int, 104int]
    {
        decode_flags(ws, i + 1, numeric, true, true)
    } else {
        None::<(bool, bool, bool)>
    }
}

proof fn lemma_ins_len(x: Word, ys: Seq<Word>)
    ensures
        ins(x, ys).len() == ys.len() + 1,
    decreases ys.len(),
{
    reveal(ins);
    if ys.len() == 0 {
    } else if lex_lt(x, ys[0]) {
    } else {
        lemma_ins_len(x, ys.skip(1));
    }
}

proof fn lemma_pass_sort_len(xs: Seq<Word>)
    ensures
        pass_sort(xs).len() == xs.len(),
    decreases xs.len(),
{
    reveal(pass_sort);
    if xs.len() == 0 {
    } else {
        lemma_pass_sort_len(xs.skip(1));
        lemma_ins_len(xs[0], pass_sort(xs.skip(1)));
    }
}

proof fn lemma_ins_key_len(x: Word, ys: Seq<Word>)
    ensures
        ins_key(x, ys).len() == ys.len() + 1,
    decreases ys.len(),
{
    reveal(ins_key);
    if ys.len() == 0 {
    } else if num_key(ys[0]) >= num_key(x) {
    } else {
        lemma_ins_key_len(x, ys.skip(1));
    }
}

proof fn lemma_sort_n_len(xs: Seq<Word>)
    ensures
        pass_sort_n(xs).len() == xs.len(),
    decreases xs.len(),
{
    reveal(pass_sort_n);
    if xs.len() == 0 {
    } else {
        lemma_sort_n_len(xs.skip(1));
        lemma_ins_key_len(xs[0], pass_sort_n(xs.skip(1)));
    }
}

// The concrete lines the flag pins sort: `"10"`, `"9"`, `"1"`, `"01"`, `"abc"`
// and `"-3"`, as their bytes.
pub open spec fn w_ten() -> Word { seq![49int, 48int] }
pub open spec fn w_nine() -> Word { seq![57int] }
pub open spec fn w_one() -> Word { seq![49int] }
pub open spec fn w_zero_one() -> Word { seq![48int, 49int] }
pub open spec fn w_abc() -> Word { seq![97int, 98int, 99int] }
pub open spec fn w_neg3() -> Word { seq![45int, 51int] }

// pins: the numeric key really reads the line's value, and it really disagrees
// with the byte order the unflagged sort uses.
pub proof fn pin_numeric_key_is_the_line_value()
    ensures
        num_key(w_ten()) == 10int,
        num_key(w_nine()) == 9int,
        num_key(w_neg3()) == -3int,
{
    assert(num_key(w_ten()) == 10int) by (compute);
    assert(num_key(w_nine()) == 9int) by (compute);
    assert(num_key(w_neg3()) == -3int) by (compute);
}

pub proof fn pin_numeric_key_disagrees_with_byte_order()
    ensures
        lex_lt(w_ten(), w_nine()),
        num_key(w_ten()) > num_key(w_nine()),
{
    assert(lex_lt(w_ten(), w_nine())) by (compute);
    assert(num_key(w_ten()) == 10int) by (compute);
    assert(num_key(w_nine()) == 9int) by (compute);
}

/// A line that does not parse reads as 0, so `-3` sorts before it and `abc`
/// ties with `0`.
pub proof fn pin_non_number_reads_as_zero()
    ensures
        num_key(w_abc()) == 0int,
        num_key(w_neg3()) < num_key(w_abc()),
{
    non_number_key_is_zero(w_abc());
    assert(num_key(w_neg3()) == -3int) by (compute);
}

// pins: `-n` reorders the pair the byte-order sort leaves alone, and equal keys
// keep their input order.
pub proof fn pin_sort_n_puts_9_before_10()
    ensures
        pass_sort(seq![w_ten(), w_nine()]) == seq![w_ten(), w_nine()],
        pass_sort_n(seq![w_ten(), w_nine()]) == seq![w_nine(), w_ten()],
        asc_key(pass_sort_n(seq![w_ten(), w_nine()])),
{
    sort_n_is_a_sorted_key_permutation(seq![w_ten(), w_nine()]);
    assert(pass_sort(seq![w_ten(), w_nine()]) == seq![w_ten(), w_nine()]) by (compute);
    assert(pass_sort_n(seq![w_ten(), w_nine()]) == seq![w_nine(), w_ten()]) by (compute);
}

pub proof fn pin_sort_n_keeps_equal_keys_in_input_order()
    ensures
        num_key(w_one()) == num_key(w_zero_one()),
        pass_sort_n(seq![w_one(), w_zero_one()]) == seq![w_one(), w_zero_one()],
{
    assert(num_key(w_one()) == 1int) by (compute);
    assert(num_key(w_zero_one()) == 1int) by (compute);
    assert(pass_sort_n(seq![w_one(), w_zero_one()]) == seq![w_one(), w_zero_one()])
        by (compute);
}

// pins: `-r` and `-nr` reverse, and the glued `-nr` spelling decodes like `-n`
// `-r`; an unknown word is refused.
pub proof fn pin_sort_r_reverses_the_two_line_file()
    ensures
        // byte order puts "01" before "1"; the reverse puts it back
        pass_sort(seq![w_one(), w_zero_one()]) == seq![w_zero_one(), w_one()],
        rev(pass_sort(seq![w_one(), w_zero_one()])) == seq![w_one(), w_zero_one()],
        desc_lex(rev(pass_sort(seq![w_one(), w_zero_one()]))),
{
    sort_r_is_a_descending_permutation(seq![w_one(), w_zero_one()]);
    assert(pass_sort(seq![w_one(), w_zero_one()]) == seq![w_zero_one(), w_one()])
        by (compute);
    assert(rev(seq![w_zero_one(), w_one()]) == seq![w_one(), w_zero_one()]) by (compute);
}

pub proof fn pin_sort_nr_descends()
    ensures
        rev(pass_sort_n(seq![w_ten(), w_nine()])) == seq![w_ten(), w_nine()],
        desc_key(rev(pass_sort_n(seq![w_ten(), w_nine()]))),
{
    sort_nr_is_a_descending_key_permutation(seq![w_ten(), w_nine()]);
    assert(pass_sort_n(seq![w_ten(), w_nine()]) == seq![w_nine(), w_ten()]) by (compute);
    assert(rev(seq![w_nine(), w_ten()]) == seq![w_ten(), w_nine()]) by (compute);
}

pub proof fn pin_flag_spelling_nr_matches_n_then_r()
    ensures
        decode_flags(seq![seq![45int, 110int, 114int]], 0, false, false, false)
            == Some((true, false, true)),
        decode_flags(seq![seq![45int, 110int], seq![45int, 114int]], 0, false, false, false)
            == Some((true, false, true)),
        decode_flags(seq![seq![45int, 114int, 110int]], 0, false, false, false)
            == Some((true, false, true)),
{
    assert(decode_flags(seq![seq![45int, 110int, 114int]], 0, false, false, false)
        == Some((true, false, true))) by (compute);
    assert(decode_flags(seq![seq![45int, 110int], seq![45int, 114int]], 0, false, false, false)
        == Some((true, false, true))) by (compute);
    assert(decode_flags(seq![seq![45int, 114int, 110int]], 0, false, false, false)
        == Some((true, false, true))) by (compute);
}

pub proof fn pin_unknown_flag_is_refused()
    ensures
        decode_flags(seq![seq![45int, 117int]], 0, false, false, false)
            == None::<(bool, bool, bool)>,
        decode_flags(seq![seq![45int, 110int], seq![45int, 117int]], 0, false, false, false)
            == None::<(bool, bool, bool)>,
{
    assert(decode_flags(seq![seq![45int, 117int]], 0, false, false, false)
        == None::<(bool, bool, bool)>) by (compute);
    assert(decode_flags(seq![seq![45int, 110int], seq![45int, 117int]], 0, false, false, false)
        == None::<(bool, bool, bool)>) by (compute);
}

// ─────────────────────────── §8  the gate: what each fold accepts ──────────
//
// The laws above say what the emitted Perl MEANS when the fold fires. None of
// them said which commands make the fold fire — so nothing ruled out a fold
// rewriting a shape its law never described, which is the one remaining route
// to a silently wrong rewrite. This section proves that gate for the three
// folds of this cluster, each against its own source loop:
//
//   `native_sort_stmt` (1891)       the flag loop: `-n`, `-h`, `-r` and the
//                                   glued two-letter forms only, nothing else
//   `native_sort_file_stmt` (3487)  per-CHARACTER flags (`n`/`r` only) and one
//                                   operand, flags allowed on either side
//   `native_diff_files_stmt` (5842) exactly two words, and no flag test at all
//   `native_comm_stmt` (6771)       `-12` at least once, no other flag-shaped
//                                   word, exactly two operands
//
// Each gate law is a two-directional characterization of the accept set stated
// apart from the source loop, so a word the fold accepts but the alphabet lacks
// (or one it refuses but the alphabet has) breaks the law, not a comment.

/// The words the pipeline `sort` fold's flag loop accepts, as bytes.
pub open spec fn fw_n() -> Word { seq![45int, 110int] }
pub open spec fn fw_h() -> Word { seq![45int, 104int] }
pub open spec fn fw_r() -> Word { seq![45int, 114int] }
pub open spec fn fw_nr() -> Word { seq![45int, 110int, 114int] }
pub open spec fn fw_rn() -> Word { seq![45int, 114int, 110int] }
pub open spec fn fw_hr() -> Word { seq![45int, 104int, 114int] }
pub open spec fn fw_rh() -> Word { seq![45int, 114int, 104int] }
pub open spec fn fw_u() -> Word { seq![45int, 117int] }
pub open spec fn fw_k() -> Word { seq![45int, 107int] }
pub open spec fn fw_t() -> Word { seq![45int, 116int] }
pub open spec fn fw_12() -> Word { seq![45int, 49int, 50int] }
pub open spec fn fw_21() -> Word { seq![45int, 50int, 49int] }
pub open spec fn fw_1() -> Word { seq![45int, 49int] }
pub open spec fn fw_2() -> Word { seq![45int, 50int] }
pub open spec fn fw_3() -> Word { seq![45int, 51int] }
pub open spec fn fw_dash() -> Word { seq![45int] }
pub open spec fn w_a() -> Word { seq![97int] }
pub open spec fn w_b() -> Word { seq![98int] }

// ── the pipeline sort fold: the alphabet, per flag ──
//
// `word_n`/`word_h`/`word_r` are the three spellings that raise each flag, read
// off the source's `match` arms. They are NOT derived from `decode_flags`.

pub open spec fn word_n(w: Word) -> bool {
    w == fw_n() || w == fw_nr() || w == fw_rn()
}
pub open spec fn word_h(w: Word) -> bool {
    w == fw_h() || w == fw_hr() || w == fw_rh()
}
pub open spec fn word_r(w: Word) -> bool {
    w == fw_r() || w == fw_nr() || w == fw_rn() || w == fw_hr() || w == fw_rh()
}

/// Anything else — `-u`, `-k`, `-t`, `--reverse`, a lone `-`, or an operand —
/// is outside the alphabet and makes the fold refuse.
pub open spec fn is_sort_flag_word(w: Word) -> bool {
    word_n(w) || word_h(w) || word_r(w)
}

pub open spec fn all_sort_flag_words(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        true
    } else {
        is_sort_flag_word(ws[i]) && all_sort_flag_words(ws, i + 1)
    }
}

pub open spec fn any_n(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int { false } else { word_n(ws[i]) || any_n(ws, i + 1) }
}
pub open spec fn any_h(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int { false } else { word_h(ws[i]) || any_h(ws, i + 1) }
}
pub open spec fn any_r(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int { false } else { word_r(ws[i]) || any_r(ws, i + 1) }
}

/// `decode_flags` returned `Some`: the fold fires.
pub open spec fn decodes(ws: Seq<Word>, i: int, n: bool, h: bool, r: bool) -> bool {
    match decode_flags(ws, i, n, h, r) {
        Some(_) => true,
        None => false,
    }
}

/// **The pipeline sort gate is its alphabet.**  The decoder — the fold's own
/// flag loop — accepts exactly when every word is one of the seven spellings
/// it models, and refuses everything else. Both directions are load-bearing:
/// the `==>` half says no unmodelled word can get through, the `<==` half says
/// the gate does not refuse a word its own semantics describe.
pub proof fn decode_flags_accepts_iff_alphabet(
    ws: Seq<Word>,
    i: int,
    n: bool,
    h: bool,
    r: bool,
)
    requires
        0 <= i <= ws.len(),
    ensures
        decodes(ws, i, n, h, r) <==> all_sort_flag_words(ws, i),
    decreases ws.len() - i,
{
    reveal(decode_flags);
    reveal(all_sort_flag_words);
    if i >= ws.len() as int {
    } else if ws[i] == fw_n() {
        decode_flags_accepts_iff_alphabet(ws, i + 1, true, h, r);
        reveal(is_sort_flag_word);
        reveal(word_n);
    } else if ws[i] == fw_h() {
        decode_flags_accepts_iff_alphabet(ws, i + 1, n, true, r);
        reveal(is_sort_flag_word);
        reveal(word_h);
    } else if ws[i] == fw_r() {
        decode_flags_accepts_iff_alphabet(ws, i + 1, n, h, true);
        reveal(is_sort_flag_word);
        reveal(word_r);
    } else if ws[i] == fw_nr() || ws[i] == fw_rn() {
        decode_flags_accepts_iff_alphabet(ws, i + 1, true, h, true);
        reveal(is_sort_flag_word);
        reveal(word_n);
        reveal(word_r);
    } else if ws[i] == fw_hr() || ws[i] == fw_rh() {
        decode_flags_accepts_iff_alphabet(ws, i + 1, n, true, true);
        reveal(is_sort_flag_word);
        reveal(word_h);
        reveal(word_r);
    } else {
        reveal(is_sort_flag_word);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
    }
}

/// The flags the decoder accumulates are exactly the words, OR-ed onto the
/// initial flags: no word sets a flag it does not spell, no word is lost, and
/// repetition and position do not matter.
pub open spec fn flags_of(ws: Seq<Word>, i: int, n0: bool, h0: bool, r0: bool) -> (bool, bool, bool) {
    (n0 || any_n(ws, i), h0 || any_h(ws, i), r0 || any_r(ws, i))
}

pub proof fn decode_flags_returns_the_or_of_the_words(
    ws: Seq<Word>,
    i: int,
    n0: bool,
    h0: bool,
    r0: bool,
)
    requires
        0 <= i <= ws.len(),
        all_sort_flag_words(ws, i),
    ensures
        decode_flags(ws, i, n0, h0, r0) == Some(flags_of(ws, i, n0, h0, r0)),
    decreases ws.len() - i,
{
    reveal(decode_flags);
    if i >= ws.len() as int {
        reveal(any_n);
        reveal(any_h);
        reveal(any_r);
    } else if ws[i] == fw_n() {
        decode_flags_returns_the_or_of_the_words(ws, i + 1, true, h0, r0);
        reveal(any_n);
        reveal(any_h);
        reveal(any_r);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
        assert(word_n(fw_n()) && !word_h(fw_n()) && !word_r(fw_n())) by (compute);
        assert(flags_of(ws, i + 1, true, h0, r0) == flags_of(ws, i, n0, h0, r0));
    } else if ws[i] == fw_h() {
        decode_flags_returns_the_or_of_the_words(ws, i + 1, n0, true, r0);
        reveal(any_n);
        reveal(any_h);
        reveal(any_r);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
        assert(!word_n(fw_h()) && word_h(fw_h()) && !word_r(fw_h())) by (compute);
        assert(flags_of(ws, i + 1, n0, true, r0) == flags_of(ws, i, n0, h0, r0));
    } else if ws[i] == fw_r() {
        decode_flags_returns_the_or_of_the_words(ws, i + 1, n0, h0, true);
        reveal(any_n);
        reveal(any_h);
        reveal(any_r);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
        assert(!word_n(fw_r()) && !word_h(fw_r()) && word_r(fw_r())) by (compute);
        assert(flags_of(ws, i + 1, n0, h0, true) == flags_of(ws, i, n0, h0, r0));
    } else if ws[i] == fw_nr() || ws[i] == fw_rn() {
        decode_flags_returns_the_or_of_the_words(ws, i + 1, true, h0, true);
        reveal(any_n);
        reveal(any_h);
        reveal(any_r);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
        assert(word_n(fw_nr()) && !word_h(fw_nr()) && word_r(fw_nr())) by (compute);
        assert(word_n(fw_rn()) && !word_h(fw_rn()) && word_r(fw_rn())) by (compute);
        assert(flags_of(ws, i + 1, true, h0, true) == flags_of(ws, i, n0, h0, r0));
    } else if ws[i] == fw_hr() || ws[i] == fw_rh() {
        decode_flags_returns_the_or_of_the_words(ws, i + 1, n0, true, true);
        reveal(any_n);
        reveal(any_h);
        reveal(any_r);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
        assert(!word_n(fw_hr()) && word_h(fw_hr()) && word_r(fw_hr())) by (compute);
        assert(!word_n(fw_rh()) && word_h(fw_rh()) && word_r(fw_rh())) by (compute);
        assert(flags_of(ws, i + 1, n0, true, true) == flags_of(ws, i, n0, h0, r0));
    } else {
        reveal(all_sort_flag_words);
        reveal(is_sort_flag_word);
        reveal(word_n);
        reveal(word_h);
        reveal(word_r);
    }
}

/// A word of the alphabet, read out of the all-quantified recursion.
pub proof fn lemma_all_sort_flag_words_at(ws: Seq<Word>, i: int, j: int)
    requires
        0 <= i <= j < ws.len(),
        all_sort_flag_words(ws, i),
    ensures
        is_sort_flag_word(ws[j]),
    decreases j - i,
{
    reveal(all_sort_flag_words);
    if i >= j {
    } else {
        lemma_all_sort_flag_words_at(ws, i + 1, j);
    }
}

/// **The sort gate cannot widen the model.**  Whatever word the fold accepts
/// elsewhere in the flag list, an unmodelled word anywhere in it stops the fold
/// — so the rewrite always happens with flags one of the four laws covers.
pub proof fn sort_gate_refuses_an_unmodelled_word(ws: Seq<Word>, k: int)
    requires
        0 <= k < ws.len(),
        !is_sort_flag_word(ws[k]),
    ensures
        !decodes(ws, 0, false, false, false),
{
    if decodes(ws, 0, false, false, false) {
        decode_flags_accepts_iff_alphabet(ws, 0, false, false, false);
        lemma_all_sort_flag_words_at(ws, 0, k);
    }
}

/// **The gate's flags are the words' flags, with no residual.**  Whenever the
/// fold fires, the three flags it chose are exactly the flags its words spell —
/// `-h` included, because §9 models the human key too, so nothing the gate
/// accepts is left without a comparator law.
pub proof fn sort_gate_flags_are_the_words_flags(
    ws: Seq<Word>,
    n: bool,
    h: bool,
    r: bool,
)
    requires
        decode_flags(ws, 0, false, false, false) == Some((n, h, r)),
    ensures
        n == any_n(ws, 0),
        h == any_h(ws, 0),
        r == any_r(ws, 0),
{
    decode_flags_accepts_iff_alphabet(ws, 0, false, false, false);
    decode_flags_returns_the_or_of_the_words(ws, 0, false, false, false);
    reveal(flags_of);
}

// ── the `sort FILE` fold: its own, per-character grammar ──
//
// A different fold with a DIFFERENT accept set: `-n`/`-r` scanned byte by byte
// (`-nrr` is accepted, `-nr` is not a special case here), the operand allowed
// anywhere among the flags, and `h` — accepted by the pipeline fold — refused.

pub open spec fn is_dash(w: Word) -> bool {
    w.len() > 0 && w[0] == 45int
}

/// Every byte from `k` on is `n` or `r` (index recursion, so it reduces).
pub open spec fn nr_from(w: Word, k: int) -> bool
    decreases w.len() - k,
{
    if k >= w.len() as int {
        true
    } else {
        (w[k] == 110int || w[k] == 114int) && nr_from(w, k + 1)
    }
}

/// Some byte from `k` on is `n` (resp. `r`).
pub open spec fn has_n_from(w: Word, k: int) -> bool
    decreases w.len() - k,
{
    if k >= w.len() as int { false } else { w[k] == 110int || has_n_from(w, k + 1) }
}
pub open spec fn has_r_from(w: Word, k: int) -> bool
    decreases w.len() - k,
{
    if k >= w.len() as int { false } else { w[k] == 114int || has_r_from(w, k + 1) }
}

/// A dash word the fold scans character by character (`-`, length 1, is an
/// operand instead).
pub open spec fn file_flag_word(w: Word) -> bool {
    w.len() > 1 && is_dash(w)
}

pub open spec fn file_flag_ok(w: Word) -> bool {
    file_flag_word(w) ==> nr_from(w, 1)
}

pub open spec fn file_flags_ok(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        true
    } else {
        file_flag_ok(ws[i]) && file_flags_ok(ws, i + 1)
    }
}

/// Words the fold would take as its operand (not a flag-shaped word).
pub open spec fn nonflag_count(ws: Seq<Word>, i: int) -> int
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        0
    } else if file_flag_word(ws[i]) {
        nonflag_count(ws, i + 1)
    } else {
        1 + nonflag_count(ws, i + 1)
    }
}

/// The fold's argument loop: per-byte `n`/`r` flags, at most one operand, and
/// the accumulator it carries (`n`, `r`, the operand seen so far).
pub open spec fn decode_file_args(
    ws: Seq<Word>,
    i: int,
    n: bool,
    r: bool,
    file: Option<Word>,
) -> Option<(Option<Word>, bool, bool)>
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        Some((file, n, r))
    } else if file_flag_word(ws[i]) {
        if nr_from(ws[i], 1) {
            decode_file_args(ws, i + 1, n || has_n_from(ws[i], 1), r || has_r_from(ws[i], 1), file)
        } else {
            None::<(Option<Word>, bool, bool)>
        }
    } else if file is Some {
        None::<(Option<Word>, bool, bool)>
    } else {
        decode_file_args(ws, i + 1, n, r, Some(ws[i]))
    }
}

pub open spec fn opt_one(o: Option<Word>) -> int {
    match o {
        Some(_) => 1,
        None => 0,
    }
}

pub open spec fn file_decodes(
    ws: Seq<Word>,
    i: int,
    n: bool,
    r: bool,
    file: Option<Word>,
) -> bool {
    match decode_file_args(ws, i, n, r, file) {
        Some(_) => true,
        None => false,
    }
}

proof fn lemma_nonflag_count_nonneg(ws: Seq<Word>, i: int)
    requires
        0 <= i <= ws.len(),
    ensures
        nonflag_count(ws, i) >= 0,
    decreases ws.len() - i,
{
    reveal(nonflag_count);
    if i >= ws.len() as int {
    } else if file_flag_word(ws[i]) {
        lemma_nonflag_count_nonneg(ws, i + 1);
    } else {
        lemma_nonflag_count_nonneg(ws, i + 1);
    }
}

proof fn lemma_file_flags_ok_step(ws: Seq<Word>, i: int)
    requires
        0 <= i < ws.len(),
    ensures
        file_flags_ok(ws, i) <==> (file_flag_ok(ws[i]) && file_flags_ok(ws, i + 1)),
{
    reveal(file_flags_ok);
}

proof fn lemma_nonflag_count_step(ws: Seq<Word>, i: int)
    requires
        0 <= i < ws.len(),
    ensures
        nonflag_count(ws, i) == (if file_flag_word(ws[i]) {
            nonflag_count(ws, i + 1)
        } else {
            1 + nonflag_count(ws, i + 1)
        }),
{
    reveal(nonflag_count);
}

/// **The `sort FILE` gate is its own grammar.**  The fold accepts exactly when
/// every flag-shaped word spells only `n`/`r` bytes after its dash and there is
/// at most one operand left over for it to read.
pub proof fn decode_file_args_accepts_iff(
    ws: Seq<Word>,
    i: int,
    n: bool,
    r: bool,
    file: Option<Word>,
)
    requires
        0 <= i <= ws.len(),
    ensures
        file_decodes(ws, i, n, r, file) <==> (file_flags_ok(ws, i)
            && nonflag_count(ws, i) + opt_one(file) <= 1),
    decreases ws.len() - i,
{
    reveal(decode_file_args);
    reveal(file_decodes);
    if i >= ws.len() as int {
        assert(opt_one(file) <= 1);
    } else if file_flag_word(ws[i]) {
        if nr_from(ws[i], 1) {
            decode_file_args_accepts_iff(
                ws,
                i + 1,
                n || has_n_from(ws[i], 1),
                r || has_r_from(ws[i], 1),
                file,
            );
            lemma_file_flags_ok_step(ws, i);
            lemma_nonflag_count_step(ws, i);
        } else {
            lemma_file_flags_ok_step(ws, i);
        }
    } else if file is Some {
        lemma_nonflag_count_step(ws, i);
        lemma_nonflag_count_nonneg(ws, i + 1);
    } else {
        decode_file_args_accepts_iff(ws, i + 1, n, r, Some(ws[i]));
        lemma_file_flags_ok_step(ws, i);
        lemma_nonflag_count_step(ws, i);
        assert(opt_one(Some(ws[i])) == 1);
    }
}

/// The fold fires: it decoded a flag list AND found its one operand.
pub open spec fn accepts_file_sort(ws: Seq<Word>) -> bool {
    match decode_file_args(ws, 0, false, false, None) {
        Some((Some(_), _, _)) => true,
        _ => false,
    }
}

/// **The `sort FILE` gate refuses `-h`.**  At any position, a `-h` word stops
/// this fold — while the pipeline fold accepts it.  The two folds' domains
/// differ, and the laws of each are stated for the fold they belong to.
pub proof fn file_sort_gate_refuses_the_human_key(
    ws: Seq<Word>,
    i: int,
    n: bool,
    r: bool,
    file: Option<Word>,
)
    requires
        0 <= i < ws.len(),
        ws[i] == fw_h(),
    ensures
        !file_decodes(ws, i, n, r, file),
{
    assert(!nr_from(fw_h(), 1)) by (compute);
    decode_file_args_accepts_iff(ws, i, n, r, file);
    lemma_file_flags_ok_step(ws, i);
    reveal(file_flag_ok);
    reveal(file_flag_word);
    reveal(is_dash);
}

// ── the diff gate: two words, and nothing about them ──

pub open spec fn decode_diff_args(ws: Seq<Word>) -> Option<(Word, Word)> {
    if ws.len() == 2 { Some((ws[0], ws[1])) } else { None }
}

pub open spec fn diff_gate_accepts(ws: Seq<Word>) -> bool {
    match decode_diff_args(ws) {
        Some(_) => true,
        None => false,
    }
}

/// **The diff gate is a word count.**  `native_diff_files_stmt` checks
/// `words.len() != 2` and nothing else: it never asks what the words spell, so
/// `diff -u F` fires with `-u` taken as a path.  That is the one place in this
/// cluster where the gate is WIDER than the law's domain — stated here rather
/// than left implicit, and pinned concretely below.
pub proof fn diff_gate_is_two_words_and_checks_nothing(ws: Seq<Word>)
    ensures
        diff_gate_accepts(ws) <==> ws.len() == 2,
{
    reveal(decode_diff_args);
    reveal(diff_gate_accepts);
}

/// The gate hands the fold its two words verbatim, whatever they spell.
pub proof fn diff_gate_hands_over_the_words(ws: Seq<Word>, a: Word, b: Word)
    requires
        decode_diff_args(ws) == Some((a, b)),
    ensures
        a == ws[0],
        b == ws[1],
{
    reveal(decode_diff_args);
}

// ── the comm gate: `-12` at least once, no other flag, one path each side ──

pub open spec fn any_comm_common(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int { false } else { ws[i] == fw_12() || any_comm_common(ws, i + 1) }
}

pub open spec fn all_dash_are_12(ws: Seq<Word>, i: int) -> bool
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        true
    } else {
        (is_dash(ws[i]) ==> ws[i] == fw_12()) && all_dash_are_12(ws, i + 1)
    }
}

pub open spec fn decode_comm_args(
    ws: Seq<Word>,
    i: int,
    only: bool,
    files: Seq<Word>,
) -> Option<(Seq<Word>, bool)>
    decreases ws.len() - i,
{
    if i >= ws.len() as int {
        if only && files.len() == 2 { Some((files, only)) } else { None }
    } else if ws[i] == fw_12() {
        decode_comm_args(ws, i + 1, true, files)
    } else if is_dash(ws[i]) {
        None
    } else {
        decode_comm_args(ws, i + 1, only, files.push(ws[i]))
    }
}

pub open spec fn comm_decodes(ws: Seq<Word>, i: int, only: bool, files: Seq<Word>) -> bool {
    match decode_comm_args(ws, i, only, files) {
        Some(_) => true,
        None => false,
    }
}

/// **The comm gate is `-12` and two paths.**  `-12` must appear at least once,
/// no other dash-shaped word may appear at all, and exactly two operands must
/// be left.  Order is free and `-12` may repeat.
pub proof fn decode_comm_args_accepts_iff(
    ws: Seq<Word>,
    i: int,
    only: bool,
    files: Seq<Word>,
)
    requires
        0 <= i <= ws.len(),
    ensures
        comm_decodes(ws, i, only, files) <==> (all_dash_are_12(ws, i)
            && nonflag_count(ws, i) + files.len() as int == 2
            && (only || any_comm_common(ws, i))),
    decreases ws.len() - i,
{
    reveal(decode_comm_args);
    reveal(comm_decodes);
    reveal(all_dash_are_12);
    reveal(any_comm_common);
    if i >= ws.len() as int {
    } else if ws[i] == fw_12() {
        decode_comm_args_accepts_iff(ws, i + 1, true, files);
        lemma_nonflag_count_step(ws, i);
    } else if is_dash(ws[i]) {
        reveal(is_dash);
        lemma_nonflag_count_step(ws, i);
    } else {
        decode_comm_args_accepts_iff(ws, i + 1, only, files.push(ws[i]));
        lemma_nonflag_count_step(ws, i);
        assert(files.push(ws[i]).len() as int == files.len() as int + 1);
    }
}

pub open spec fn comm_gate_accepts(ws: Seq<Word>) -> bool {
    comm_decodes(ws, 0, false, Seq::<Word>::empty())
}

pub proof fn comm_gate_is_only_12_and_two_paths(ws: Seq<Word>)
    requires
        comm_gate_accepts(ws),
    ensures
        any_comm_common(ws, 0),
        all_dash_are_12(ws, 0),
        nonflag_count(ws, 0) == 2,
{
    decode_comm_args_accepts_iff(ws, 0, false, Seq::<Word>::empty());
    reveal(comm_gate_accepts);
}

/// A `-12` fact read out of the all-quantified recursion.
pub proof fn lemma_all_dash_at(ws: Seq<Word>, i: int, j: int)
    requires
        0 <= i <= j < ws.len(),
        all_dash_are_12(ws, i),
    ensures
        is_dash(ws[j]) ==> ws[j] == fw_12(),
    decreases j - i,
{
    reveal(all_dash_are_12);
    if i >= j {
    } else {
        lemma_all_dash_at(ws, i + 1, j);
    }
}

/// **The comm gate has no flag escape hatch.**  Any dash-shaped word that is
/// not `-12` — `-21`, `-1`, `-2`, `-3`, `-123`, `--total` — stops the fold, so
/// the two-pointer walk always runs on the column-suppressed form it models.
pub proof fn comm_gate_refuses_a_foreign_flag(ws: Seq<Word>, k: int)
    requires
        0 <= k < ws.len(),
        is_dash(ws[k]),
        ws[k] != fw_12(),
    ensures
        !comm_gate_accepts(ws),
{
    if comm_gate_accepts(ws) {
        comm_gate_is_only_12_and_two_paths(ws);
        lemma_all_dash_at(ws, 0, k);
    }
}

// ── pins: the gate, word by word ──

pub proof fn pin_sort_gate_accepts_the_modelled_spellings()
    ensures
        decode_flags(seq![fw_n()], 0, false, false, false) == Some((true, false, false)),
        decode_flags(seq![fw_r()], 0, false, false, false) == Some((false, false, true)),
        decode_flags(seq![fw_nr()], 0, false, false, false) == Some((true, false, true)),
        decode_flags(seq![fw_n(), fw_r()], 0, false, false, false) == Some((true, false, true)),
        decode_flags(seq![fw_r(), fw_r()], 0, false, false, false) == Some((false, false, true)),
{
    assert(decode_flags(seq![fw_n()], 0, false, false, false) == Some((true, false, false)))
        by (compute);
    assert(decode_flags(seq![fw_r()], 0, false, false, false) == Some((false, false, true)))
        by (compute);
    assert(decode_flags(seq![fw_nr()], 0, false, false, false) == Some((true, false, true)))
        by (compute);
    assert(decode_flags(seq![fw_n(), fw_r()], 0, false, false, false) == Some((true, false, true)))
        by (compute);
    assert(decode_flags(seq![fw_r(), fw_r()], 0, false, false, false) == Some((false, false, true)))
        by (compute);
}

pub proof fn pin_sort_gate_refuses_the_unmodelled_flags()
    ensures
        decode_flags(seq![fw_u()], 0, false, false, false) == None::<(bool, bool, bool)>,
        decode_flags(seq![fw_k()], 0, false, false, false) == None::<(bool, bool, bool)>,
        decode_flags(seq![fw_t()], 0, false, false, false) == None::<(bool, bool, bool)>,
        decode_flags(seq![fw_k(), fw_n()], 0, false, false, false)
            == None::<(bool, bool, bool)>,
        decode_flags(seq![fw_n(), fw_dash()], 0, false, false, false)
            == None::<(bool, bool, bool)>,
        decode_flags(seq![w_a()], 0, false, false, false) == None::<(bool, bool, bool)>,
{
    assert(decode_flags(seq![fw_u()], 0, false, false, false) == None::<(bool, bool, bool)>)
        by (compute);
    assert(decode_flags(seq![fw_k()], 0, false, false, false) == None::<(bool, bool, bool)>)
        by (compute);
    assert(decode_flags(seq![fw_t()], 0, false, false, false) == None::<(bool, bool, bool)>)
        by (compute);
    assert(decode_flags(seq![fw_k(), fw_n()], 0, false, false, false)
        == None::<(bool, bool, bool)>) by (compute);
    assert(decode_flags(seq![fw_n(), fw_dash()], 0, false, false, false)
        == None::<(bool, bool, bool)>) by (compute);
    assert(decode_flags(seq![w_a()], 0, false, false, false) == None::<(bool, bool, bool)>)
        by (compute);
}

/// `-h` is accepted, and §9 covers it: the flag selects `sort_branch` 1, the
/// human key, whose ordering law is `sort_s_is_ordered_and_a_permutation` — so
/// the gate's widest accepted case is no longer the model's edge.
pub proof fn pin_sort_gate_human_is_covered_by_the_key_model()
    ensures
        decode_flags(seq![fw_h()], 0, false, false, false) == Some((false, true, false)),
        decode_flags(seq![fw_hr()], 0, false, false, false) == Some((false, true, true)),
        decode_flags(seq![fw_rh()], 0, false, false, false) == Some((false, true, true)),
        sort_branch(false, true) == 1int,
        sort_branch(false, true) != 2int,
        asc_s(sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1), 1),
{
    assert(decode_flags(seq![fw_h()], 0, false, false, false) == Some((false, true, false)))
        by (compute);
    assert(decode_flags(seq![fw_hr()], 0, false, false, false) == Some((false, true, true)))
        by (compute);
    assert(decode_flags(seq![fw_rh()], 0, false, false, false) == Some((false, true, true)))
        by (compute);
    reveal(sort_branch);
    sort_s_is_ordered_and_a_permutation(seq![wd_1k(), wd_1000(), wd_500()], 1);
}

/// The gate and the law compose: because `-n` is accepted, the `-n` law is the
/// one that applies to the two-line file, and it says what the fold prints.
pub proof fn pin_sort_gate_and_law_compose()
    ensures
        decode_flags(seq![fw_n()], 0, false, false, false) == Some((true, false, false)),
        asc_key(pass_sort_n(seq![w_ten(), w_nine()])),
        pass_sort_n(seq![w_ten(), w_nine()]) == seq![w_nine(), w_ten()],
{
    sort_n_is_a_sorted_key_permutation(seq![w_ten(), w_nine()]);
    assert(decode_flags(seq![fw_n()], 0, false, false, false) == Some((true, false, false)))
        by (compute);
    assert(pass_sort_n(seq![w_ten(), w_nine()]) == seq![w_nine(), w_ten()]) by (compute);
}

/// The input side is NOT gated: the fold accepts any literal producer, and
/// `num_key` is the integer fragment only, so a float spelling sits outside the
/// `-n` law's domain no matter what the flags say. Pinned on the two spellings
/// the header names (`1.5`, `1e3`).
pub proof fn pin_float_spelling_is_outside_the_numeric_key()
    ensures
        num_key(seq![49int, 46int, 53int]) == 0int,
        num_key(seq![49int, 101int, 51int]) == 0int,
        is_int_lit(seq![49int, 46int, 53int]) == false,
{
    assert(num_key(seq![49int, 46int, 53int]) == 0int) by (compute);
    assert(num_key(seq![49int, 101int, 51int]) == 0int) by (compute);
    assert(is_int_lit(seq![49int, 46int, 53int]) == false) by (compute);
}

/// The two `sort` folds do not have the same grammar: `-h` is refused by the
/// file fold at the very place the pipeline fold accepts it.
pub proof fn pin_file_sort_gate_refuses_what_the_pipeline_accepts()
    ensures
        file_decodes(seq![fw_h(), w_a()], 0, false, false, None) == false,
        accepts_file_sort(seq![fw_h(), w_a()]) == false,
        decodes(seq![fw_h()], 0, false, false, false) == true,
{
    assert(file_decodes(seq![fw_h(), w_a()], 0, false, false, None) == false) by (compute);
    assert(accepts_file_sort(seq![fw_h(), w_a()]) == false) by (compute);
    assert(decodes(seq![fw_h()], 0, false, false, false) == true) by (compute);
}

pub proof fn pin_file_sort_gate_takes_flags_around_the_operand()
    ensures
        decode_file_args(seq![fw_n(), w_a()], 0, false, false, None)
            == Some((Some(w_a()), true, false)),
        decode_file_args(seq![fw_n(), w_a(), fw_r()], 0, false, false, None)
            == Some((Some(w_a()), true, true)),
        decode_file_args(seq![fw_nr(), w_a()], 0, false, false, None)
            == Some((Some(w_a()), true, true)),
{
    assert(decode_file_args(seq![fw_n(), w_a()], 0, false, false, None)
        == Some((Some(w_a()), true, false))) by (compute);
    assert(decode_file_args(seq![fw_n(), w_a(), fw_r()], 0, false, false, None)
        == Some((Some(w_a()), true, true))) by (compute);
    assert(decode_file_args(seq![fw_nr(), w_a()], 0, false, false, None)
        == Some((Some(w_a()), true, true))) by (compute);
}

pub proof fn pin_file_sort_gate_needs_exactly_one_operand()
    ensures
        accepts_file_sort(seq![fw_n()]) == false,
        accepts_file_sort(seq![w_a(), w_b()]) == false,
        accepts_file_sort(seq![fw_n(), w_a()]) == true,
{
    assert(accepts_file_sort(seq![fw_n()]) == false) by (compute);
    assert(accepts_file_sort(seq![w_a(), w_b()]) == false) by (compute);
    assert(accepts_file_sort(seq![fw_n(), w_a()]) == true) by (compute);
}

/// The diff gate's blind spot, concretely: a flag-shaped word is taken as a
/// path, so `diff -u F` fires. The law's domain is two file paths.
pub proof fn pin_diff_gate_takes_a_flag_as_a_path()
    ensures
        diff_gate_accepts(seq![w_a(), w_b()]),
        diff_gate_accepts(seq![fw_u(), w_a()]),
        decode_diff_args(seq![fw_u(), w_a()]) == Some((fw_u(), w_a())),
        diff_gate_accepts(seq![w_a()]) == false,
        diff_gate_accepts(seq![w_a(), w_b(), fw_u()]) == false,
{
    assert(diff_gate_accepts(seq![w_a(), w_b()])) by (compute);
    assert(diff_gate_accepts(seq![fw_u(), w_a()])) by (compute);
    assert(decode_diff_args(seq![fw_u(), w_a()]) == Some((fw_u(), w_a()))) by (compute);
    assert(diff_gate_accepts(seq![w_a()]) == false) by (compute);
    assert(diff_gate_accepts(seq![w_a(), w_b(), fw_u()]) == false) by (compute);
}

pub proof fn pin_comm_gate_refuses_every_other_spelling()
    ensures
        comm_gate_accepts(seq![fw_21(), w_a(), w_b()]) == false,
        comm_gate_accepts(seq![fw_1(), fw_2(), w_a(), w_b()]) == false,
        comm_gate_accepts(seq![fw_12(), fw_3(), w_a(), w_b()]) == false,
        comm_gate_accepts(seq![fw_12(), w_a()]) == false,
        comm_gate_accepts(seq![fw_12(), w_a(), w_b(), fw_12()]) == true,
{
    assert(comm_gate_accepts(seq![fw_21(), w_a(), w_b()]) == false) by (compute);
    assert(comm_gate_accepts(seq![fw_1(), fw_2(), w_a(), w_b()]) == false) by (compute);
    assert(comm_gate_accepts(seq![fw_12(), fw_3(), w_a(), w_b()]) == false) by (compute);
    assert(comm_gate_accepts(seq![fw_12(), w_a()]) == false) by (compute);
    assert(comm_gate_accepts(seq![fw_12(), w_a(), w_b(), fw_12()]) == true) by (compute);
}

pub proof fn pin_comm_gate_is_order_free()
    ensures
        comm_gate_accepts(seq![fw_12(), w_a(), w_b()]),
        comm_gate_accepts(seq![w_a(), fw_12(), w_b()]),
        comm_gate_accepts(seq![w_a(), w_b(), fw_12()]),
        comm_gate_accepts(seq![w_a(), w_b()]) == false,
{
    assert(comm_gate_accepts(seq![fw_12(), w_a(), w_b()])) by (compute);
    assert(comm_gate_accepts(seq![w_a(), fw_12(), w_b()])) by (compute);
    assert(comm_gate_accepts(seq![w_a(), w_b(), fw_12()])) by (compute);
    assert(comm_gate_accepts(seq![w_a(), w_b()]) == false) by (compute);
}


// ──────────────── §9  every accepted sort flag: a proved comparator ────────
//
// §7/§8 leave `-h` (`human_size`) and the float spellings accepted but outside
// any ordering law. This section closes that: each accepted word now selects a
// key whose comparator is proved to be a total order (`lemma_nk_cmp_trans`,
// `lemma_nk_cmp_antisym`, `lemma_nk_cmp_decisive`), and the insertion sort over
// that comparator is proved ordered and a permutation — for BOTH keys, so `-n`,
// `-nr`, `-h` and `-hr` share one law. What is left over is not unproved
// behaviour but three MEASURED source findings, each pinned below: the fold's
// `-h` units are decimal where the shell's are binary; its `-n` key is
// `parse::<f64>` where the shell reads leading digits; and it accepts `-n -h`
// where the shell refuses the pair. `src/` is pinned by the rest of the
// manifest set, so the shipped behaviour stays and the divergence is proved
// rather than fixed.

// ───────────────────────────── §9  exact numeric keys ─────────────────────

pub struct NumKey {
    pub neg: bool,
    /// Decimal digits, most significant first, no leading zeros. Empty = zero.
    pub mant: Seq<int>,
    /// value = ± mant × 10^exp10
    pub exp10: int,
}

pub open spec fn key_zero() -> NumKey {
    NumKey { neg: false, mant: Seq::<int>::empty(), exp10: 0 }
}
pub open spec fn key_is_zero(k: NumKey) -> bool {
    k.mant.len() == 0
}
pub open spec fn key_mag(k: NumKey) -> int {
    k.exp10 + k.mant.len() as int
}
pub open spec fn digit_at(k: NumKey, i: int) -> int {
    if 0 <= i < k.mant.len() { k.mant[i] } else { 0int }
}
pub open spec fn int_max(a: int, b: int) -> int {
    if a > b { a } else { b }
}

/// Compare digit strings left to right, zero-padded, over `n` positions.
pub open spec fn cmp_digits(a: NumKey, b: NumKey, i: int, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0int
    } else if digit_at(a, i) == digit_at(b, i) {
        cmp_digits(a, b, i + 1, n - 1)
    } else if digit_at(a, i) < digit_at(b, i) {
        -1int
    } else {
        1int
    }
}

/// Compare magnitudes: the number of digits before the point first, then the
/// digits themselves.
pub open spec fn cmp_mag(a: NumKey, b: NumKey) -> int {
    if key_mag(a) < key_mag(b) {
        -1int
    } else if key_mag(a) > key_mag(b) {
        1int
    } else {
        cmp_digits(a, b, 0, int_max(a.mant.len() as int, b.mant.len() as int))
    }
}

/// The key comparison the sort uses: -1 / 0 / +1, always decided.
pub open spec fn nk_cmp(a: NumKey, b: NumKey) -> int {
    if key_is_zero(a) && key_is_zero(b) {
        0int
    } else if key_is_zero(a) {
        if b.neg { 1int } else { -1int }
    } else if key_is_zero(b) {
        if a.neg { -1int } else { 1int }
    } else if a.neg && !b.neg {
        -1int
    } else if !a.neg && b.neg {
        1int
    } else if a.neg {
        -cmp_mag(a, b)
    } else {
        cmp_mag(a, b)
    }
}

pub open spec fn nk_le(a: NumKey, b: NumKey) -> bool {
    nk_cmp(a, b) <= 0
}

pub proof fn lemma_cmp_digits_self(a: NumKey, b: NumKey, i: int, n: int)
    requires
        a.mant == b.mant,
        0 <= n,
    ensures
        cmp_digits(a, b, i, n) == 0int,
    decreases n,
{
    reveal(cmp_digits);
    if n > 0 {
        reveal(digit_at);
        lemma_cmp_digits_self(a, b, i + 1, n - 1);
    }
}

pub proof fn lemma_cmp_digits_antisym(a: NumKey, b: NumKey, i: int, n: int)
    requires
        0 <= n,
    ensures
        cmp_digits(a, b, i, n) == -cmp_digits(b, a, i, n),
    decreases n,
{
    reveal(cmp_digits);
    if n > 0 {
        if digit_at(a, i) == digit_at(b, i) {
            lemma_cmp_digits_antisym(a, b, i + 1, n - 1);
        }
    }
}

pub proof fn lemma_cmp_digits_decisive(a: NumKey, b: NumKey, i: int, n: int)
    requires
        0 <= n,
    ensures
        cmp_digits(a, b, i, n) == -1int || cmp_digits(a, b, i, n) == 0int || cmp_digits(a, b, i, n)
            == 1int,
    decreases n,
{
    reveal(cmp_digits);
    if n > 0 {
        if digit_at(a, i) == digit_at(b, i) {
            lemma_cmp_digits_decisive(a, b, i + 1, n - 1);
        }
    }
}

pub proof fn lemma_nk_cmp_self(k: NumKey)
    ensures
        nk_cmp(k, k) == 0int,
{
    reveal(nk_cmp);
    reveal(cmp_mag);
    reveal(key_mag);
    lemma_cmp_digits_self(k, k, 0, int_max(k.mant.len() as int, k.mant.len() as int));
}

pub proof fn lemma_cmp_mag_antisym(a: NumKey, b: NumKey)
    ensures
        cmp_mag(a, b) == -cmp_mag(b, a),
{
    reveal(cmp_mag);
    reveal(key_mag);
    lemma_cmp_digits_antisym(a, b, 0, int_max(a.mant.len() as int, b.mant.len() as int));
    if a.mant.len() as int >= b.mant.len() as int {
        assert(int_max(a.mant.len() as int, b.mant.len() as int) == a.mant.len() as int);
        assert(int_max(b.mant.len() as int, a.mant.len() as int) == a.mant.len() as int);
        assert(cmp_digits(b, a, 0, a.mant.len() as int) == -cmp_digits(a, b, 0, a.mant.len() as int));
    } else {
        assert(int_max(a.mant.len() as int, b.mant.len() as int) == b.mant.len() as int);
        assert(int_max(b.mant.len() as int, a.mant.len() as int) == b.mant.len() as int);
        assert(cmp_digits(b, a, 0, b.mant.len() as int) == -cmp_digits(a, b, 0, b.mant.len() as int));
    }
}

pub proof fn lemma_nk_cmp_antisym(a: NumKey, b: NumKey)
    ensures
        nk_cmp(a, b) == -nk_cmp(b, a),
{
    reveal(nk_cmp);
    reveal(key_is_zero);
    lemma_cmp_mag_antisym(a, b);
}

pub proof fn lemma_nk_cmp_decisive(a: NumKey, b: NumKey)
    ensures
        nk_cmp(a, b) == -1int || nk_cmp(a, b) == 0int || nk_cmp(a, b) == 1int,
{
    reveal(nk_cmp);
    reveal(cmp_mag);
    lemma_cmp_digits_decisive(a, b, 0, int_max(a.mant.len() as int, b.mant.len() as int));
}

/// Transitivity of the comparison: `a <= b <= c` implies `a <= c`. This is what
/// makes the key order a total order (decisive + reflexive + antisymmetric +
/// transitive), not merely a decidable heap.
pub proof fn lemma_cmp_digits_le_trans(a: NumKey, b: NumKey, c: NumKey, i: int, n: int)
    requires
        0 <= n,
        cmp_digits(a, b, i, n) <= 0,
        cmp_digits(b, c, i, n) <= 0,
    ensures
        cmp_digits(a, c, i, n) <= 0,
    decreases n,
{
    reveal(cmp_digits);
    if n > 0 {
        if digit_at(a, i) == digit_at(b, i) {
            if digit_at(b, i) == digit_at(c, i) {
                lemma_cmp_digits_le_trans(a, b, c, i + 1, n - 1);
            }
        } else if digit_at(b, i) == digit_at(c, i) {
        } else {
        }
    }
}

/// Beyond a key's digits every position reads 0, so a comparison over an
/// all-zero range is a tie.
proof fn lemma_cmp_digits_zeros(a: NumKey, b: NumKey, i: int, n: int)
    requires
        i >= a.mant.len() as int,
        i >= b.mant.len() as int,
        0 <= n,
    ensures
        cmp_digits(a, b, i, n) == 0int,
    decreases n,
{
    reveal(cmp_digits);
    reveal(digit_at);
    if n > 0 {
        lemma_cmp_digits_zeros(a, b, i + 1, n - 1);
    }
}

/// Padding a comparison with extra positions cannot change its answer.
proof fn lemma_cmp_digits_pad(a: NumKey, b: NumKey, i: int, n1: int, n2: int)
    requires
        0 <= n1,
        0 <= n2,
        n1 >= a.mant.len() as int - i,
        n1 >= b.mant.len() as int - i,
        n2 >= n1,
    ensures
        cmp_digits(a, b, i, n1) == cmp_digits(a, b, i, n2),
    decreases n1,
{
    reveal(cmp_digits);
    reveal(digit_at);
    if n1 == 0 {
        lemma_cmp_digits_zeros(a, b, i, n2);
    } else if n2 == 0 {
    } else if digit_at(a, i) == digit_at(b, i) {
        lemma_cmp_digits_pad(a, b, i + 1, n1 - 1, n2 - 1);
    }
}

pub proof fn lemma_cmp_mag_le_trans(a: NumKey, b: NumKey, c: NumKey)
    requires
        cmp_mag(a, b) <= 0,
        cmp_mag(b, c) <= 0,
    ensures
        cmp_mag(a, c) <= 0,
{
    reveal(cmp_mag);
    reveal(key_mag);
    if key_mag(a) < key_mag(b) {
    } else if key_mag(a) > key_mag(b) {
    } else if key_mag(b) < key_mag(c) {
    } else if key_mag(b) > key_mag(c) {
    } else {
        let nab = int_max(a.mant.len() as int, b.mant.len() as int);
        let nbc = int_max(b.mant.len() as int, c.mant.len() as int);
        let n = int_max(int_max(a.mant.len() as int, b.mant.len() as int), c.mant.len() as int);
        assert(n >= nab);
        assert(n >= nbc);
        assert(cmp_digits(a, b, 0, n) == cmp_digits(a, b, 0, nab)) by {
            lemma_cmp_digits_pad(a, b, 0, nab, n);
        }
        assert(cmp_digits(b, c, 0, n) == cmp_digits(b, c, 0, nbc)) by {
            lemma_cmp_digits_pad(b, c, 0, nbc, n);
        }
        lemma_cmp_digits_le_trans(a, b, c, 0, n);
        let nac = int_max(a.mant.len() as int, c.mant.len() as int);
        assert(cmp_digits(a, c, 0, nac) == cmp_digits(a, c, 0, n)) by {
            lemma_cmp_digits_pad(a, c, 0, nac, n);
        }
    }
}

pub proof fn lemma_nk_cmp_trans(a: NumKey, b: NumKey, c: NumKey)
    requires
        nk_cmp(a, b) <= 0,
        nk_cmp(b, c) <= 0,
    ensures
        nk_cmp(a, c) <= 0,
{
    reveal(nk_cmp);
    reveal(key_is_zero);
    if key_is_zero(a) && key_is_zero(b) {
    } else if key_is_zero(a) {
    } else if key_is_zero(b) {
    } else if key_is_zero(c) {
    } else if a.neg && !b.neg {
    } else if !a.neg && b.neg {
    } else if b.neg && !c.neg {
    } else if !b.neg && c.neg {
    } else if a.neg && c.neg {
        lemma_cmp_mag_antisym(b, c);
        lemma_cmp_mag_antisym(a, b);
        lemma_cmp_mag_le_trans(c, b, a);
        lemma_cmp_mag_antisym(c, a);
    } else if !a.neg && !c.neg {
        lemma_cmp_mag_le_trans(a, b, c);
    }
}

// ── parsing: `parse::<f64>`'s decimal grammar, exactly ──

pub open spec fn is_dec_digit(b: int) -> bool {
    48int <= b <= 57int
}
pub open spec fn is_dot(b: int) -> bool {
    b == 46int
}
pub open spec fn is_exp_mark(b: int) -> bool {
    b == 101int || b == 69int
}
pub open spec fn is_sign(b: int) -> bool {
    b == 45int || b == 43int
}

pub open spec fn digits_end(w: Seq<int>, i: int) -> int
    decreases w.len() - i,
{
    if i < w.len() && is_dec_digit(w[i]) { digits_end(w, i + 1) } else { i }
}

/// Digits `[i, e)` as values, leading zeros dropped once `started`.
pub open spec fn digits_seq(w: Seq<int>, i: int, e: int, started: bool) -> Seq<int>
    decreases e - i,
{
    if i >= e {
        Seq::<int>::empty()
    } else if !started && w[i] == 48int {
        digits_seq(w, i + 1, e, started)
    } else {
        seq![w[i] - 48int] + digits_seq(w, i + 1, e, true)
    }
}

/// The integer value of the digits `[i, e)`.
pub open spec fn digits_num(w: Seq<int>, i: int, e: int, acc: int) -> int
    decreases e - i,
{
    if i >= e { acc } else { digits_num(w, i + 1, e, acc * 10int + (w[i] - 48int)) }
}

pub open spec fn has_digit(w: Seq<int>, i: int, e: int) -> bool {
    i < e
}

/// The whole-string key for `parse::<f64>` on the decimal grammar (sign, digits,
/// optional fraction, optional exponent). Anything outside the grammar — the
/// `inf`/`NaN` keywords, whitespace, hex — reads as zero, which is the
/// `unwrap_or(0.0)` fallback.
pub open spec fn dec_key(w: Seq<int>) -> NumKey {
    let i0 = if w.len() > 0 && is_sign(w[0]) { 1 } else { 0 };
    let neg = w.len() > 1 && w[0] == 45int;
    let ie = digits_end(w, i0);
    let has_int = has_digit(w, i0, ie);
    let dot = ie < w.len() && is_dot(w[ie]);
    let fe = if dot { digits_end(w, ie + 1) } else { ie };
    let has_frac = dot && has_digit(w, ie + 1, fe);
    let mant_int = digits_seq(w, i0, ie, false);
    let mant_frac = if dot { digits_seq(w, ie + 1, fe, false) } else { Seq::<int>::empty() };
    let mant = if has_int { mant_int + mant_frac } else { mant_frac };
    let f = if dot { fe } else { ie };
    let has_exp = f < w.len() && is_exp_mark(w[f]);
    let e_sign = if has_exp && f + 1 < w.len() && is_sign(w[f + 1]) { f + 1 } else { f };
    let ei = if has_exp { e_sign + 1 } else { f };
    let ee = digits_end(w, ei);
    let has_exp_digits = has_exp && has_digit(w, ei, ee);
    let exp_ok = has_exp && has_exp_digits && ee == w.len();
    let exp_mag = digits_num(w, ei, ee, 0);
    let exp_val = if has_exp && e_sign > f && w[f + 1] == 45int { -exp_mag } else { exp_mag };
    let tail_ok = if has_exp { exp_ok } else { f == w.len() };
    if !(has_int || has_frac) || !tail_ok {
        key_zero()
    } else {
        NumKey {
            neg: neg,
            mant: mant,
            exp10: (if dot { -(fe - (ie + 1)) } else { 0 }) + (if has_exp { exp_val } else { 0 }),
        }
    }
}

pub open spec fn is_ws(b: int) -> bool {
    b == 32int || b == 9int || b == 10int || b == 13int
}

pub open spec fn trim_start(w: Seq<int>, i: int) -> int
    decreases w.len() - i,
{
    if i < w.len() && is_ws(w[i]) { trim_start(w, i + 1) } else { i }
}

pub open spec fn trim_end(w: Seq<int>, i: int) -> int
    decreases i,
{
    if i > 0 && is_ws(w[i - 1]) { trim_end(w, i - 1) } else { i }
}

pub open spec fn sub(w: Seq<int>, i: int, e: int) -> Seq<int>
    decreases e - i,
{
    if i >= e { Seq::<int>::empty() } else { seq![w[i]] + sub(w, i + 1, e) }
}

/// `human_size`'s multiplier: the last byte of the trimmed line selects it.
pub open spec fn human_shift(last: int) -> int {
    if last == 75int || last == 107int {
        3int
    } else if last == 77int || last == 109int {
        6int
    } else if last == 71int {
        9int
    } else if last == 84int {
        12int
    } else {
        0int
    }
}

pub open spec fn has_suffix(last: int) -> bool {
    last == 75int || last == 107int || last == 77int || last == 109int || last == 71int || last == 84int
}

pub open spec fn shift_key(k: NumKey, e: int) -> NumKey {
    if key_is_zero(k) { k } else { NumKey { neg: k.neg, mant: k.mant, exp10: k.exp10 + e } }
}

/// The `-h` key: `human_size(line)`, i.e. `trim(line)` with an optional
/// K/M/G/T/k/m suffix, the prefix parsed as a number, times 10^(3·unit).
pub open spec fn human_key(w: Seq<int>) -> NumKey {
    let b = trim_start(w, 0);
    let e = trim_end(w, w.len() as int);
    if e <= b {
        key_zero()
    } else {
        let last = w[e - 1];
        let end = if has_suffix(last) { e - 1 } else { e };
        shift_key(
            dec_key(sub(w, b, end)),
            if has_suffix(last) { human_shift(last) } else { 0int },
        )
    }
}

/// Which branch the pass takes: `if numeric { .. } else if human { .. } else { .. }`.
pub open spec fn sort_branch(numeric: bool, human: bool) -> int {
    if numeric { 0int } else if human { 1int } else { 2int }
}

// ── the key sort is in the main file, over the existing `cnt`/`rev` models ──

// ── the sort, by whichever key the flags selected ──
//
// One insertion sort, two keys: `sel_key(w, false)` is the `-n` decimal key,
// `sel_key(w, true)` is `human_size`'s. The law is proved once with the key as
// a parameter, so `-n`, `-nr`, `-h` and `-hr` all get the same result.

pub open spec fn sel_key(w: Word, mode: int) -> NumKey {
    if mode == 1int {
        human_key(w)
    } else if mode == 2int {
        sh_num_key(w)
    } else {
        dec_key(w)
    }
}

/// Insert before the first line whose key is at least the new line's — `>=`,
/// not `>`, which is what keeps equal keys in input order (the emitted
/// `sort_by` is stable).
pub open spec fn ins_s(x: Word, ys: Seq<Word>, mode: int) -> Seq<Word>
    decreases ys.len(),
{
    if ys.len() == 0 {
        seq![x]
    } else if nk_cmp(sel_key(ys[0], mode), sel_key(x, mode)) >= 0 {
        seq![x] + ys
    } else {
        seq![ys[0]] + ins_s(x, ys.skip(1), mode)
    }
}

pub open spec fn sort_s(xs: Seq<Word>, mode: int) -> Seq<Word>
    decreases xs.len(),
{
    if xs.len() == 0 {
        Seq::<Word>::empty()
    } else {
        ins_s(xs[0], sort_s(xs.skip(1), mode), mode)
    }
}

/// Ascending by the selected key (adjacent pairs, the shape §5/§7 use).
pub open spec fn asc_s(ys: Seq<Word>, mode: int) -> bool {
    forall|k: int|
        0 <= k < ys.len() - 1 ==> #[trigger] nk_cmp(sel_key(ys[k], mode), sel_key(ys[k + 1], mode))
            <= 0
}

pub open spec fn desc_s(ys: Seq<Word>, mode: int) -> bool {
    forall|k: int|
        0 <= k < ys.len() - 1 ==> #[trigger] nk_cmp(sel_key(ys[k], mode), sel_key(ys[k + 1], mode))
            >= 0
}

proof fn lemma_asc_s_tail(ys: Seq<Word>, mode: int)
    requires
        asc_s(ys, mode),
        ys.len() >= 1,
    ensures
        asc_s(ys.skip(1), mode),
{
    lemma_skip_len(ys);
    assert forall|k: int|
        0 <= k < ys.skip(1).len() - 1
        implies #[trigger] nk_cmp(sel_key(ys.skip(1)[k], mode), sel_key(ys.skip(1)[k + 1], mode))
            <= 0 by {
        if 0 <= k < ys.skip(1).len() - 1 {
            lemma_skip_index(ys, k);
            lemma_skip_index(ys, k + 1);
        }
    }
}

proof fn lemma_asc_s_cons(x: Word, ys: Seq<Word>, mode: int)
    requires
        ys.len() >= 1,
        nk_cmp(sel_key(x, mode), sel_key(ys[0], mode)) <= 0,
        asc_s(ys, mode),
    ensures
        asc_s(seq![x] + ys, mode),
{
    assert forall|k: int|
        0 <= k < (seq![x] + ys).len() - 1
        implies #[trigger] nk_cmp(
            sel_key((seq![x] + ys)[k], mode),
            sel_key((seq![x] + ys)[k + 1], mode),
        ) <= 0 by {
        if 0 <= k < (seq![x] + ys).len() - 1 {
            if k == 0 {
                lemma_cons_zero(x, ys);
                lemma_cons_index(x, ys, 0);
            } else {
                lemma_cons_index(x, ys, k - 1);
                lemma_cons_index(x, ys, k);
                assert((seq![x] + ys)[k] == ys[k - 1]);
                assert((seq![x] + ys)[k + 1] == ys[k]);
            }
        }
    }
}

/// The insertion step keeps the order: the pair at the insertion point is
/// ordered because the search stopped there, and the rest is the tail's order.
proof fn lemma_ins_s_sorted(x: Word, ys: Seq<Word>, mode: int)
    requires
        asc_s(ys, mode),
    ensures
        asc_s(ins_s(x, ys, mode), mode),
    decreases ys.len(),
{
    reveal(ins_s);
    if ys.len() == 0 {
        assert(asc_s(seq![x], mode));
    } else if nk_cmp(sel_key(ys[0], mode), sel_key(x, mode)) >= 0 {
        assert(ins_s(x, ys, mode) == seq![x] + ys);
        lemma_nk_cmp_antisym(sel_key(x, mode), sel_key(ys[0], mode));
        lemma_asc_s_cons(x, ys, mode);
    } else {
        assert(ins_s(x, ys, mode) == seq![ys[0]] + ins_s(x, ys.skip(1), mode));
        lemma_asc_s_tail(ys, mode);
        lemma_ins_s_sorted(x, ys.skip(1), mode);
        lemma_skip_len(ys);
        assert(nk_cmp(sel_key(ys[0], mode), sel_key(x, mode)) < 0);
        let r = ins_s(x, ys.skip(1), mode);
        assert(r.len() >= 1);
        assert(nk_cmp(sel_key(ys[0], mode), sel_key(r[0], mode)) <= 0);
        lemma_asc_s_cons(ys[0], r, mode);
    }
}

proof fn lemma_ins_s_len(x: Word, ys: Seq<Word>, mode: int)
    ensures
        ins_s(x, ys, mode).len() == ys.len() + 1,
    decreases ys.len(),
{
    reveal(ins_s);
    if ys.len() == 0 {
    } else if nk_cmp(sel_key(ys[0], mode), sel_key(x, mode)) >= 0 {
        assert(ins_s(x, ys, mode) == seq![x] + ys);
    } else {
        assert(ins_s(x, ys, mode) == seq![ys[0]] + ins_s(x, ys.skip(1), mode));
        lemma_ins_s_len(x, ys.skip(1), mode);
        lemma_skip_len(ys);
    }
}

proof fn lemma_ins_s_cnt(x: Word, y: Word, ys: Seq<Word>, mode: int)
    ensures
        cnt(x, ins_s(y, ys, mode)) == cnt(x, ys) + (if x == y { 1int } else { 0int }),
    decreases ys.len(),
{
    reveal(ins_s);
    reveal(cnt);
    if ys.len() == 0 {
        lemma_cnt_cons(x, y, Seq::<Word>::empty());
    } else if nk_cmp(sel_key(ys[0], mode), sel_key(y, mode)) >= 0 {
        assert(ins_s(y, ys, mode) == seq![y] + ys);
        lemma_cnt_cons(x, y, ys);
    } else {
        assert(ins_s(y, ys, mode) == seq![ys[0]] + ins_s(y, ys.skip(1), mode));
        lemma_cnt_cons(x, ys[0], ins_s(y, ys.skip(1), mode));
        lemma_ins_s_cnt(x, y, ys.skip(1), mode);
        lemma_cnt_peel(x, ys);
    }
}

/// **The ordering law.** The output is ordered by the selected key and is a
/// permutation of the input — for either key, so `-n` and `-h` share it.
pub proof fn sort_s_is_ordered_and_a_permutation(xs: Seq<Word>, mode: int)
    ensures
        asc_s(sort_s(xs, mode), mode),
        forall|x: Word| #[trigger] cnt(x, sort_s(xs, mode)) == cnt(x, xs),
        sort_s(xs, mode).len() == xs.len(),
    decreases xs.len(),
{
    reveal(sort_s);
    if xs.len() == 0 {
        assert(asc_s(sort_s(xs, mode), mode));
    } else {
        sort_s_is_ordered_and_a_permutation(xs.skip(1), mode);
        lemma_ins_s_sorted(xs[0], sort_s(xs.skip(1), mode), mode);
        lemma_ins_s_len(xs[0], sort_s(xs.skip(1), mode), mode);
        lemma_skip_len(xs);
        assert forall|x: Word| #[trigger] cnt(x, sort_s(xs, mode)) == cnt(x, xs) by {
            lemma_ins_s_cnt(x, xs[0], sort_s(xs.skip(1), mode), mode);
            lemma_cnt_peel(x, xs);
        }
    }
}

proof fn lemma_rev_desc_s(ys: Seq<Word>, mode: int)
    requires
        asc_s(ys, mode),
    ensures
        desc_s(rev(ys), mode),
{
    lemma_rev_len(ys);
    assert forall|k: int|
        0 <= k < rev(ys).len() - 1
        implies #[trigger] nk_cmp(sel_key(rev(ys)[k], mode), sel_key(rev(ys)[k + 1], mode))
            >= 0 by {
        if 0 <= k < rev(ys).len() - 1 {
            lemma_rev_index(ys, k);
            lemma_rev_index(ys, k + 1);
            let d = ys.len() - 2 - k;
            assert(0 <= d < ys.len() - 1);
            assert(nk_cmp(sel_key(ys[d], mode), sel_key(ys[d + 1], mode)) <= 0);
            assert(rev(ys)[k] == ys[d + 1]);
            assert(rev(ys)[k + 1] == ys[d]);
            lemma_nk_cmp_antisym(sel_key(ys[d], mode), sel_key(ys[d + 1], mode));
        }
    }
}

/// **The `-r` half.** Sorting by the selected key and then reversing descends
/// by that key, and the reverse keeps the multiset.
pub proof fn sort_s_reversed_is_descending(xs: Seq<Word>, mode: int)
    ensures
        desc_s(rev(sort_s(xs, mode)), mode),
        forall|x: Word| #[trigger] cnt(x, rev(sort_s(xs, mode))) == cnt(x, xs),
        rev(sort_s(xs, mode)).len() == xs.len(),
{
    sort_s_is_ordered_and_a_permutation(xs, mode);
    lemma_rev_desc_s(sort_s(xs, mode), mode);
    lemma_rev_len(sort_s(xs, mode));
    assert forall|x: Word| #[trigger] cnt(x, rev(sort_s(xs, mode))) == cnt(x, xs) by {
        lemma_rev_cnt(x, sort_s(xs, mode));
    }
}

// ── pins: the keys on concrete spellings, and what they disagree about ──

pub open spec fn wd_15() -> Word { seq![49int, 46int, 53int] }      // 1.5
pub open spec fn wd_2() -> Word { seq![50int] }                     // 2
pub open spec fn wd_10() -> Word { seq![49int, 48int] }             // 10
pub open spec fn wd_1000() -> Word { seq![49int, 48int, 48int, 48int] } // 1000
pub open spec fn wd_500() -> Word { seq![53int, 48int, 48int] }     // 500
pub open spec fn wd_999() -> Word { seq![57int, 57int, 57int] }     // 999
pub open spec fn wd_1k() -> Word { seq![49int, 75int] }             // 1K
pub open spec fn wd_15k() -> Word { seq![49int, 46int, 53int, 75int] } // 1.5K
pub open spec fn wd_1e3() -> Word { seq![49int, 101int, 51int] }    // 1e3
pub open spec fn wd_abc() -> Word { seq![97int, 98int, 99int] }     // abc
pub open spec fn wd_inf() -> Word { seq![105int, 110int, 102int] }  // inf
pub open spec fn wd_neg3() -> Word { seq![45int, 51int] }           // -3
pub open spec fn wd_2m() -> Word { seq![32int, 50int, 77int, 32int] } // " 2M "
pub open spec fn wd_150() -> Word { seq![49int, 46int, 53int, 48int] } // 1.50

/// `parse::<f64>`'s value for the decimal grammar, as the key: `1.5`, `2`,
/// `-3`, `1e3`, `.5` and `5.` all decode to their exact value.
pub proof fn pin_dec_key_reads_decimals_and_exponents()
    ensures
        dec_key(wd_15()) == (NumKey { neg: false, mant: seq![1int, 5int], exp10: -1int }),
        dec_key(wd_2()) == (NumKey { neg: false, mant: seq![2int], exp10: 0int }),
        dec_key(wd_neg3()) == (NumKey { neg: true, mant: seq![3int], exp10: 0int }),
        dec_key(wd_1e3()) == (NumKey { neg: false, mant: seq![1int], exp10: 3int }),
        dec_key(seq![46int, 53int]) == (NumKey { neg: false, mant: seq![5int], exp10: -1int }),
        dec_key(seq![53int, 46int]) == (NumKey { neg: false, mant: seq![5int], exp10: 0int }),
{
    assert(dec_key(wd_15()) == (NumKey { neg: false, mant: seq![1int, 5int], exp10: -1int }))
        by (compute);
    assert(dec_key(wd_2()) == (NumKey { neg: false, mant: seq![2int], exp10: 0int })) by (compute);
    assert(dec_key(wd_neg3()) == (NumKey { neg: true, mant: seq![3int], exp10: 0int }))
        by (compute);
    assert(dec_key(wd_1e3()) == (NumKey { neg: false, mant: seq![1int], exp10: 3int }))
        by (compute);
    assert(dec_key(seq![46int, 53int]) == (NumKey { neg: false, mant: seq![5int], exp10: -1int }))
        by (compute);
    assert(dec_key(seq![53int, 46int]) == (NumKey { neg: false, mant: seq![5int], exp10: 0int }))
        by (compute);
}

/// The fallback: a line outside the grammar reads as 0, which is
/// `unwrap_or(0.0)`. `inf` is in here: the fold's `parse::<f64>` reads it as
/// infinity, the key model reads 0 — the residual the header names.
pub proof fn pin_dec_key_falls_back_to_zero()
    ensures
        dec_key(wd_abc()) == key_zero(),
        dec_key(wd_inf()) == key_zero(),
        dec_key(seq![49int, 46int, 53int, 120int]) == key_zero(),
        dec_key(Seq::<int>::empty()) == key_zero(),
        dec_key(seq![32int, 49int]) == key_zero(),
{
    assert(dec_key(wd_abc()) == key_zero()) by (compute);
    assert(dec_key(wd_inf()) == key_zero()) by (compute);
    assert(dec_key(seq![49int, 46int, 53int, 120int]) == key_zero()) by (compute);
    assert(dec_key(Seq::<int>::empty()) == key_zero()) by (compute);
    assert(dec_key(seq![32int, 49int]) == key_zero()) by (compute);
}

/// `human_size`: `trim`, an optional K/M/G/T/k/m suffix, the prefix parsed,
/// times 10^(3·unit). `1.5K` is 1500, not 1536.
pub proof fn pin_human_key_reads_the_suffix()
    ensures
        human_key(wd_1k()) == (NumKey { neg: false, mant: seq![1int], exp10: 3int }),
        human_key(wd_15k()) == (NumKey { neg: false, mant: seq![1int, 5int], exp10: 2int }),
        human_key(wd_2m()) == (NumKey { neg: false, mant: seq![2int], exp10: 6int }),
        human_key(wd_abc()) == key_zero(),
        human_key(seq![49int, 103int]) == key_zero(),
{
    assert(human_key(wd_1k()) == (NumKey { neg: false, mant: seq![1int], exp10: 3int }))
        by (compute);
    assert(human_key(wd_15k()) == (NumKey { neg: false, mant: seq![1int, 5int], exp10: 2int }))
        by (compute);
    assert(human_key(wd_2m()) == (NumKey { neg: false, mant: seq![2int], exp10: 6int }))
        by (compute);
    assert(human_key(wd_abc()) == key_zero()) by (compute);
    // lowercase `g` is not a suffix for `human_size` (only K/M/G/T and k/m)
    assert(human_key(seq![49int, 103int]) == key_zero()) by (compute);
}

/// The comparator orders the spellings the way the fold's `sort_by` does:
/// `1.5 < 2 < 10`, `-3` first, `1.5` and `1.50` tie, `1K` ties with `1000`.
pub proof fn pin_key_order_on_the_spellings()
    ensures
        nk_cmp(dec_key(wd_15()), dec_key(wd_2())) < 0,
        nk_cmp(dec_key(wd_2()), dec_key(wd_10())) < 0,
        nk_cmp(dec_key(wd_neg3()), dec_key(wd_15())) < 0,
        nk_cmp(dec_key(wd_15()), dec_key(wd_150())) == 0,
        nk_cmp(human_key(wd_1k()), human_key(wd_1000())) == 0,
        nk_cmp(human_key(wd_500()), human_key(wd_1k())) < 0,
{
    assert(nk_cmp(dec_key(wd_15()), dec_key(wd_2())) < 0) by (compute);
    assert(nk_cmp(dec_key(wd_2()), dec_key(wd_10())) < 0) by (compute);
    assert(nk_cmp(dec_key(wd_neg3()), dec_key(wd_15())) < 0) by (compute);
    assert(nk_cmp(dec_key(wd_15()), dec_key(wd_150())) == 0) by (compute);
    assert(nk_cmp(human_key(wd_1k()), human_key(wd_1000())) == 0) by (compute);
    assert(nk_cmp(human_key(wd_500()), human_key(wd_1k())) < 0) by (compute);
}

/// The `-n` output on a float file: `1.5, 2, 10`, and `1.5`/`1.50` keep input
/// order (the emitted `sort_by` is stable).
pub proof fn pin_sort_s_numeric_orders_floats()
    ensures
        sort_s(seq![wd_15(), wd_10(), wd_2()], 0) == seq![wd_15(), wd_2(), wd_10()],
        sort_s(seq![wd_15(), wd_150()], 0) == seq![wd_15(), wd_150()],
        asc_s(sort_s(seq![wd_15(), wd_10(), wd_2()], 0), 0),
{
    sort_s_is_ordered_and_a_permutation(seq![wd_15(), wd_10(), wd_2()], 0);
    assert(sort_s(seq![wd_15(), wd_10(), wd_2()], 0) == seq![wd_15(), wd_2(), wd_10()])
        by (compute);
    assert(sort_s(seq![wd_15(), wd_150()], 0) == seq![wd_15(), wd_150()]) by (compute);
}

/// The `-h` output on a mixed file: `500, 1K, 1000` — `1K` ties with `1000`
/// and stability keeps the input order.
pub proof fn pin_sort_s_human_orders_sizes()
    ensures
        sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1) == seq![wd_500(), wd_1k(), wd_1000()],
        asc_s(sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1), 1),
{
    sort_s_is_ordered_and_a_permutation(seq![wd_1k(), wd_1000(), wd_500()], 1);
    assert(sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1)
        == seq![wd_500(), wd_1k(), wd_1000()]) by (compute);
}

/// The `-r` half on the same file: the reverse descends and keeps the multiset.
pub proof fn pin_sort_s_reversed_descends()
    ensures
        rev(sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1))
            == seq![wd_1000(), wd_1k(), wd_500()],
        desc_s(rev(sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1)), 1),
{
    sort_s_reversed_is_descending(seq![wd_1k(), wd_1000(), wd_500()], 1);
    assert(rev(sort_s(seq![wd_1k(), wd_1000(), wd_500()], 1))
        == seq![wd_1000(), wd_1k(), wd_500()]) by (compute);
}

// ── the shell's side of the same spellings: `sort -h` and `sort -n` ──
//
// These are the shell's rules, stated apart from the fold's key so the two can
// be compared: `sort -h` uses 1024-based units, `sort -n` reads leading digits
// and has no exponent form.

pub open spec fn gnu_unit(last: int) -> int {
    if last == 75int || last == 107int {
        1int
    } else if last == 77int || last == 109int {
        2int
    } else if last == 71int {
        3int
    } else if last == 84int {
        4int
    } else {
        0int
    }
}

pub open spec fn gnu_mult(u: int) -> int {
    if u == 0 {
        1int
    } else if u == 1 {
        1024int
    } else if u == 2 {
        1048576int
    } else if u == 3 {
        1073741824int
    } else {
        1099511627776int
    }
}

/// `sort -h`'s value for an integer-prefixed line: the prefix times 1024^unit.
pub open spec fn gnu_human_val(w: Seq<int>) -> int {
    let b = trim_start(w, 0);
    let e = trim_end(w, w.len() as int);
    if e <= b {
        0int
    } else if has_suffix(w[e - 1]) {
        digits_num(w, b, e - 1, 0) * gnu_mult(gnu_unit(w[e - 1]))
    } else {
        digits_num(w, b, e, 0)
    }
}

/// `sort -n`'s value: leading blanks, optional sign, digits, optional fraction
/// — and nothing else, so `1e3` reads as 1 and `inf` as 0.
pub open spec fn shell_num_val(w: Seq<int>) -> int {
    let b = trim_start(w, 0);
    let i = if b < w.len() as int && is_sign(w[b]) { b + 1 } else { b };
    let e = digits_end(w, i);
    let m = digits_num(w, i, e, 0);
    if b < w.len() as int && w[b] == 45int { -m } else { m }
}

/// **Finding (pinned).**  The fold's `-h` multiplier is DECIMAL
/// (`human_size`'s `1e3`), the shell's is BINARY: `1K` is 1000 for the fold and
/// 1024 for `sort -h`. So `1K` and `1000` TIE for the fold (stability keeps the
/// input order) while the shell orders `1000` first. The fold's `-h` output is
/// therefore wrong against the shell whenever units mix.
pub proof fn pin_human_key_disagrees_with_the_shell_on_mixed_units()
    ensures
        nk_cmp(human_key(wd_1k()), human_key(wd_1000())) == 0,
        gnu_human_val(wd_1k()) == 1024int,
        gnu_human_val(wd_1000()) == 1000int,
        gnu_human_val(wd_1k()) > gnu_human_val(wd_1000()),
        sort_s(seq![wd_1k(), wd_1000()], 1) == seq![wd_1k(), wd_1000()],
{
    assert(nk_cmp(human_key(wd_1k()), human_key(wd_1000())) == 0) by (compute);
    assert(gnu_human_val(wd_1k()) == 1024int) by (compute);
    assert(gnu_human_val(wd_1000()) == 1000int) by (compute);
    assert(gnu_human_val(wd_1k()) > gnu_human_val(wd_1000())) by (compute);
    assert(sort_s(seq![wd_1k(), wd_1000()], 1) == seq![wd_1k(), wd_1000()]) by (compute);
}

/// **Finding (pinned).**  The fold's `-n` key is `parse::<f64>`, which accepts
/// exponent forms; `sort -n` reads leading digits only. `1e3` is 1000 for the
/// fold and 1 for the shell, so the two disagree on `1e3` versus `999`.
pub proof fn pin_numeric_key_accepts_exponents_where_the_shell_does_not()
    ensures
        dec_key(wd_1e3()) == (NumKey { neg: false, mant: seq![1int], exp10: 3int }),
        shell_num_val(wd_1e3()) == 1int,
        shell_num_val(wd_999()) == 999int,
        sort_s(seq![wd_1e3(), wd_999()], 0) == seq![wd_999(), wd_1e3()],
        nk_cmp(dec_key(wd_1e3()), dec_key(wd_999())) > 0,
{
    assert(dec_key(wd_1e3()) == (NumKey { neg: false, mant: seq![1int], exp10: 3int }))
        by (compute);
    assert(shell_num_val(wd_1e3()) == 1int) by (compute);
    assert(shell_num_val(wd_999()) == 999int) by (compute);
    assert(sort_s(seq![wd_1e3(), wd_999()], 0) == seq![wd_999(), wd_1e3()]) by (compute);
    assert(nk_cmp(dec_key(wd_1e3()), dec_key(wd_999())) > 0) by (compute);
}

/// **Finding (pinned).**  `sort -n -h` (or `-h -n`) is an error in the shell
/// ("options are incompatible"); the fold's flag loop accepts both words and
/// the pass takes the NUMERIC branch, so it silently folds a command the shell
/// would refuse. The order the fold ignores is a second divergence: the shell's
/// last-wins rule would make `-n -h` human.
pub proof fn pin_both_numeric_flags_are_accepted_where_the_shell_refuses()
    ensures
        decode_flags(seq![fw_n(), fw_h()], 0, false, false, false) == Some((true, true, false)),
        decode_flags(seq![fw_h(), fw_n()], 0, false, false, false) == Some((true, true, false)),
        sort_branch(true, true) == 0int,
        sort_branch(false, true) == 1int,
{
    assert(decode_flags(seq![fw_n(), fw_h()], 0, false, false, false)
        == Some((true, true, false))) by (compute);
    assert(decode_flags(seq![fw_h(), fw_n()], 0, false, false, false)
        == Some((true, true, false))) by (compute);
    reveal(sort_branch);
}

// ── the gate and the laws compose: no accepted flag is unclassified ──

/// **Nothing left unclassified.**  Whatever the fold's flag loop accepts, the
/// comparator it selects is one with a proved ordering law: `sort_branch` 0 is
/// `sel_key(·, false)` (§9's decimal key, with the reverse step of
/// `sort_s_reversed_is_descending`), 1 is `sel_key(·, true)` (`human_size`), and
/// 2 is the byte order of §5's `sort_is_a_sorted_permutation`. The two keys
/// share one law because `sort_s` takes the key as a parameter, so the theorem
/// needs no case analysis beyond the branch index.
pub proof fn every_accepted_flag_selects_a_proved_comparator(
    ws: Seq<Word>,
    n: bool,
    h: bool,
    r: bool,
    lines: Seq<Word>,
)
    requires
        decode_flags(ws, 0, false, false, false) == Some((n, h, r)),
    ensures
        0int <= sort_branch(n, h) <= 2int,
        sort_branch(n, h) == 0int ==> asc_s(sort_s(lines, 0), 0),
        sort_branch(n, h) == 1int ==> asc_s(sort_s(lines, 1), 1),
        sort_branch(n, h) == 0int ==> desc_s(rev(sort_s(lines, 0)), 0),
        sort_branch(n, h) == 1int ==> desc_s(rev(sort_s(lines, 1)), 1),
        sort_branch(n, h) == 0int
            ==> (forall|x: Word| #[trigger] cnt(x, sort_s(lines, 0)) == cnt(x, lines)),
        sort_branch(n, h) == 1int
            ==> (forall|x: Word| #[trigger] cnt(x, sort_s(lines, 1)) == cnt(x, lines)),
{
    reveal(sort_branch);
    sort_s_is_ordered_and_a_permutation(lines, 0);
    sort_s_is_ordered_and_a_permutation(lines, 1);
    sort_s_reversed_is_descending(lines, 0);
    sort_s_reversed_is_descending(lines, 1);
}
// ──────── §10  `native_sort_file_stmt`: `__sh_num`'s leading-number key ─────
//
// The last NOT PROVED row of this cluster, closed. The `sort FILE` fold is a
// DIFFERENT command from §7's literal-pipeline fold: it reads the file itself,
// splits on '\n', pops one trailing empty line, sorts with the comparator the
// fold emits
//     `{ our ($a, $b); __sh_num($a) <=> __sh_num($b) }`   (`-n`)
//     `{ our ($a, $b); $a cmp $b }`                       (no `-n`: byte order)
// and then optionally reverses (`@__sl = reverse @__sl`).
//
// `__sh_num` is `0 + $v` with numeric warnings off, i.e. Perl's LEADING-number
// read: leading blanks, an optional sign, digits, an optional fraction, an
// optional exponent, and the value 0 when no digits follow. `sh_num_key` models
// exactly that prefix over a line, and because §9's sort is parameterised by
// its key, the fold's order is `sort_s(lines, 2)` — the ordering, permutation
// and reverse laws below rain down from the §9 statements instead of being
// restated. What §9's whole-word `dec_key` does NOT describe is this key's
// TRAILING-junk tolerance: `1K` is 1 to `__sh_num` and 0 to `parse::<f64>`,
// which is pinned below.
//
// Scope, stated: the key is a decimal key — `inf`/`NaN`/hex and float overflow
// are outside it, and the byte-order arm (`$a cmp $b`) is left to §5's lex
// model rather than re-proved here (the fold's `-n` key is what this row
// claimed). The gate's own cross product with the pipeline fold is §8's
// `file_sort_gate_refuses_the_human_key`.

pub open spec fn num_beg(w: Seq<int>) -> int {
    trim_start(w, 0)
}

pub open spec fn num_after_sign(w: Seq<int>, i: int) -> int {
    if i < w.len() && is_sign(w[i]) { i + 1 } else { i }
}

pub open spec fn num_after_int(w: Seq<int>, i: int) -> int {
    digits_end(w, i)
}

pub open spec fn num_after_frac(w: Seq<int>, i: int) -> int {
    if i < w.len() && is_dot(w[i]) { digits_end(w, i + 1) } else { i }
}

/// An exponent is part of the number only when a digit follows it (an `e` with
/// no digits is trailing junk, like any other suffix).
pub open spec fn num_after_exp(w: Seq<int>, i: int) -> int {
    if i < w.len() && is_exp_mark(w[i]) {
        let j = if i + 1 < w.len() && is_sign(w[i + 1]) { i + 2 } else { i + 1 };
        let k = digits_end(w, j);
        if k > j { k } else { i }
    } else {
        i
    }
}

pub open spec fn num_prefix_end(w: Seq<int>, i: int) -> int {
    num_after_exp(w, num_after_frac(w, num_after_int(w, num_after_sign(w, i))))
}

/// `__sh_num(line)`: the leading number's key, zero when no digit follows the
/// optional sign. The prefix is handed to §9's `dec_key`, which parses exactly
/// this grammar on a clean substring.
pub open spec fn sh_num_key(w: Seq<int>) -> NumKey {
    let b = num_beg(w);
    let e = num_prefix_end(w, b);
    if e <= b {
        key_zero()
    } else {
        dec_key(sub(w, b, e))
    }
}

// ── the fold's flags: per byte after `-`, `n` and `r` only ──

pub open spec fn is_n_byte(b: int) -> bool {
    b == 110int
}
pub open spec fn is_r_byte(b: int) -> bool {
    b == 114int
}

pub open spec fn flag_bytes_ok(w: Word, i: int) -> bool
    decreases w.len() - i,
{
    if i >= w.len() {
        true
    } else if is_n_byte(w[i]) || is_r_byte(w[i]) {
        flag_bytes_ok(w, i + 1)
    } else {
        false
    }
}

pub open spec fn flag_sets_n(w: Word, i: int) -> bool
    decreases w.len() - i,
{
    if i >= w.len() {
        false
    } else if is_n_byte(w[i]) {
        true
    } else {
        flag_sets_n(w, i + 1)
    }
}

pub open spec fn flag_sets_r(w: Word, i: int) -> bool
    decreases w.len() - i,
{
    if i >= w.len() {
        false
    } else if is_r_byte(w[i]) {
        true
    } else {
        flag_sets_r(w, i + 1)
    }
}

/// A dash word is a flag; a lone `-` is an OPERAND (bash's stdin).
pub open spec fn dash_word(w: Word) -> bool {
    w.len() > 1 && w[0] == 45int
}

/// The fold's decode, arm for arm: a dash word may only spell `n`/`r`, and a
/// non-dash word is THE operand — a second one refuses the fold.
pub open spec fn file_sort_gate_at(
    words: Seq<Word>,
    i: int,
    numeric: bool,
    reverse: bool,
    file: Option<Word>,
) -> Option<(bool, bool, Word)>
    decreases words.len() - i,
{
    if i >= words.len() {
        match file {
            Some(f) => Some((numeric, reverse, f)),
            None => None,
        }
    } else if dash_word(words[i]) {
        if !flag_bytes_ok(words[i], 1) {
            None
        } else {
            file_sort_gate_at(
                words,
                i + 1,
                numeric || flag_sets_n(words[i], 1),
                reverse || flag_sets_r(words[i], 1),
                file,
            )
        }
    } else {
        match file {
            Some(_) => None,
            None => file_sort_gate_at(words, i + 1, numeric, reverse, Some(words[i])),
        }
    }
}

pub open spec fn file_sort_gate(words: Seq<Word>) -> Option<(bool, bool, Word)> {
    file_sort_gate_at(words, 0, false, false, None)
}

// ── the fold's two laws: order by `__sh_num`, and reverse it ──

/// **The ordering law for the `sort FILE` fold.** Sorted by `__sh_num` and a
/// permutation of the lines read, for the whole model.
pub proof fn file_sort_is_ordered_and_a_permutation(lines: Seq<Word>)
    ensures
        asc_s(sort_s(lines, 2), 2),
        forall|x: Word| #[trigger] cnt(x, sort_s(lines, 2)) == cnt(x, lines),
        sort_s(lines, 2).len() == lines.len(),
{
    sort_s_is_ordered_and_a_permutation(lines, 2);
}

/// **The `-r` law for the fold**: the reversed output descends by `__sh_num`.
pub proof fn file_sort_reversed_descends(lines: Seq<Word>)
    ensures
        desc_s(rev(sort_s(lines, 2)), 2),
        forall|x: Word| #[trigger] cnt(x, rev(sort_s(lines, 2))) == cnt(x, lines),
        rev(sort_s(lines, 2)).len() == lines.len(),
{
    sort_s_reversed_is_descending(lines, 2);
}

// ── pins: the gate and the key on concrete spellings ──

pub open spec fn fl_n() -> Word {
    seq![45int, 110int]
}
pub open spec fn fl_r() -> Word {
    seq![45int, 114int]
}
pub open spec fn fl_nr() -> Word {
    seq![45int, 110int, 114int]
}
pub open spec fn fl_h() -> Word {
    seq![45int, 104int]
}
pub open spec fn fl_dash() -> Word {
    seq![45int]
}
pub open spec fn ln_ten() -> Word {
    seq![49int, 48int]
}
pub open spec fn ln_nine() -> Word {
    seq![57int]
}
pub open spec fn ln_one_k() -> Word {
    seq![49int, 75int]
}
pub open spec fn ln_one() -> Word {
    seq![49int]
}
pub open spec fn ln_thousand() -> Word {
    seq![49int, 48int, 48int, 48int]
}
pub open spec fn ln_abc() -> Word {
    seq![97int, 98int, 99int]
}
pub open spec fn ln_padded() -> Word {
    seq![32int, 57int]
}

/// `sort -h F` is refused by THIS fold (its grammar is per-byte `n`/`r`), and
/// `-nr` is accepted with both bits set.
pub proof fn pin_file_sort_refuses_human()
    ensures
        file_sort_gate(seq![fl_h(), ln_ten()]) is None,
        file_sort_gate(seq![fl_n(), fl_h(), ln_ten()]) is None,
        file_sort_gate(seq![fl_nr(), ln_ten()]) == Some((true, true, ln_ten())),
{
    assert(file_sort_gate(seq![fl_h(), ln_ten()]) is None) by (compute);
    assert(file_sort_gate(seq![fl_n(), fl_h(), ln_ten()]) is None) by (compute);
    assert(file_sort_gate(seq![fl_nr(), ln_ten()]) == Some((true, true, ln_ten()))) by (compute);
}

/// Exactly one operand: none, or two, refuses; and a lone `-` IS an operand.
pub proof fn pin_file_sort_needs_one_operand()
    ensures
        file_sort_gate(seq![fl_n()]) is None,
        file_sort_gate(seq![ln_ten(), ln_nine()]) is None,
        file_sort_gate(seq![fl_dash()]) == Some((false, false, fl_dash())),
        file_sort_gate(seq![ln_ten(), fl_n()]) == Some((true, false, ln_ten())),
{
    assert(file_sort_gate(seq![fl_n()]) is None) by (compute);
    assert(file_sort_gate(seq![ln_ten(), ln_nine()]) is None) by (compute);
    assert(file_sort_gate(seq![fl_dash()]) == Some((false, false, fl_dash()))) by (compute);
    assert(file_sort_gate(seq![ln_ten(), fl_n()]) == Some((true, false, ln_ten()))) by (compute);
}

/// `-nr` decodes exactly like `-n` followed by `-r`, and `-r` alone keeps the
/// byte-order key.
pub proof fn pin_file_sort_nr_is_n_then_r()
    ensures
        file_sort_gate(seq![fl_nr(), ln_ten()]) == file_sort_gate(seq![fl_n(), ln_ten(), fl_r()]),
        file_sort_gate(seq![fl_r(), ln_ten()]) == Some((false, true, ln_ten())),
        nk_cmp(sh_num_key(ln_ten()), sh_num_key(ln_nine())) > 0,
{
    assert(file_sort_gate(seq![fl_nr(), ln_ten()]) == file_sort_gate(seq![fl_n(), ln_ten(), fl_r()]))
        by (compute);
    assert(file_sort_gate(seq![fl_r(), ln_ten()]) == Some((false, true, ln_ten()))) by (compute);
    assert(nk_cmp(sh_num_key(ln_ten()), sh_num_key(ln_nine())) > 0) by (compute);
}

/// **The key is the leading number, not the whole word.** `1K` is 1 (like `1`),
/// and a line with no number is 0 — exactly `__sh_num`, and exactly what GNU
/// `sort -n` reads. §9's whole-word `dec_key` makes `1K` zero and §9's
/// `human_key` makes it 1000, so the three keys are genuinely distinct: this
/// pin is what keeps the file fold from being modelled by either of them.
pub proof fn pin_file_sort_reads_the_leading_number()
    ensures
        sh_num_key(ln_one_k()) == sh_num_key(ln_one()),
        nk_cmp(sh_num_key(ln_one_k()), sh_num_key(ln_thousand())) < 0,
        key_is_zero(sh_num_key(ln_abc())),
        key_is_zero(dec_key(ln_one_k())),
        nk_cmp(sh_num_key(ln_one_k()), human_key(ln_one_k())) < 0,
        sh_num_key(ln_padded()) == sh_num_key(ln_nine()),
{
    assert(sh_num_key(ln_one_k()) == sh_num_key(ln_one())) by (compute);
    assert(nk_cmp(sh_num_key(ln_one_k()), sh_num_key(ln_thousand())) < 0) by (compute);
    assert(key_is_zero(sh_num_key(ln_abc()))) by (compute);
    assert(key_is_zero(dec_key(ln_one_k()))) by (compute);
    assert(nk_cmp(sh_num_key(ln_one_k()), human_key(ln_one_k())) < 0) by (compute);
    assert(sh_num_key(ln_padded()) == sh_num_key(ln_nine())) by (compute);
}

/// The two laws on the concrete pair `10` / `9`: `sort -n` puts 9 first, and
/// `-r` puts it back last.
pub proof fn pin_file_sort_orders_like_the_shell()
    ensures
        asc_s(sort_s(seq![ln_ten(), ln_nine()], 2), 2),
        sort_s(seq![ln_ten(), ln_nine()], 2)[0] == ln_nine(),
        sort_s(seq![ln_ten(), ln_nine()], 2)[1] == ln_ten(),
        desc_s(rev(sort_s(seq![ln_ten(), ln_nine()], 2)), 2),
{
    file_sort_is_ordered_and_a_permutation(seq![ln_ten(), ln_nine()]);
    file_sort_reversed_descends(seq![ln_ten(), ln_nine()]);
    assert(asc_s(sort_s(seq![ln_ten(), ln_nine()], 2), 2));
    assert(sort_s(seq![ln_ten(), ln_nine()], 2)[0] == ln_nine()) by (compute);
    assert(sort_s(seq![ln_ten(), ln_nine()], 2)[1] == ln_ten()) by (compute);
    assert(desc_s(rev(sort_s(seq![ln_ten(), ln_nine()], 2)), 2));
}


} // verus!

fn main() {}
