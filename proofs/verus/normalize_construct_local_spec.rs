// PROOF OF THE REAL `local` ARM OF `try_normalize_construct_stmt`
// sh2perl/src/transforms/text_ops.rs
//
// `try_normalize_construct_stmt` lowers statement-level `exec("local", ARGS)`
// / `builtin("local", ARGS)` to plain assignments (the flat variable model).
// This proof isolates ONLY that `if cmd == "local"` arm: the per-word parse
// loop, the value construction, and the `failed_words` residual block.
//
// Modelled rules (in source order, for every word list):
//
//   1. A `Str(s)` that ends in '=' AND has a following word is the
//      POSITIONAL form: name = s without its last '=', value = the NEXT word
//      (cloned, abstracted as `Val::RawWord`), and the next word is consumed
//      without being parsed. The name must be non-empty and every char ASCII
//      alphanumeric or '_'; otherwise the whole function refuses (`None`).
//      An invalid positional name discards even assignments already built.
//   2. Any other `Str(s)` uses `split_once('=')`: a name/value pair yields
//      `Assign(name, Str(value))`; no '=' yields a bare name with the empty
//      string value. This arm does NOT check the name (pinned quirk: `=x`
//      becomes an assignment to the empty variable name).
//   3. `Interpolate(parts)`: the FIRST part must be a literal containing '=';
//      its prefix is the name and its suffix (if any) plus every following
//      part concatenate into the value. A dynamic first part or a literal
//      with no '=' is AMBIGUOUS and keeps the whole word in `failed_words`.
//      No parts -> no name -> Refuse. An empty/invalid name -> Refuse.
//      The value is: no rest pieces -> empty string; one piece -> that
//      literal/expression; several pieces -> left-associative `Concat`
//      (modelled as the ordered `Piece` chain).
//   4. Any other word shape (`Other`) joins `failed_words`.
//   5. Each normalised word appends `Assign(var, value or Str(""))`.
//      Ambiguous / complex words still let SIBLING words normalise.
//      At the end: no failed words -> a Block of the assignments; otherwise
//      the same assignments followed by one `exec("local", [Array(failed)])`
//      residual statement (failed words in source order, regardless of where
//      among the assignments they appeared).
//
// Modelled block laws: `normalize_words_assigns` (every emitted statement
// before the residual is an Assign), `local_result_well_formed` (block is
// empty, all Assigns, or Assigns + one trailing Residual),
// `residual_rule` (a Residual tail exists iff `failed_words` is non-empty),
// `empty_commands` (no words -> Some(empty Block)), and `skip_consumes_word`
// (the word after a positional word is consumed). Pins cover positional,
// `v=val`, bare `v`, interpolation concatenation, ambiguity with a sibling,
// complex-word residual, invalid-name refusal and the empty-name quirk.
//
// `find_eq` unfolds `str::find('=')` / `split_once('=')` over `Seq<char>`
// (first '=' position). `is_ascii_alphanumeric` and the `has_eq` / name checks
// are unfolded over `Seq<char>` too, so no parser assumption is hidden.
// `Piece::Expr` abstracts an arbitrary dynamic expression/value; `Word::Other`
// abstracts every non-Str / non-Interpolate IR expression (arrays, calls...).
//
// NOT MODELLED: the IR extraction beyond the three word shapes, Rust byte
// slicing (the delimiters and names modelled are ASCII), the Rust target
// refusal gate / Declare / read / let arms, the surrounding function's other
// arms, `exec` vs `builtin` dispatch, and runtime execution.

use vstd::prelude::*;

verus! {

/// One part of an interpolated word.
pub enum Part {
    /// `InterpPart::Lit(s)`.
    Lit(Seq<char>),
    /// Any `InterpPart::Expr` (an arbitrary dynamic expression).
    Expr,
}

/// One command argument word.
pub enum Word {
    /// `IrExpr::Str(s, _)`.
    Str(Seq<char>),
    /// `IrExpr::Interpolate(parts)`.
    Interp(Seq<Part>),
    /// Any other expression (array, call, var, ...).
    Other,
}

/// One piece of an emitted value expression.
pub enum Piece {
    Lit(Seq<char>),
    Expr,
}

/// An emitted value expression.
pub enum Val {
    /// A literal string, or a left-associative `Concat` chain of pieces.
    /// (A single literal is `Concat([Lit(s)])`; the empty string is
    /// `Concat([Lit("")])`; a single dynamic expression is `Concat([Expr])`.)
    Concat(Seq<Piece>),
    /// A word cloned verbatim by the positional form.
    RawWord(Word),
}

/// One emitted statement of the normalised block.
pub enum Stmt {
    /// `Assign { var: name, expr: value }` with no sigil/index/asm.
    Assign(Seq<char>, Val),
    /// The residual `exec("local", [Array(failed_words)])` statement.
    Residual(Seq<Word>),
}

/// One word's parse outcome.
pub enum WordRes {
    /// Emit an assignment; the bool is `skip_next` (a positional word
    /// consumes the following word).
    Assign(Seq<char>, Val, bool),
    /// Keep the word in `failed_words` and continue with the next word.
    Fail,
    /// The whole function returns `None`.
    Refuse,
}

/// The running loop outcome.
pub enum LoopOut {
    Refuse,
    /// Assignments in emission order and failed words in source order.
    Done(Seq<Stmt>, Seq<Word>),
}

/// The interpolation scan outcome.
pub enum InterpParse {
    /// A dynamic part before any '=', or a literal part with no '='.
    Ambig,
    /// No parts at all, so `name` stays `None`.
    NoName,
    /// A literal prefix name and the concatenated value pieces.
    Named(Seq<char>, Seq<Piece>),
}

// ── character / string primitives over Seq<char> ─────────────────────

/// `char::is_ascii_alphanumeric`: ASCII letters and digits.
pub open spec fn is_ascii_alphanumeric(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z') || ('0' <= c && c <= '9')
}

/// The name predicate used in the positional and interpolate arms:
/// `!n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')`.
pub open spec fn is_name_char(c: char) -> bool {
    is_ascii_alphanumeric(c) || c == '_'
}

/// A non-empty sequence of `is_name_char` characters.
pub open spec fn valid_name(s: Seq<char>) -> bool {
    s.len() > 0 && (forall|i: int| 0 <= i < s.len() ==> is_name_char(s[i]))
}

/// `s.ends_with('=')`.
pub open spec fn ends_eq(s: Seq<char>) -> bool {
    s.len() > 0 && s[s.len() - 1] == '='
}

/// The index of the FIRST '=' in `s` (what `s.find('=')` and
/// `s.split_once('=')` use), or `None`.
pub open spec fn find_eq(s: Seq<char>) -> Option<nat>
    decreases s.len(),
{
    if s.len() == 0 {
        None
    } else if s[0] == '=' {
        Some(0nat)
    } else {
        match find_eq(s.subrange(1, s.len() as int)) {
            Some(k) => Some(k + 1),
            None => None,
        }
    }
}

// ── interpolation pieces ─────────────────────────────────────────────

/// Map one interpolation part to a value piece.
pub open spec fn piece_of(p: Part) -> Piece {
    match p {
        Part::Lit(s) => Piece::Lit(s),
        Part::Expr => Piece::Expr,
    }
}

/// Map every part of a suffix to a value piece, in order.
pub open spec fn pieces_of(parts: Seq<Part>) -> Seq<Piece>
    decreases parts.len(),
{
    if parts.len() == 0 {
        Seq::empty()
    } else {
        seq![piece_of(parts[0])].add(pieces_of(parts.subrange(1, parts.len() as int)))
    }
}

/// The emitted value from the rest pieces: none -> the empty string; one
/// piece -> that piece; several -> the left-associative Concat chain.
pub open spec fn value_of_pieces(pieces: Seq<Piece>) -> Val {
    if pieces.len() == 0 {
        Val::Concat(seq![Piece::Lit(Seq::empty())])
    } else {
        Val::Concat(pieces)
    }
}

/// The real `Interpolate(parts)` scan: the first part must be a literal
/// with '='; its suffix (when non-empty) plus all following parts are the
/// value pieces. A non-literal first part or a literal without '=' is
/// ambiguous; an empty parts list leaves the name unset (`NoName`).
pub open spec fn parse_interp(parts: Seq<Part>) -> InterpParse {
    if parts.len() == 0 {
        InterpParse::NoName
    } else {
        match parts[0] {
            Part::Expr => InterpParse::Ambig,
            Part::Lit(s) => {
                match find_eq(s) {
                    None => InterpParse::Ambig,
                    Some(eq) => {
                        let n = s.subrange(0, eq as int);
                        let tail = pieces_of(parts.subrange(1, parts.len() as int));
                        let eqi: int = eq as int;
                        let pieces: Seq<Piece> = if eqi + 1 < s.len() as int {
                            seq![Piece::Lit(s.subrange(eqi + 1, s.len() as int))].add(tail)
                        } else {
                            tail
                        };
                        InterpParse::Named(n, pieces)
                    }
                }
            }
        }
    }
}

// ── the per-word parse decision ──────────────────────────────────────

/// The real per-word decision of the `local` arm.
pub open spec fn parse_word(words: Seq<Word>, wi: nat) -> WordRes {
    if wi >= words.len() {
        WordRes::Refuse
    } else {
        match words[wi as int] {
            Word::Str(s) => {
                // Positional form: Str("v=") followed by the value word.
                if ends_eq(s) && wi + 1 < words.len() {
                    let n = s.subrange(0, (s.len() - 1) as int);
                    if valid_name(n) {
                        WordRes::Assign(n, Val::RawWord(words[(wi + 1) as int]), true)
                    } else {
                        WordRes::Refuse
                    }
                } else {
                    // Plain Str: split_once('='); this arm does not validate
                    // the name.
                    match find_eq(s) {
                        Some(eq) => {
                            let n = s.subrange(0, eq as int);
                            let v = s.subrange(eq as int + 1, s.len() as int);
                            WordRes::Assign(n, Val::Concat(seq![Piece::Lit(v)]), false)
                        }
                        None => WordRes::Assign(
                            s,
                            Val::Concat(seq![Piece::Lit(Seq::empty())]),
                            false,
                        ),
                    }
                }
            }
            Word::Interp(parts) => {
                match parse_interp(parts) {
                    InterpParse::Ambig => WordRes::Fail,
                    InterpParse::NoName => WordRes::Refuse,
                    InterpParse::Named(n, pieces) => {
                        if valid_name(n) {
                            WordRes::Assign(n, value_of_pieces(pieces), false)
                        } else {
                            WordRes::Refuse
                        }
                    }
                }
            }
            Word::Other => WordRes::Fail,
        }
    }
}

// ── the loop and the result ──────────────────────────────────────────

/// The real loop over words. `skip` is the `skip_next` flag carried into
/// the next index: a word with `skip == true` is consumed without parsing.
/// Every recursive call advances the index by one (that is why the measure
/// is simple).
pub open spec fn normalize_words(words: Seq<Word>, wi: nat, skip: bool) -> LoopOut
    decreases (words.len() - wi) as nat,
{
    if wi >= words.len() {
        LoopOut::Done(Seq::empty(), Seq::empty())
    } else if skip {
        normalize_words(words, wi + 1, false)
    } else {
        match parse_word(words, wi) {
            WordRes::Refuse => LoopOut::Refuse,
            WordRes::Fail => {
                match normalize_words(words, wi + 1, false) {
                    LoopOut::Refuse => LoopOut::Refuse,
                    LoopOut::Done(stmts, failed) => LoopOut::Done(
                        stmts,
                        seq![words[wi as int]].add(failed),
                    ),
                }
            }
            WordRes::Assign(n, v, skip_next) => {
                match normalize_words(words, wi + 1, skip_next) {
                    LoopOut::Refuse => LoopOut::Refuse,
                    LoopOut::Done(stmts, failed) => LoopOut::Done(
                        seq![Stmt::Assign(n, v)].add(stmts),
                        failed,
                    ),
                }
            }
        }
    }
}

/// The final result: the assignments, plus one residual `exec("local", ...)`
/// statement at the END when any word failed.
pub open spec fn local_result(words: Seq<Word>) -> Option<Seq<Stmt>> {
    match normalize_words(words, 0, false) {
        LoopOut::Refuse => None,
        LoopOut::Done(stmts, failed) => {
            if failed.len() == 0 {
                Some(stmts)
            } else {
                Some(stmts.push(Stmt::Residual(failed)))
            }
        }
    }
}

// ── block-shape predicates ───────────────────────────────────────────

/// Every statement is an assignment.
pub open spec fn all_assigns(stmts: Seq<Stmt>) -> bool {
    forall|i: int| 0 <= i < stmts.len() ==> is_assign_stmt(stmts[i])
}

/// Is this statement the residual arm?
pub open spec fn is_assign_stmt(s: Stmt) -> bool {
    match s {
        Stmt::Assign(_, _) => true,
        Stmt::Residual(_) => false,
    }
}

/// Is this statement the residual arm?
pub open spec fn is_residual_stmt(s: Stmt) -> bool {
    match s {
        Stmt::Assign(_, _) => false,
        Stmt::Residual(_) => true,
    }
}

/// The block ends in a residual statement.
pub open spec fn has_residual_tail(block: Seq<Stmt>) -> bool {
    block.len() > 0 && is_residual_stmt(block[block.len() - 1])
}

/// A well-formed block: empty, all Assigns, or Assigns followed by exactly
/// one trailing Residual.
pub open spec fn well_formed_block(stmts: Seq<Stmt>) -> bool {
    if stmts.len() == 0 {
        true
    } else if is_residual_stmt(stmts[stmts.len() - 1]) {
        forall|i: int| 0 <= i < stmts.len() - 1 ==> is_assign_stmt(stmts[i])
    } else {
        all_assigns(stmts)
    }
}

/// Helper predicate for the loop-assignments theorem.
pub open spec fn assigns_only_loop(out: LoopOut) -> bool {
    match out {
        LoopOut::Refuse => true,
        LoopOut::Done(stmts, failed) => all_assigns(stmts),
    }
}

/// Helper predicate for the well-formed-result theorem.
pub open spec fn result_well_formed(words: Seq<Word>) -> bool {
    match local_result(words) {
        None => true,
        Some(block) => well_formed_block(block),
    }
}

/// Helper predicate: a Residual tail exists iff `normalize_words` reports
/// a non-empty failed-word list.
pub open spec fn residual_rule_holds(words: Seq<Word>) -> bool {
    match local_result(words) {
        None => true,
        Some(block) => {
            has_residual_tail(block) <==> match normalize_words(words, 0, false) {
                LoopOut::Done(_, failed) => failed.len() > 0,
                LoopOut::Refuse => false,
            }
        }
    }
}

// ── general laws: string scanning ────────────────────────────────────

/// Whenever `find_eq` returns an index, it is in range, that char is '=',
/// and no earlier char is '='.
pub proof fn find_eq_some_first(s: Seq<char>, eq: nat)
    requires
        find_eq(s) == Some(eq),
    ensures
        eq < s.len(),
        s[eq as int] == '=',
        forall|j: int| 0 <= j < eq ==> s[j] != '=',
    decreases s.len(),
{
    if s.len() == 0 {
    } else if s[0] == '=' {
        assert(find_eq(s) == Some(0nat));
    } else {
        let tail = s.subrange(1, s.len() as int);
        assert(find_eq(s) == (match find_eq(tail) {
            Some(k) => Some(k + 1),
            None => None,
        }));
        assert(eq >= 1);
        let k = (eq - 1) as nat;
        assert(find_eq(tail) == Some(k));
        find_eq_some_first(tail, k);
        assert(tail[k as int] == s[eq as int]);
        assert forall|j: int| 0 <= j < eq implies s[j] != '=' by {
            if j == 0 {
                assert(s[0] != '=');
            } else {
                assert(tail[j - 1] == s[j]);
            }
        }
    }
}

/// When `find_eq` returns `None`, `s` contains no '=' at all.
pub proof fn find_eq_none_no_eq(s: Seq<char>)
    requires
        find_eq(s).is_none(),
    ensures
        forall|j: int| 0 <= j < s.len() ==> s[j] != '=',
    decreases s.len(),
{
    if s.len() == 0 {
    } else if s[0] == '=' {
        assert(find_eq(s) == Some(0nat));
    } else {
        let tail = s.subrange(1, s.len() as int);
        assert(find_eq(tail).is_none());
        find_eq_none_no_eq(tail);
        assert forall|j: int| 0 <= j < s.len() implies s[j] != '=' by {
            if j == 0 {
                assert(s[0] != '=');
            } else {
                assert(tail[j - 1] == s[j]);
            }
        }
    }
}

/// `valid_name` implies non-empty.
pub proof fn valid_name_nonempty(s: Seq<char>)
    ensures
        valid_name(s) ==> s.len() > 0,
{
}

/// `valid_name` implies every character is a name char.
pub proof fn valid_name_chars(s: Seq<char>)
    ensures
        valid_name(s) ==> (forall|i: int| 0 <= i < s.len() ==> is_name_char(s[i])),
{
}

/// `pieces_of` preserves length.
pub proof fn pieces_of_len(parts: Seq<Part>)
    ensures
        pieces_of(parts).len() == parts.len(),
    decreases parts.len(),
{
    if parts.len() == 0 {
    } else {
        let tail = parts.subrange(1, parts.len() as int);
        pieces_of_len(tail);
        assert(pieces_of(parts) == seq![piece_of(parts[0])].add(pieces_of(tail)));
    }
}

// ── general laws: block shape and ordering ───────────────────────────

/// Prepending an assignment preserves "all assignments".
pub proof fn all_assigns_prepend(a: Stmt, stmts: Seq<Stmt>)
    requires
        is_assign_stmt(a),
        all_assigns(stmts),
    ensures
        all_assigns(seq![a].add(stmts)),
{
    assert forall|i: int| 0 <= i < seq![a].add(stmts).len()
        implies is_assign_stmt(seq![a].add(stmts)[i]) by {
        if i == 0 {
            assert(seq![a].add(stmts)[0] == a);
        } else {
            assert(seq![a].add(stmts)[i] == stmts[i - 1]);
        }
    }
}

/// Every statement emitted before the residual is an Assign, for every
/// word list, start index and carried skip flag.
pub proof fn normalize_words_assigns(words: Seq<Word>, wi: nat, skip: bool)
    ensures
        assigns_only_loop(normalize_words(words, wi, skip)),
    decreases (words.len() - wi) as nat,
{
    if wi >= words.len() {
        assert(normalize_words(words, wi, skip)
            == LoopOut::Done(Seq::empty(), Seq::empty()));
    } else if skip {
        normalize_words_assigns(words, wi + 1, false);
        assert(normalize_words(words, wi, skip)
            == normalize_words(words, wi + 1, false));
    } else {
        match parse_word(words, wi) {
            WordRes::Refuse => {
                assert(normalize_words(words, wi, skip) == LoopOut::Refuse);
            }
            WordRes::Fail => {
                normalize_words_assigns(words, wi + 1, false);
                match normalize_words(words, wi + 1, false) {
                    LoopOut::Refuse => {
                        assert(normalize_words(words, wi, skip) == LoopOut::Refuse);
                    }
                    LoopOut::Done(stmts, failed) => {
                        assert(normalize_words(words, wi, skip)
                            == LoopOut::Done(stmts, seq![words[wi as int]].add(failed)));
                    }
                }
            }
            WordRes::Assign(n, v, skip_next) => {
                normalize_words_assigns(words, wi + 1, skip_next);
                match normalize_words(words, wi + 1, skip_next) {
                    LoopOut::Refuse => {
                        assert(normalize_words(words, wi, skip) == LoopOut::Refuse);
                    }
                    LoopOut::Done(stmts, failed) => {
                        all_assigns_prepend(Stmt::Assign(n, v), stmts);
                        assert(normalize_words(words, wi, skip)
                            == LoopOut::Done(
                                seq![Stmt::Assign(n, v)].add(stmts),
                                failed,
                            ));
                    }
                }
            }
        }
    }
}

/// Every accepted result is a well-formed block (empty, all Assigns, or
/// Assigns followed by one trailing Residual).
pub proof fn local_result_well_formed(words: Seq<Word>)
    ensures
        result_well_formed(words),
{
    normalize_words_assigns(words, 0, false);
    match normalize_words(words, 0, false) {
        LoopOut::Refuse => {
            assert(local_result(words).is_none());
        }
        LoopOut::Done(stmts, failed) => {
            if failed.len() == 0 {
                assert(local_result(words) == Some(stmts));
                if stmts.len() == 0 {
                } else {
                    assert(is_assign_stmt(stmts[stmts.len() - 1]));
                }
                assert(well_formed_block(stmts));
            } else {
                let block = stmts.push(Stmt::Residual(failed));
                assert(local_result(words) == Some(block));
                assert(block[block.len() - 1] == Stmt::Residual(failed));
                assert(is_residual_stmt(block[block.len() - 1]));
                assert forall|i: int| 0 <= i < block.len() - 1
                    implies is_assign_stmt(block[i]) by {
                    assert(block[i] == stmts[i]);
                }
                assert(well_formed_block(block));
            }
        }
    }
}

/// A trailing Residual statement exists exactly when the loop collected a
/// non-empty failed-word list.
pub proof fn residual_rule(words: Seq<Word>)
    ensures
        residual_rule_holds(words),
{
    normalize_words_assigns(words, 0, false);
    match normalize_words(words, 0, false) {
        LoopOut::Refuse => {
            assert(local_result(words).is_none());
        }
        LoopOut::Done(stmts, failed) => {
            if failed.len() == 0 {
                let block = stmts;
                assert(local_result(words) == Some(block));
                if block.len() > 0 {
                    assert(all_assigns(block));
                    assert(is_assign_stmt(block[block.len() - 1]));
                    assert(!is_residual_stmt(block[block.len() - 1]));
                }
                assert(!has_residual_tail(block));
            } else {
                let block = stmts.push(Stmt::Residual(failed));
                assert(local_result(words) == Some(block));
                assert(block[block.len() - 1] == Stmt::Residual(failed));
                assert(has_residual_tail(block));
            }
        }
    }
}

/// No words produce `Some(empty Block)` (and no residual).
pub proof fn empty_commands()
    ensures
        local_result(Seq::<Word>::empty()) == Some(Seq::<Stmt>::empty()),
{
    assert(normalize_words(Seq::<Word>::empty(), 0, false)
        == LoopOut::Done(Seq::empty(), Seq::empty()));
}

/// The word after a positional word is consumed: with `skip == true` the
/// loop advances one word without parsing it.
pub proof fn skip_consumes_word(words: Seq<Word>, wi: nat)
    requires
        wi < words.len(),
    ensures
        normalize_words(words, wi, true) == normalize_words(words, wi + 1, false),
{
}

// ── pins: find_eq (first '=') ────────────────────────────────────────

pub proof fn find_eq_pins() {
    reveal_with_fuel(find_eq, 6);
    assert(find_eq(seq!['a', '=', 'b']) == Some(1nat));
    assert(find_eq(seq!['=', '=']) == Some(0nat));
    assert(find_eq(seq!['a', 'b', '=']) == Some(2nat));
    assert(find_eq(seq!['a', 'b']).is_none());
    assert(find_eq(Seq::<char>::empty()).is_none());
    // A second '=' is not the split point.
    let s = seq!['x', '=', 'y', '='];
    assert(find_eq(s) == Some(1nat));
    assert(s.subrange(0, 1) == seq!['x']);
    assert(s.subrange(2, 4) == seq!['y', '=']);
}

// ── pins: per-word parse decision ────────────────────────────────────

pub proof fn parse_word_pins_pos() {
    reveal_with_fuel(find_eq, 6);
    // Positional: Str("v=") + next word -> name "v", RawWord(next), skip.
    let pos: Seq<Word> = seq![Word::Str(seq!['v', '=']), Word::Str(seq!['9'])];
    assert(pos.len() == 2);
    assert(ends_eq(seq!['v', '=']));
    assert(seq!['v', '='].subrange(0, 1) == seq!['v']);
    assert(valid_name(seq!['v']));
    assert(parse_word(pos, 0) == WordRes::Assign(
        seq!['v'],
        Val::RawWord(Word::Str(seq!['9'])),
        true,
    ));
}

pub proof fn parse_word_pins_kv() {
    reveal_with_fuel(find_eq, 6);
    // Plain v=val -> literal value.
    let kv: Seq<Word> = seq![Word::Str(seq!['v', '=', 'a', 'l'])];
    let kvs: Seq<char> = seq!['v', '=', 'a', 'l'];
    assert(find_eq(kvs) == Some(1nat));
    assert(kvs.subrange(0, 1) == seq!['v']);
    assert(kvs.subrange(2, 4) == seq!['a', 'l']);
    assert(parse_word(kv, 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![Piece::Lit(seq!['a', 'l'])]),
        false,
    ));
}

pub proof fn parse_word_pins_bare() {
    reveal_with_fuel(find_eq, 6);
    // Bare v -> empty-string value.
    let bare: Seq<Word> = seq![Word::Str(seq!['v'])];
    assert(find_eq(seq!['v']).is_none());
    assert(parse_word(bare, 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![Piece::Lit(Seq::empty())]),
        false,
    ));
}

pub proof fn parse_word_pins_last_eq() {
    reveal_with_fuel(find_eq, 6);
    // A trailing "=" with no following word is NOT positional: split_once
    // yields the empty name and empty value (source quirk, no validation).
    let last_eq: Seq<Word> = seq![Word::Str(seq!['='])];
    assert(find_eq(seq!['=']) == Some(0nat));
    assert(seq!['='].subrange(0, 0) == Seq::<char>::empty());
    assert(seq!['='].subrange(1, 1) == Seq::<char>::empty());
    assert(parse_word(last_eq, 0) == WordRes::Assign(
        Seq::empty(),
        Val::Concat(seq![Piece::Lit(Seq::empty())]),
        false,
    ));
}

pub proof fn parse_word_pins_interp() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(pieces_of, 4);
    // Interpolate: literal prefix names the variable; suffix and all later
    // parts are value pieces in order.
    let interp: Word = Word::Interp(seq![
        Part::Lit(seq!['v', '=', 'a']),
        Part::Lit(seq!['b']),
        Part::Expr,
    ]);
    let iparts: Seq<Part> = seq![
        Part::Lit(seq!['v', '=', 'a']),
        Part::Lit(seq!['b']),
        Part::Expr,
    ];
    assert(find_eq(seq!['v', '=', 'a']) == Some(1nat));
    assert(seq!['v', '=', 'a'].subrange(0, 1) == seq!['v']);
    assert(seq!['v', '=', 'a'].subrange(2, 3) == seq!['a']);
    assert(pieces_of(seq![Part::Lit(seq!['b']), Part::Expr])
        == seq![Piece::Lit(seq!['b']), Piece::Expr]);
    assert(iparts.subrange(1, 3) == seq![Part::Lit(seq!['b']), Part::Expr]);
    assert(seq![Piece::Lit(seq!['a'])].add(
        seq![Piece::Lit(seq!['b']), Piece::Expr],
    ) == seq![Piece::Lit(seq!['a']), Piece::Lit(seq!['b']), Piece::Expr]);
    assert(parse_interp(iparts) == InterpParse::Named(
        seq!['v'],
        seq![Piece::Lit(seq!['a']), Piece::Lit(seq!['b']), Piece::Expr],
    ));
    assert(valid_name(seq!['v']));
    assert(parse_word(seq![interp], 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![
            Piece::Lit(seq!['a']),
            Piece::Lit(seq!['b']),
            Piece::Expr,
        ]),
        false,
    ));
}

pub proof fn parse_word_pins_no_val() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(pieces_of, 4);
    // Interpolate with empty rest: "v=" -> empty-string value.
    let no_val: Word = Word::Interp(seq![Part::Lit(seq!['v', '='])]);
    assert(find_eq(seq!['v', '=']) == Some(1nat));
    assert(seq!['v', '='].subrange(0, 1) == seq!['v']);
    assert(seq!['v', '='].subrange(2, 2) == Seq::<char>::empty());
    assert(pieces_of(Seq::<Part>::empty()) == Seq::empty());
    assert(parse_interp(seq![Part::Lit(seq!['v', '='])])
        == InterpParse::Named(seq!['v'], Seq::empty()));
    assert(parse_word(seq![no_val], 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![Piece::Lit(Seq::empty())]),
        false,
    ));
}

pub proof fn parse_word_pins_dyn_val() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(pieces_of, 4);
    // Interpolate with one dynamic rest part: passed through.
    let dyn_val: Word = Word::Interp(seq![Part::Lit(seq!['v', '=']), Part::Expr]);
    assert(pieces_of(seq![Part::Expr]) == seq![Piece::Expr]);
    assert(find_eq(seq!['v', '=']) == Some(1nat));
    assert(seq!['v', '='].subrange(0, 1) == seq!['v']);
    assert(seq![Part::Lit(seq!['v', '=']), Part::Expr].subrange(1, 2)
        == seq![Part::Expr]);
    assert(parse_interp(seq![Part::Lit(seq!['v', '=']), Part::Expr])
        == InterpParse::Named(seq!['v'], seq![Piece::Expr]));
    assert(parse_word(seq![dyn_val], 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![Piece::Expr]),
        false,
    ));
}

pub proof fn parse_word_pins_ambiguous() {
    reveal_with_fuel(find_eq, 6);
    // Ambiguous: dynamic first part, or literal without '='.
    assert(parse_interp(seq![Part::Expr]) == InterpParse::Ambig);
    assert(parse_word(seq![Word::Interp(seq![Part::Expr])], 0) == WordRes::Fail);
    assert(find_eq(seq!['v']).is_none());
    assert(parse_interp(seq![Part::Lit(seq!['v'])]) == InterpParse::Ambig);
    assert(parse_word(seq![Word::Interp(seq![Part::Lit(seq!['v'])])], 0)
        == WordRes::Fail);
    // Other expression words also fail per-word.
    assert(parse_word(seq![Word::Other], 0) == WordRes::Fail);
}

pub proof fn parse_word_pins_invalid_positional() {
    reveal_with_fuel(find_eq, 6);
    // Refusal: invalid positional name.
    let bad_pos: Seq<Word> = seq![
        Word::Str(seq!['=', 'x', '=']),
        Word::Str(seq!['1']),
    ];
    assert(ends_eq(seq!['=', 'x', '=']));
    assert(seq!['=', 'x', '='].subrange(0, 2) == seq!['=', 'x']);
    assert(!is_name_char('='));
    assert(!valid_name(seq!['=', 'x']));
    assert(parse_word(bad_pos, 0) == WordRes::Refuse);
}

pub proof fn parse_word_pins_empty_interp() {
    reveal_with_fuel(find_eq, 6);
    // Refusal: empty interpolate parts.
    assert(parse_interp(Seq::<Part>::empty()) == InterpParse::NoName);
    assert(parse_word(seq![Word::Interp(Seq::<Part>::empty())], 0)
        == WordRes::Refuse);
}

pub proof fn parse_word_pins_invalid_interp() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(pieces_of, 4);
    // Refusal: interpolate with an empty name before '='.
    let bad_interp_parts: Seq<Part> = seq![Part::Lit(seq!['=']), Part::Lit(seq!['x'])];
    assert(find_eq(seq!['=']) == Some(0nat));
    assert(seq!['='].subrange(0, 0) == Seq::<char>::empty());
    assert(seq!['='].subrange(1, 1) == Seq::<char>::empty());
    assert(pieces_of(seq![Part::Lit(seq!['x'])]) == seq![Piece::Lit(seq!['x'])]);
    assert(parse_interp(bad_interp_parts) == InterpParse::Named(
        Seq::empty(),
        seq![Piece::Lit(seq!['x'])],
    ));
    assert(!valid_name(Seq::empty()));
    let bad_interp: Word = Word::Interp(bad_interp_parts);
    assert(parse_word(seq![bad_interp], 0) == WordRes::Refuse);
}

// ── pins: accepted local-result blocks ───────────────────────────────

pub proof fn local_result_pin_positional() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // Positional consumes the next word: its value is the raw next word and
    // the next word is NOT also normalised.
    let w0 = Word::Str(seq!['v', '=']);
    let w1 = Word::Str(seq!['x', '=', '1']);
    let pos = seq![w0, w1];
    assert(ends_eq(seq!['v', '=']));
    assert(seq!['v', '='].subrange(0, 1) == seq!['v']);
    assert(valid_name(seq!['v']));
    assert(parse_word(pos, 0) == WordRes::Assign(seq!['v'], Val::RawWord(w1), true));
    assert(normalize_words(pos, 2, false) == LoopOut::Done(Seq::empty(), Seq::empty()));
    assert(normalize_words(pos, 1, true) == LoopOut::Done(Seq::empty(), Seq::empty()));
    assert(normalize_words(pos, 0, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['v'], Val::RawWord(w1))],
        Seq::empty(),
    ));
    assert(local_result(pos) == Some(seq![
        Stmt::Assign(seq!['v'], Val::RawWord(w1)),
    ]));
}

pub proof fn local_result_pin_order() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // Two words: order of assignments is source order.
    let a = Word::Str(seq!['a', '=', '1']);
    let b = Word::Str(seq!['b', '=', '2']);
    let two = seq![a, b];
    assert(find_eq(seq!['a', '=', '1']) == Some(1nat));
    assert(seq!['a', '=', '1'].subrange(0, 1) == seq!['a']);
    assert(seq!['a', '=', '1'].subrange(2, 3) == seq!['1']);
    assert(parse_word(two, 0) == WordRes::Assign(
        seq!['a'],
        Val::Concat(seq![Piece::Lit(seq!['1'])]),
        false,
    ));
    assert(find_eq(seq!['b', '=', '2']) == Some(1nat));
    assert(seq!['b', '=', '2'].subrange(0, 1) == seq!['b']);
    assert(seq!['b', '=', '2'].subrange(2, 3) == seq!['2']);
    assert(parse_word(two, 1) == WordRes::Assign(
        seq!['b'],
        Val::Concat(seq![Piece::Lit(seq!['2'])]),
        false,
    ));
    assert(normalize_words(two, 1, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['b'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
        Seq::empty(),
    ));
    assert(seq![Stmt::Assign(seq!['a'], Val::Concat(seq![Piece::Lit(seq!['1'])]))].add(
        seq![Stmt::Assign(seq!['b'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
    ) == seq![
        Stmt::Assign(seq!['a'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
        Stmt::Assign(seq!['b'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
    ]);
    assert(normalize_words(two, 0, false) == LoopOut::Done(
        seq![
            Stmt::Assign(seq!['a'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
            Stmt::Assign(seq!['b'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
        ],
        Seq::empty(),
    ));
    assert(local_result(two) == Some(seq![
        Stmt::Assign(seq!['a'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
        Stmt::Assign(seq!['b'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
    ]));
}

pub proof fn local_result_pin_interp() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(pieces_of, 4);
    reveal_with_fuel(normalize_words, 5);
    // Interpolated concatenation reaches the Assign value.
    let interp: Seq<Word> = seq![Word::Interp(seq![
        Part::Lit(seq!['v', '=', 'a']),
        Part::Lit(seq!['b']),
        Part::Expr,
    ])];
    let iparts: Seq<Part> = seq![
        Part::Lit(seq!['v', '=', 'a']),
        Part::Lit(seq!['b']),
        Part::Expr,
    ];
    assert(find_eq(seq!['v', '=', 'a']) == Some(1nat));
    assert(seq!['v', '=', 'a'].subrange(0, 1) == seq!['v']);
    assert(seq!['v', '=', 'a'].subrange(2, 3) == seq!['a']);
    assert(pieces_of(seq![Part::Lit(seq!['b']), Part::Expr])
        == seq![Piece::Lit(seq!['b']), Piece::Expr]);
    assert(iparts.subrange(1, 3) == seq![Part::Lit(seq!['b']), Part::Expr]);
    assert(seq![Piece::Lit(seq!['a'])].add(
        seq![Piece::Lit(seq!['b']), Piece::Expr],
    ) == seq![Piece::Lit(seq!['a']), Piece::Lit(seq!['b']), Piece::Expr]);
    assert(parse_interp(iparts) == InterpParse::Named(
        seq!['v'],
        seq![Piece::Lit(seq!['a']), Piece::Lit(seq!['b']), Piece::Expr],
    ));
    assert(parse_word(interp, 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![
            Piece::Lit(seq!['a']),
            Piece::Lit(seq!['b']),
            Piece::Expr,
        ]),
        false,
    ));
    assert(normalize_words(interp, 0, false) == LoopOut::Done(
        seq![Stmt::Assign(
            seq!['v'],
            Val::Concat(seq![
                Piece::Lit(seq!['a']),
                Piece::Lit(seq!['b']),
                Piece::Expr,
            ]),
        )],
        Seq::empty(),
    ));
    assert(local_result(interp) == Some(seq![
        Stmt::Assign(
            seq!['v'],
            Val::Concat(seq![
                Piece::Lit(seq!['a']),
                Piece::Lit(seq!['b']),
                Piece::Expr,
            ]),
        ),
    ]));
}

pub proof fn local_result_pin_bare() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // Bare name gets the empty string.
    let bare: Seq<Word> = seq![Word::Str(seq!['v'])];
    assert(find_eq(seq!['v']).is_none());
    assert(parse_word(bare, 0) == WordRes::Assign(
        seq!['v'],
        Val::Concat(seq![Piece::Lit(Seq::empty())]),
        false,
    ));
    assert(normalize_words(bare, 0, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['v'], Val::Concat(seq![Piece::Lit(Seq::empty())]))],
        Seq::empty(),
    ));
    assert(local_result(bare) == Some(seq![
        Stmt::Assign(seq!['v'], Val::Concat(seq![Piece::Lit(Seq::empty())])),
    ]));
}

pub proof fn local_result_pin_empty() {
    // Empty commands: Some(empty Block), no residual.
    assert(local_result(Seq::<Word>::empty()) == Some(Seq::empty()));
}

// ── pins: failed-word residual and sibling normalisation ─────────────

pub proof fn residual_pin_mixed() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // An ambiguous word between two good words: the good words normalise in
    // order and the failed word lands in the trailing residual.
    let amb: Word = Word::Interp(seq![Part::Expr]);
    let words: Seq<Word> = seq![
        Word::Str(seq!['x', '=', '1']),
        amb,
        Word::Str(seq!['y', '=', '2']),
    ];
    assert(words.len() == 3);
    assert(words[0] == Word::Str(seq!['x', '=', '1']));
    assert(words[1] == amb);
    assert(words[2] == Word::Str(seq!['y', '=', '2']));
    assert(find_eq(seq!['x', '=', '1']) == Some(1nat));
    assert(seq!['x', '=', '1'].subrange(0, 1) == seq!['x']);
    assert(seq!['x', '=', '1'].subrange(2, 3) == seq!['1']);
    assert(parse_word(words, 0) == WordRes::Assign(
        seq!['x'],
        Val::Concat(seq![Piece::Lit(seq!['1'])]),
        false,
    ));
    assert(parse_word(words, 1) == WordRes::Fail);
    assert(find_eq(seq!['y', '=', '2']) == Some(1nat));
    assert(seq!['y', '=', '2'].subrange(0, 1) == seq!['y']);
    assert(seq!['y', '=', '2'].subrange(2, 3) == seq!['2']);
    assert(parse_word(words, 2) == WordRes::Assign(
        seq!['y'],
        Val::Concat(seq![Piece::Lit(seq!['2'])]),
        false,
    ));
    assert(normalize_words(words, 2, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
        Seq::empty(),
    ));
    assert(normalize_words(words, 1, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
        seq![amb],
    ));
    assert(seq![Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])]))].add(
        seq![Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
    ) == seq![
        Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
        Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
    ]);
    assert(normalize_words(words, 0, false) == LoopOut::Done(
        seq![
            Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
            Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
        ],
        seq![amb],
    ));
    assert(local_result(words) == Some(seq![
        Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
        Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
        Stmt::Residual(seq![amb]),
    ]));
}

pub proof fn residual_pin_complex() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // A complex word with a sibling.
    let complex: Seq<Word> = seq![
        Word::Other,
        Word::Str(seq!['y', '=', '2']),
    ];
    assert(complex.len() == 2);
    assert(complex[0] == Word::Other);
    assert(complex[1] == Word::Str(seq!['y', '=', '2']));
    assert(parse_word(complex, 0) == WordRes::Fail);
    assert(find_eq(seq!['y', '=', '2']) == Some(1nat));
    assert(seq!['y', '=', '2'].subrange(0, 1) == seq!['y']);
    assert(seq!['y', '=', '2'].subrange(2, 3) == seq!['2']);
    assert(parse_word(complex, 1) == WordRes::Assign(
        seq!['y'],
        Val::Concat(seq![Piece::Lit(seq!['2'])]),
        false,
    ));
    assert(normalize_words(complex, 1, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
        Seq::empty(),
    ));
    assert(normalize_words(complex, 0, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])]))],
        seq![Word::Other],
    ));
    assert(local_result(complex) == Some(seq![
        Stmt::Assign(seq!['y'], Val::Concat(seq![Piece::Lit(seq!['2'])])),
        Stmt::Residual(seq![Word::Other]),
    ]));
}

pub proof fn residual_pin_two_failed() {
    reveal_with_fuel(normalize_words, 5);
    // Multiple failed words keep source order in the residual.
    let two_failed: Seq<Word> = seq![Word::Other, Word::Other];
    assert(two_failed.len() == 2);
    assert(two_failed[0] == Word::Other);
    assert(two_failed[1] == Word::Other);
    assert(seq![Word::Other].add(seq![Word::Other]) == seq![Word::Other, Word::Other]);
    assert(parse_word(two_failed, 0) == WordRes::Fail);
    assert(parse_word(two_failed, 1) == WordRes::Fail);
    assert(normalize_words(two_failed, 1, false) == LoopOut::Done(
        Seq::empty(),
        seq![Word::Other],
    ));
    assert(normalize_words(two_failed, 0, false) == LoopOut::Done(
        Seq::empty(),
        seq![Word::Other, Word::Other],
    ));
    assert(local_result(two_failed) == Some(seq![
        Stmt::Residual(seq![Word::Other, Word::Other]),
    ]));
}

pub proof fn residual_pin_complex_two_failed() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // Moves good words before the residual while leaving failure orders.
    let complex_two_failed: Seq<Word> = seq![
        Word::Other,
        Word::Str(seq!['x', '=', '1']),
        Word::Other,
    ];
    assert(complex_two_failed.len() == 3);
    assert(complex_two_failed[0] == Word::Other);
    assert(complex_two_failed[1] == Word::Str(seq!['x', '=', '1']));
    assert(complex_two_failed[2] == Word::Other);
    assert(seq![Word::Other].add(seq![Word::Other]) == seq![Word::Other, Word::Other]);
    assert(parse_word(complex_two_failed, 0) == WordRes::Fail);
    assert(find_eq(seq!['x', '=', '1']) == Some(1nat));
    assert(seq!['x', '=', '1'].subrange(0, 1) == seq!['x']);
    assert(seq!['x', '=', '1'].subrange(2, 3) == seq!['1']);
    assert(parse_word(complex_two_failed, 1) == WordRes::Assign(
        seq!['x'],
        Val::Concat(seq![Piece::Lit(seq!['1'])]),
        false,
    ));
    assert(parse_word(complex_two_failed, 2) == WordRes::Fail);
    assert(normalize_words(complex_two_failed, 2, false) == LoopOut::Done(
        Seq::empty(),
        seq![Word::Other],
    ));
    assert(normalize_words(complex_two_failed, 1, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])]))],
        seq![Word::Other],
    ));
    assert(normalize_words(complex_two_failed, 0, false) == LoopOut::Done(
        seq![Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])]))],
        seq![Word::Other, Word::Other],
    ));
    assert(local_result(complex_two_failed) == Some(seq![
        Stmt::Assign(seq!['x'], Val::Concat(seq![Piece::Lit(seq!['1'])])),
        Stmt::Residual(seq![Word::Other, Word::Other]),
    ]));
}

// ── pins: refusals ───────────────────────────────────────────────────

pub proof fn refusal_pin_invalid_positional() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(normalize_words, 5);
    // An invalid positional name refuses the whole function even after a
    // sibling was already normalised: no partial block is returned.
    let bad_pos: Seq<Word> = seq![
        Word::Str(seq!['x', '=', '1']),
        Word::Str(seq!['=', 'x', '=']),
        Word::Str(seq!['9']),
    ];
    assert(bad_pos.len() == 3);
    assert(bad_pos[0] == Word::Str(seq!['x', '=', '1']));
    assert(bad_pos[1] == Word::Str(seq!['=', 'x', '=']));
    assert(bad_pos[2] == Word::Str(seq!['9']));
    assert(find_eq(seq!['x', '=', '1']) == Some(1nat));
    assert(seq!['x', '=', '1'].subrange(0, 1) == seq!['x']);
    assert(seq!['x', '=', '1'].subrange(2, 3) == seq!['1']);
    assert(parse_word(bad_pos, 0) == WordRes::Assign(
        seq!['x'],
        Val::Concat(seq![Piece::Lit(seq!['1'])]),
        false,
    ));
    assert(ends_eq(seq!['=', 'x', '=']));
    assert(seq!['=', 'x', '='].subrange(0, 2) == seq!['=', 'x']);
    assert(!is_name_char('='));
    assert(!valid_name(seq!['=', 'x']));
    assert(parse_word(bad_pos, 1) == WordRes::Refuse);
    assert(normalize_words(bad_pos, 1, false) == LoopOut::Refuse);
    assert(normalize_words(bad_pos, 0, false) == LoopOut::Refuse);
    assert(local_result(bad_pos).is_none());
}

pub proof fn refusal_pin_empty_interp() {
    reveal_with_fuel(normalize_words, 5);
    // Empty interpolate parts: name stays None -> refuse.
    let no_parts: Seq<Word> = seq![Word::Interp(Seq::<Part>::empty())];
    assert(parse_interp(Seq::<Part>::empty()) == InterpParse::NoName);
    assert(parse_word(no_parts, 0) == WordRes::Refuse);
    assert(normalize_words(no_parts, 0, false) == LoopOut::Refuse);
    assert(local_result(no_parts).is_none());
}

pub proof fn refusal_pin_invalid_interp() {
    reveal_with_fuel(find_eq, 6);
    reveal_with_fuel(pieces_of, 4);
    reveal_with_fuel(normalize_words, 5);
    // An interpolate whose literal prefix before '=' is empty -> invalid
    // name -> refuse.
    let empty_name_parts: Seq<Part> = seq![Part::Lit(seq!['=', 'x'])];
    assert(find_eq(seq!['=', 'x']) == Some(0nat));
    assert(seq!['=', 'x'].subrange(0, 0) == Seq::<char>::empty());
    assert(seq!['=', 'x'].subrange(1, 2) == seq!['x']);
    assert(pieces_of(Seq::<Part>::empty()) == Seq::empty());
    assert(parse_interp(empty_name_parts) == InterpParse::Named(
        Seq::empty(),
        seq![Piece::Lit(seq!['x'])],
    ));
    assert(!valid_name(Seq::empty()));
    let empty_name: Word = Word::Interp(empty_name_parts);
    assert(parse_word(seq![empty_name], 0) == WordRes::Refuse);
    assert(normalize_words(seq![empty_name], 0, false) == LoopOut::Refuse);
    assert(local_result(seq![empty_name]).is_none());
}

fn main() {}

} // verus!
