// PROOF OF THE REAL `read` AND `let` ARMS OF `try_normalize_construct_stmt`
// sh2perl/src/transforms/text_ops.rs
//
// `try_normalize_construct_stmt(stmt)` first flattens the command arguments
// to literal words (`strs: Option<Vec<&str>>`): each argument must be
// `IrExpr::Str(s, _)` or an `IrExpr::Interpolate` with exactly one `Lit`
// part; any other argument makes the whole statement refuse (None).
//
// This proof models ONLY the two command arms:
//
//   * `read`: with all words literal, accept iff there is EXACTLY ONE word
//     and it does not start with '-'; the result is
//     `Assign { var = word, expr = Ext(ReadLine) }`. Zero words, two or
//     more words, a dash-leading word, or any non-literal argument refuse.
//
//   * `let`: with all words literal, every word is classified in order:
//       - an assignment word has its FIRST '=' at index > 0, and the name
//         before it is non-empty and all ASCII alphanumeric / '_' (the
//         source also checks `!ends_with('<')`, `!ends_with('>')`,
//         `!ends_with('!')`; the proof shows those three checks are DEAD
//         because none of '<', '>', '!' is a name character);
//         the right-hand side is the text after '=' with ONE leading '+'
//         stripped (the source's `strip_prefix('+')` on the RHS, e.g.
//         `x=+1` -> name `x`, RHS `1`; note `x+=1` splits at the '=' into
//         name `x+`, which fails the name guard and is treated as a
//         comparison word); its `parse_arith` verdict must accept,
//         otherwise the whole statement refuses;
//       - a non-assignment word (no '=', or a failed name guard) is a
//         status-only comparison: if `parse_arith` accepts it is skipped
//         (a no-op), otherwise the whole statement refuses (None).
//     The accepted result is `Block` of the produced assignments, in word
//     order; an all-comparison word list produces an EMPTY block.
//
// `parse_arith` is a separate Rust parser (not modelled here): for each
// word its verdict is the `parse_ok` input. For an assignment word
// `parse_ok` is the verdict on the stripped RHS (`parse_arith(rhs)?`); for
// any other word it is the verdict on the word itself
// (`parse_arith(w).is_some()`). The AST is abstracted as `LetAssign`.
//
// The `try_normalize_construct_stmt` Rust-target gate, the `Declare` arm,
// the `local` arm, the `Expr`/argv extraction, `parse_arith` itself, and
// runtime execution are NOT modelled.

use vstd::prelude::*;

verus! {

/// One argument of the command argv array.
pub enum WordArg {
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// `IrExpr::Interpolate` with exactly one `InterpPart::Lit(s)`.
    InterpLit(Seq<char>),
    /// Any other expression shape (refuses the literal-word flattening).
    Other,
}

/// The `read` result: `Assign { var = word, expr = Ext(ReadLine) }`.
pub enum ReadOut {
    ReadLine(Seq<char>),
}

/// One step of the `let` word classifier.
pub enum LetStep {
    /// Assignment word with accepted RHS parse: `Assign { var = name,
    /// expr = Arith(ast) }`.
    Assign(Seq<char>, Seq<char>),
    /// Status-only comparison word with an accepted parse: skipped.
    Skip,
    /// Parse refusal: the whole `let` statement refuses.
    Fail,
}

/// One produced `Arith` assignment (name, stripped RHS text).
pub struct LetAssign {
    pub name: Seq<char>,
    pub rhs: Seq<char>,
}

/// The modelled result of the two arms.
pub enum ConstructOut {
    Read(ReadOut),
    Lets(Seq<LetAssign>),
}

// ── source primitives over `Seq<char>` ───────────────────────────────

/// `char::is_ascii_alphanumeric`: ASCII letters and digits.
pub open spec fn is_ascii_alphanumeric(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z') || ('0' <= c && c <= '9')
}

/// The name character class: ASCII alphanumeric or `'_'`.
pub open spec fn is_word_char(c: char) -> bool {
    is_ascii_alphanumeric(c) || c == '_'
}

/// `s.starts_with('-')`.
pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// `s.starts_with('+')` on the RHS (a `strip_prefix('+')` test).
pub open spec fn starts_with_plus(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '+'
}

/// `w[..i].chars().all(|c| is_word_char(c))`.
pub open spec fn all_word(s: Seq<char>) -> bool
    decreases s.len(),
{
    if s.len() == 0 {
        true
    } else {
        is_word_char(s[0]) && all_word(s.skip(1))
    }
}

/// `w[..i].ends_with('<') || ends_with('>') || ends_with('!')`.
pub open spec fn ends_angle_bang(s: Seq<char>) -> bool {
    s.len() > 0 && (s[s.len() - 1] == '<' || s[s.len() - 1] == '>'
        || s[s.len() - 1] == '!')
}

/// The source's full assignment-name guard on the text before the first '='.
pub open spec fn assignment_guard(name: Seq<char>) -> bool {
    name.len() > 0 && all_word(name) && !ends_angle_bang(name)
}

/// The same guard without the three dead suffix checks.
pub open spec fn assignment_guard_simple(name: Seq<char>) -> bool {
    name.len() > 0 && all_word(name)
}

/// `w.find('=')`, split into `(text before first '=', text after it)`.
/// `None` when the word contains no '=' at all.
pub open spec fn eq_split(w: Seq<char>) -> Option<(Seq<char>, Seq<char>)>
    decreases w.len(),
{
    if w.len() == 0 {
        None
    } else if w[0] == '=' {
        Some((Seq::empty(), w.skip(1)))
    } else {
        match eq_split(w.skip(1)) {
            Some((name, rest)) => Some((seq![w[0]].add(name), rest)),
            None => None,
        }
    }
}

/// `rhs.strip_prefix('+').unwrap_or(rhs)`.
pub open spec fn strip_one_plus(rhs: Seq<char>) -> Seq<char> {
    if starts_with_plus(rhs) {
        rhs.skip(1)
    } else {
        rhs
    }
}

// ── literal-word flattening (`strs: Option<Vec<&str>>`) ──────────────

/// One argument's literal text, when it flattens.
pub open spec fn literal_word(a: WordArg) -> Option<Seq<char>> {
    match a {
        WordArg::Str(s) => Some(s),
        WordArg::InterpLit(s) => Some(s),
        WordArg::Other => None,
    }
}

/// `cmd_args.iter().map(...).collect::<Option<Vec<_>>>()`.
pub open spec fn flatten_words(args: Seq<WordArg>) -> Option<Seq<Seq<char>>>
    decreases args.len(),
{
    if args.len() == 0 {
        Some(Seq::empty())
    } else {
        match literal_word(args[0]) {
            None => None,
            Some(h) => match flatten_words(args.skip(1)) {
                None => None,
                Some(t) => Some(seq![h].add(t)),
            },
        }
    }
}

// ── the read arm ─────────────────────────────────────────────────────

pub open spec fn read_arm(args: Seq<WordArg>) -> Option<ReadOut> {
    match flatten_words(args) {
        None => None,
        Some(words) => {
            if words.len() == 1 && !starts_with_dash(words[0]) {
                Some(ReadOut::ReadLine(words[0]))
            } else {
                None
            }
        }
    }
}

// ── the let arm ──────────────────────────────────────────────────────

/// Classify one word of a `let` command. `parse_ok` is the relevant
/// `parse_arith` verdict: on the stripped RHS for an assignment word, on
/// the whole word otherwise.
pub open spec fn word_step(w: Seq<char>, parse_ok: bool) -> LetStep {
    match eq_split(w) {
        Some((name, rhs)) => {
            if assignment_guard(name) {
                if parse_ok {
                    LetStep::Assign(name, strip_one_plus(rhs))
                } else {
                    LetStep::Fail
                }
            } else if parse_ok {
                LetStep::Skip
            } else {
                LetStep::Fail
            }
        }
        None => {
            if parse_ok {
                LetStep::Skip
            } else {
                LetStep::Fail
            }
        }
    }
}

/// The source's `for w in &words` loop, in word order. `None` when any
/// word refuses; otherwise the assignments that remain after skipping the
/// comparison-only words.
pub open spec fn collect_lets(words: Seq<Seq<char>>, parses: Seq<bool>) -> Option<Seq<LetAssign>>
    decreases words.len(),
{
    if words.len() == 0 {
        if parses.len() == 0 {
            Some(Seq::empty())
        } else {
            None
        }
    } else if parses.len() == 0 {
        None
    } else {
        match word_step(words[0], parses[0]) {
            LetStep::Fail => None,
            LetStep::Skip => collect_lets(words.skip(1), parses.skip(1)),
            LetStep::Assign(name, rhs) => match collect_lets(words.skip(1), parses.skip(1)) {
                None => None,
                Some(rest) => Some(seq![LetAssign { name, rhs }].add(rest)),
            },
        }
    }
}

pub open spec fn let_arm(args: Seq<WordArg>, parses: Seq<bool>) -> Option<Seq<LetAssign>> {
    match flatten_words(args) {
        None => None,
        Some(words) => {
            if parses.len() == words.len() {
                collect_lets(words, parses)
            } else {
                None
            }
        }
    }
}

// ── the command arm dispatcher ───────────────────────────────────────

pub open spec fn is_read_cmd(cmd: Seq<char>) -> bool {
    cmd == seq!['r', 'e', 'a', 'd']
}

pub open spec fn is_let_cmd(cmd: Seq<char>) -> bool {
    cmd == seq!['l', 'e', 't']
}

/// The modelled dispatch for the two arms. `parses` is ignored for `read`.
/// Other command names are outside this model (the source continues to its
/// `local` arm, which this proof does not represent).
pub open spec fn try_normalize_construct_read_let_spec(
    cmd: Seq<char>,
    args: Seq<WordArg>,
    parses: Seq<bool>,
) -> Option<ConstructOut> {
    if is_read_cmd(cmd) {
        match read_arm(args) {
            Some(r) => Some(ConstructOut::Read(r)),
            None => None,
        }
    } else if is_let_cmd(cmd) {
        match let_arm(args, parses) {
            Some(ls) => Some(ConstructOut::Lets(ls)),
            None => None,
        }
    } else {
        None
    }
}

// ── general laws: the dead suffix checks ─────────────────────────────

/// A word character is never '<', '>', or '!'.
pub proof fn word_char_is_not_angle_bang(c: char)
    requires
        is_word_char(c),
    ensures
        c != '<',
        c != '>',
        c != '!',
{
    if c == '<' || c == '>' || c == '!' {
        assert(!is_ascii_alphanumeric(c));
    }
}

/// The last character of a non-empty all-word sequence is a word char.
pub proof fn all_word_last(s: Seq<char>)
    requires
        all_word(s),
        s.len() > 0,
    ensures
        is_word_char(s[s.len() - 1]),
    decreases s.len(),
{
    reveal_with_fuel(all_word, 2);
    if s.len() == 1 {
        assert(is_word_char(s[0]));
    } else {
        all_word_last(s.skip(1));
        assert(s.skip(1)[s.skip(1).len() - 1] == s[s.len() - 1]);
    }
}

/// For an all-word name, `ends_angle_bang` is false.
pub proof fn all_word_excludes_angle_bang(s: Seq<char>)
    ensures
        all_word(s) ==> !ends_angle_bang(s),
{
    if all_word(s) && s.len() > 0 {
        all_word_last(s);
        word_char_is_not_angle_bang(s[s.len() - 1]);
    }
}

/// The three suffix checks are dead code: the guard is exactly
/// "non-empty and all word characters".
pub proof fn assignment_guard_ignores_suffix_checks(name: Seq<char>)
    ensures
        assignment_guard(name) <==> assignment_guard_simple(name),
{
    if assignment_guard_simple(name) {
        all_word_excludes_angle_bang(name);
    }
}

// ── general laws: flattening ─────────────────────────────────────────

/// A non-literal argument anywhere refuses the whole flattening.
pub proof fn flatten_none_refuses(args: Seq<WordArg>, k: int)
    requires
        0 <= k < args.len(),
        literal_word(args[k]).is_none(),
    ensures
        flatten_words(args).is_none(),
    decreases args.len(),
{
    if k == 0 {
        assert(flatten_words(args).is_none());
    } else {
        flatten_none_refuses(args.skip(1), k - 1);
        match literal_word(args[0]) {
            None => {
                assert(flatten_words(args).is_none());
            }
            Some(_) => {
                assert(flatten_words(args).is_none());
            }
        }
    }
}

// ── general laws: read ───────────────────────────────────────────────

/// A single flattened non-dash word is accepted with its own text.
pub proof fn read_single_non_dash_accepts(args: Seq<WordArg>, words: Seq<Seq<char>>)
    requires
        flatten_words(args) == Some(words),
        words.len() == 1,
        !starts_with_dash(words[0]),
    ensures
        read_arm(args) == Some(ReadOut::ReadLine(words[0])),
{
}

/// A flattened multi-word or dash-leading list refuses.
pub proof fn read_bad_shape_refuses(args: Seq<WordArg>, words: Seq<Seq<char>>)
    requires
        flatten_words(args) == Some(words),
        !(words.len() == 1 && !starts_with_dash(words[0])),
    ensures
        read_arm(args).is_none(),
{
}

/// An unflattenable argument list refuses.
pub proof fn read_unflattenable_refuses(args: Seq<WordArg>)
    requires
        flatten_words(args).is_none(),
    ensures
        read_arm(args).is_none(),
{
}

// ── general laws: let ────────────────────────────────────────────────

/// An unflattenable argument list refuses the `let` arm too.
pub proof fn let_unflattenable_refuses(args: Seq<WordArg>, parses: Seq<bool>)
    requires
        flatten_words(args).is_none(),
    ensures
        let_arm(args, parses).is_none(),
{
}

/// A parse-verdict list whose length differs from the word count refuses.
pub proof fn let_len_mismatch_refuses(
    args: Seq<WordArg>,
    parses: Seq<bool>,
    words: Seq<Seq<char>>,
)
    requires
        flatten_words(args) == Some(words),
        parses.len() != words.len(),
    ensures
        let_arm(args, parses).is_none(),
{
}

/// Predicate: every word is a skipped comparison (accepted parse, no
/// assignment).
pub open spec fn all_words_skip(words: Seq<Seq<char>>, parses: Seq<bool>) -> bool
    decreases words.len(),
{
    if words.len() == 0 || parses.len() == 0 {
        words.len() == 0 && parses.len() == 0
    } else {
        word_step(words[0], parses[0]) == LetStep::Skip
            && all_words_skip(words.skip(1), parses.skip(1))
    }
}

/// An all-comparison word list produces an empty block, not a refusal.
pub proof fn all_skip_gives_empty(words: Seq<Seq<char>>, parses: Seq<bool>)
    requires
        parses.len() == words.len(),
        all_words_skip(words, parses),
    ensures
        collect_lets(words, parses) == Some(Seq::empty()),
    decreases words.len(),
{
    if words.len() == 0 {
        assert(parses.len() == 0);
        assert(collect_lets(words, parses) == Some(Seq::empty()));
    } else {
        assert(word_step(words[0], parses[0]) == LetStep::Skip);
        all_skip_gives_empty(words.skip(1), parses.skip(1));
        assert(collect_lets(words, parses) == collect_lets(words.skip(1), parses.skip(1)));
        assert(collect_lets(words, parses) == Some(Seq::empty()));
    }
}

/// A failing word step at any position refuses the whole `let` arm.
pub proof fn collect_lets_fail_at(
    words: Seq<Seq<char>>,
    parses: Seq<bool>,
    k: int,
)
    requires
        parses.len() == words.len(),
        0 <= k < words.len(),
        word_step(words[k], parses[k]) == LetStep::Fail,
    ensures
        collect_lets(words, parses).is_none(),
    decreases words.len(),
{
    if k == 0 {
        assert(collect_lets(words, parses).is_none());
    } else {
        collect_lets_fail_at(words.skip(1), parses.skip(1), k - 1);
        // Step 0 is either Skip (delegates to the recursive None) or an
        // assignment whose tail is None; both give None.
        match word_step(words[0], parses[0]) {
            LetStep::Fail => {
                assert(collect_lets(words, parses).is_none());
            }
            LetStep::Skip => {
                assert(collect_lets(words, parses).is_none());
            }
            LetStep::Assign(_, _) => {
                assert(collect_lets(words, parses).is_none());
            }
        }
    }
}

/// A first-word assignment builds its `LetAssign` and appends the tail.
pub proof fn collect_lets_cons_assign(
    words: Seq<Seq<char>>,
    parses: Seq<bool>,
    w: Seq<char>,
    n: Seq<char>,
    r: Seq<char>,
    rest: Seq<LetAssign>,
)
    requires
        words.len() == parses.len(),
        words.len() >= 1,
        words[0] == w,
        parses[0] == true,
        word_step(w, true) == LetStep::Assign(n, r),
        collect_lets(words.skip(1), parses.skip(1)) == Some(rest),
    ensures
        collect_lets(words, parses)
            == Some(seq![LetAssign { name: n, rhs: r }].add(rest)),
{
    assert(collect_lets(words, parses)
        == Some(seq![LetAssign { name: n, rhs: r }].add(rest)));
}

/// A first-word comparison skip leaves exactly the tail's assignments.
pub proof fn collect_lets_cons_skip(
    words: Seq<Seq<char>>,
    parses: Seq<bool>,
    w: Seq<char>,
    rest: Seq<LetAssign>,
)
    requires
        words.len() == parses.len(),
        words.len() >= 1,
        words[0] == w,
        parses[0] == true,
        word_step(w, true) == LetStep::Skip,
        collect_lets(words.skip(1), parses.skip(1)) == Some(rest),
    ensures
        collect_lets(words, parses) == Some(rest),
{
    assert(collect_lets(words, parses) == Some(rest));
}

// ── pins: the string primitives ──────────────────────────────────────

pub proof fn string_pins() {
    reveal_with_fuel(eq_split, 8);

    // No '=' refuses the split.
    assert(eq_split(seq!['a', 'b']).is_none());
    assert(eq_split(Seq::empty()).is_none());

    // First '=' splits into prefix and suffix; a later '=' stays in the suffix.
    assert(eq_split(seq!['x', '=', '1'])
        == Some((seq!['x'], seq!['1'])));
    assert(eq_split(seq!['=', '1']) == Some((Seq::empty(), seq!['1'])));
    assert(eq_split(seq!['a', '=', 'b', '=', 'c'])
        == Some((seq!['a'], seq!['b', '=', 'c'])));

    // strip_prefix('+') removes exactly one leading '+'.
    assert(strip_one_plus(seq!['1']) == seq!['1']);
    assert(strip_one_plus(seq!['+', '1']) == seq!['1']);
    assert(strip_one_plus(seq!['+', '+', '1']) == seq!['+', '1']);
    assert(!starts_with_plus(seq!['1']));

    // Word-character classification.
    assert(is_word_char('x'));
    assert(is_word_char('_'));
    assert(is_word_char('9'));
    assert(!is_word_char('<'));
    assert(!is_word_char('>'));
    assert(!is_word_char('!'));
    assert(!is_word_char('='));
    assert(!is_word_char('-'));
}

// ── pins: read ───────────────────────────────────────────────────────

pub proof fn read_pins() {
    reveal_with_fuel(flatten_words, 8);

    // One literal word (Str or single-Lit Interpolate), not a flag: accept.
    assert(flatten_words(seq![WordArg::Str(seq!['v'])])
        == Some(seq![seq!['v']]));
    assert(read_arm(seq![WordArg::Str(seq!['v'])])
        == Some(ReadOut::ReadLine(seq!['v'])));
    assert(read_arm(seq![WordArg::InterpLit(seq!['v'])])
        == Some(ReadOut::ReadLine(seq!['v'])));

    // Dash-leading word refuses.
    assert(read_arm(seq![WordArg::Str(seq!['-', 'v'])]).is_none());

    // Empty argv and multi-word argv refuse.
    assert(read_arm(Seq::empty()).is_none());
    assert(read_arm(seq![
        WordArg::Str(seq!['a']),
        WordArg::Str(seq!['b']),
    ]).is_none());

    // A non-literal argument refuses the flattening, hence the arm.
    assert(read_arm(seq![WordArg::Other]).is_none());
    assert(read_arm(seq![
        WordArg::Str(seq!['a']),
        WordArg::Other,
    ]).is_none());
    flatten_none_refuses(seq![WordArg::Other], 0);
}

// ── pins: let ────────────────────────────────────────────────────────

pub proof fn let_pins() {
    // Single assignment: name and RHS split at the first '='.
    assert(let_arm(seq![WordArg::Str(seq!['x', '=', '1'])], seq![true])
        == Some(seq![LetAssign { name: seq!['x'], rhs: seq!['1'] }])) by (compute);

    // A single-Lit Interpolate word flattens the same way.
    assert(let_arm(seq![WordArg::InterpLit(seq!['x', '=', '1'])], seq![true])
        == Some(seq![LetAssign { name: seq!['x'], rhs: seq!['1'] }])) by (compute);

    // The source strips a leading '+' from the RHS (after '='), not from the
    // name: `x=+1` has name `x`, RHS `+1`, which becomes `1`.
    assert(let_arm(seq![WordArg::Str(seq!['x', '=', '+', '1'])], seq![true])
        == Some(seq![LetAssign { name: seq!['x'], rhs: seq!['1'] }])) by (compute);
    // Only ONE '+' is stripped from the RHS.
    assert(let_arm(seq![WordArg::Str(seq!['x', '=', '+', '+', '1'])], seq![true])
        == Some(seq![LetAssign { name: seq!['x'], rhs: seq!['+', '1'] }])) by (compute);
    // Source quirk pinned: in `x+=1` the first '=' is at index 2, so the name
    // is `x+` (contains '+'), the name guard fails, and the word falls to the
    // comparison branch (accepted parse -> skipped; refused parse -> None).
    assert(let_arm(seq![WordArg::Str(seq!['x', '+', '=', '1'])], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['x', '+', '=', '1'])], seq![false]).is_none()) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['x', '+', '+', '=', '1'])], seq![true])
        == Some(Seq::empty())) by (compute);

    // Comparison-only words are skipped; an all-comparison list is an empty
    // block (accepted, not refused).
    assert(let_arm(seq![WordArg::Str(seq!['i', '<', '3'])], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(let_arm(seq![
        WordArg::Str(seq!['i', '<', '3']),
        WordArg::Str(seq!['j', '>', '2']),
    ], seq![true, true]) == Some(Seq::empty())) by (compute);

    // Assignments keep word order; only assignments remain. The two-word
    // results are assembled from the cons lemmas and ground word facts, so
    // the nested ites inside word_step need not be normalized by compute.
    assert(flatten_words(seq![
        WordArg::Str(seq!['x', '=', '1']),
        WordArg::Str(seq!['y', '=', '2']),
    ]) == Some(seq![
        seq!['x', '=', '1'],
        seq!['y', '=', '2'],
    ])) by (compute);
    assert(word_step(seq!['x', '=', '1'], true)
        == LetStep::Assign(seq!['x'], seq!['1'])) by (compute);
    assert(word_step(seq!['y', '=', '2'], true)
        == LetStep::Assign(seq!['y'], seq!['2'])) by (compute);
    assert(collect_lets(seq![seq!['y', '=', '2']], seq![true])
        == Some(seq![LetAssign { name: seq!['y'], rhs: seq!['2'] }])) by (compute);
    assert(seq![seq!['x', '=', '1'], seq!['y', '=', '2']][0] == seq!['x', '=', '1']);
    assert(seq![true, true][0] == true);
    assert(seq![seq!['x', '=', '1'], seq!['y', '=', '2']].skip(1) == seq![seq!['y', '=', '2']]);
    assert(seq![true, true].skip(1) == seq![true]);
    collect_lets_cons_assign(
        seq![seq!['x', '=', '1'], seq!['y', '=', '2']],
        seq![true, true],
        seq!['x', '=', '1'],
        seq!['x'],
        seq!['1'],
        seq![LetAssign { name: seq!['y'], rhs: seq!['2'] }],
    );
    assert(let_arm(seq![
        WordArg::Str(seq!['x', '=', '1']),
        WordArg::Str(seq!['y', '=', '2']),
    ], seq![true, true]) == Some(seq![
        LetAssign { name: seq!['x'], rhs: seq!['1'] },
        LetAssign { name: seq!['y'], rhs: seq!['2'] },
    ]));

    // A skipped comparison BEFORE an assignment leaves the assignment.
    assert(flatten_words(seq![
        WordArg::Str(seq!['i', '<', '3']),
        WordArg::Str(seq!['y', '=', '2']),
    ]) == Some(seq![
        seq!['i', '<', '3'],
        seq!['y', '=', '2'],
    ])) by (compute);
    assert(word_step(seq!['i', '<', '3'], true) == LetStep::Skip) by (compute);
    assert(seq![seq!['i', '<', '3'], seq!['y', '=', '2']][0] == seq!['i', '<', '3']);
    assert(seq![true, true].skip(1) == seq![true]);
    assert(seq![seq!['i', '<', '3'], seq!['y', '=', '2']].skip(1)
        == seq![seq!['y', '=', '2']]);
    collect_lets_cons_skip(
        seq![seq!['i', '<', '3'], seq!['y', '=', '2']],
        seq![true, true],
        seq!['i', '<', '3'],
        seq![LetAssign { name: seq!['y'], rhs: seq!['2'] }],
    );
    assert(let_arm(seq![
        WordArg::Str(seq!['i', '<', '3']),
        WordArg::Str(seq!['y', '=', '2']),
    ], seq![true, true]) == Some(seq![
        LetAssign { name: seq!['y'], rhs: seq!['2'] },
    ]));

    // A skipped comparison AFTER an assignment leaves the assignment.
    assert(flatten_words(seq![
        WordArg::Str(seq!['x', '=', '1']),
        WordArg::Str(seq!['i', '<', '3']),
    ]) == Some(seq![
        seq!['x', '=', '1'],
        seq!['i', '<', '3'],
    ])) by (compute);
    assert(collect_lets(seq![seq!['i', '<', '3']], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(seq![seq!['x', '=', '1'], seq!['i', '<', '3']][0] == seq!['x', '=', '1']);
    assert(seq![true, true][0] == true);
    assert(seq![seq!['x', '=', '1'], seq!['i', '<', '3']].skip(1) == seq![seq!['i', '<', '3']]);
    assert(seq![true, true].skip(1) == seq![true]);
    collect_lets_cons_assign(
        seq![seq!['x', '=', '1'], seq!['i', '<', '3']],
        seq![true, true],
        seq!['x', '=', '1'],
        seq!['x'],
        seq!['1'],
        Seq::empty(),
    );
    assert(seq![LetAssign { name: seq!['x'], rhs: seq!['1'] }].add(Seq::empty())
        == seq![LetAssign { name: seq!['x'], rhs: seq!['1'] }]);
    assert(let_arm(seq![
        WordArg::Str(seq!['x', '=', '1']),
        WordArg::Str(seq!['i', '<', '3']),
    ], seq![true, true]) == Some(seq![
        LetAssign { name: seq!['x'], rhs: seq!['1'] },
    ]));

    // A failed RHS parse refuses the whole statement.
    assert(let_arm(seq![WordArg::Str(seq!['x', '=', '?'])], seq![false]).is_none()) by (compute);
    // A failed parse on a comparison refuses too.
    assert(let_arm(seq![WordArg::Str(seq!['i', '<', '3'])], seq![false]).is_none()) by (compute);
    // One good word then a refusing word: whole statement refuses.
    assert(let_arm(seq![
        WordArg::Str(seq!['x', '=', '1']),
        WordArg::Str(seq!['i', '<', '3']),
    ], seq![true, false]).is_none()) by (compute);

    // Empty word list is an empty block.
    assert(let_arm(Seq::empty(), Seq::empty()) == Some(Seq::empty())) by (compute);

    // Non-literal arguments refuse.
    assert(let_arm(seq![WordArg::Other], seq![true]).is_none()) by (compute);
    assert(let_arm(seq![
        WordArg::Str(seq!['x', '=', '1']),
        WordArg::Other,
    ], seq![true, true]).is_none()) by (compute);

    // Verdict-list length mismatch refuses (model input well-formedness).
    assert(let_arm(seq![WordArg::Str(seq!['x', '=', '1'])], Seq::empty()).is_none()) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['x', '=', '1'])], seq![true, true]).is_none()) by (compute);

    // Name guard: leading '=' is not an assignment (name empty) -> it falls
    // to the comparison branch: accepted parse skips it, refused parse fails.
    assert(let_arm(seq![WordArg::Str(seq!['=', '1'])], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['=', '1'])], seq![false]).is_none()) by (compute);

    // A non-word character in the prefix ('-' and '!') means not an
    // assignment; likewise the suffix-check characters can never appear in
    // an all-word name. With an accepted parse the word is skipped.
    assert(let_arm(seq![WordArg::Str(seq!['a', '-', 'b', '=', '1'])], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['x', '!', '=', '1'])], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['x', '<', '=', '1'])], seq![true])
        == Some(Seq::empty())) by (compute);
    assert(let_arm(seq![WordArg::Str(seq!['a', '-', 'b', '=', '1'])], seq![false]).is_none()) by (compute);
}

// ── pins: the dispatcher ─────────────────────────────────────────────

pub proof fn dispatch_pins() {
    // read: accepted shape; the parse-verdict list is ignored.
    assert(try_normalize_construct_read_let_spec(
        seq!['r', 'e', 'a', 'd'],
        seq![WordArg::Str(seq!['v'])],
        Seq::empty(),
    ) == Some(ConstructOut::Read(ReadOut::ReadLine(seq!['v'])))) by (compute);

    // let: accepted assignment.
    assert(try_normalize_construct_read_let_spec(
        seq!['l', 'e', 't'],
        seq![WordArg::Str(seq!['x', '=', '1'])],
        seq![true],
    ) == Some(ConstructOut::Lets(seq![LetAssign { name: seq!['x'], rhs: seq!['1'] }]))) by (compute);

    // Other command names are outside this model and return None here.
    assert(try_normalize_construct_read_let_spec(
        seq!['e', 'c', 'h', 'o'],
        seq![WordArg::Str(seq!['x'])],
        seq![true],
    ).is_none()) by (compute);

    // Wrong command name cannot reach the let arm.
    assert(try_normalize_construct_read_let_spec(
        seq!['l', 'e', 't', 'x'],
        seq![WordArg::Str(seq!['x', '=', '1'])],
        seq![true],
    ).is_none()) by (compute);
}

fn main() {}

} // verus!
