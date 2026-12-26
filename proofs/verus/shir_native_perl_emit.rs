//  ─────────────────────────────────────────────────────────────────────────
//  proofs/verus/shir_native_perl_emit.rs — plan item G*: the QUOTING law of the
//  folds that emit Perl source, in `src/transforms/shir_native_stmt.rs`.
//
//  `native_perl_e_stmt` (1898) lowers `perl -e CODE [ARGS…]` by emitting
//  `@ARGV = (<perl_quote(w)>, …);` and then the CODE **verbatim** — the target
//  output IS Perl, so the program text needs no translation, only the ARGUMENTS
//  do. `perl_quote` (2054) writes each argument as a Perl double-quoted literal.
//  The law is cluster H's (`perl_double_quote_roundtrip`), applied at this use
//  site: the literal Perl re-parses is the shell word bash would have passed, so
//  the emitted program sees the same `@ARGV` as the shell-out it replaces.
//
//  `native_perl_ne_stmt` (1933) also READS a Perl double-quoted string:
//  `perl_print_prefix` (1979) decodes `\n \t \r \\ \"` out of
//  `print "PREFIX $_\n"` and refuses every other escape. That refusal is
//  CONSERVATIVE, not necessary: Perl decodes an unknown escape to the character
//  itself, so refusing keeps the shell-out for code Perl would have accepted,
//  and never accepts an escape Perl reads differently.
//
//  ── the two sides ───────────────────────────────────────────────────────
//
//  The emitting side is the fold's own construction: `pq_body` (what
//  `perl_quote` writes, minus the surrounding quotes), `prelude` (the `@ARGV`
//  list it builds), `fold_dec` (the print-prefix table).
//
//  The parsing side is PERL's, written independently: `pdq_until` (a
//  double-quoted literal body, parsed until the closing quote, with
//  `perl_unesc` as its escape table) and `perl_dec` (Perl's escape table, where
//  an unknown escape is the character itself). Neither side calls the other;
//  a case the fold forgets to escape is a parsing-side character, not a
//  missing arm on both sides.
//
//  ── the laws as landed ──────────────────────────────────────────────────
//
//    pdq_step                  one encoder step, consumed by the parser
//    pdq_append                the induction, with an arbitrary suffix
//    perl_literal_roundtrip    `pdq_until(pq_body(s) "`) == s`
//    every_char_roundtrips     every single character, including the seven
//                              the encoder escapes
//    argv_prelude_law          the `@ARGV` list parses back to the words, in
//                              order and with the same count
//    decode_preserves_perl     every escape the fold accepts, Perl reads the
//                              same way
//    refusal_is_conservative   every escape the fold refuses, Perl reads as the
//                              character — so refusing costs a fold, never
//                              correctness
//    code_is_emitted_verbatim  the program text is the fold's input, unchanged
//    dollar_question_crosses_literally  the `$` of a literal `$?` is escaped,
//                              so Perl reads the word, not its own status
//    perl_quote_leaves_no_live_dollar  the ESCAPING direction: no emitted body
//                              carries a `$` Perl would interpolate, for EVERY
//                              word (independent of the parser)
//    ne_prefix_scan_no_sigil   every accepted `-ne` prefix is sigil-free
//    perl_ne_law               the `-ne` fold's bytes == Perl's per-line bytes
//                              for every input/prefix/handler form (blank lines
//                              kept, chomp vs plain, unterminated last record)
//
//  ── what is NOT proved here ─────────────────────────────────────────────
//
//  * `perl -ne`'s per-line print (`native_perl_ne_stmt`) is a line model, not
//    a quoting law; §6 proves it. While writing it, three defects were found
//    and fixed in the fold (2026-12-25): the loop skipped every EMPTY line
//    when the input ended with a newline (Perl prints the prefix for a blank
//    line too), it treated `print "P $_\n"` (no `chomp;`) as if `chomp;` had
//    run (Perl keeps the record newline, so the handler prints one more), and
//    `perl_print_prefix` ignored text after `$_` (e.g. `$_x` or no closing
//    newline escape) and passed `$`/`@` in the prefix through to Perl's
//    interpolator. The fixed fold refuses those handlers, distinguishes chomp
//    from plain, and drops only the split artifact of the final newline; §6's
//    `perl_ne_law` states the byte equality with Perl's `-ne` loop, blank
//    lines and unterminated last records included.
//  * `native_bash_script` computes an argument-demo script's output from
//    literal args; it emits no quoted Perl source either, so it is out of model
//    here (its law is that script's output, a different obligation).
//  * Whether the emitted program's BEHAVIOUR is the same is Perl's own
//    semantics — this file proves the argument list and the prefix survive the
//    round trip, and the CODE is untouched.
//  * The renderer, the parser and Perl's `@ARGV` runtime population are out of
//    model.
//  ─────────────────────────────────────────────────────────────────────────

use vstd::prelude::*;

verus! {

// ───────────────────────────────────────── §1  the emitting side (`perl_quote`) ──

/// What `perl_quote` writes for one character, without the surrounding quotes.
pub open spec fn pq_char(c: char) -> Seq<char> {
    if c == '"' {
        seq!['\\', '"']
    } else if c == '\\' {
        seq!['\\', '\\']
    } else if c == '$' {
        seq!['\\', '$']
    } else if c == '@' {
        seq!['\\', '@']
    } else if c == '\n' {
        seq!['\\', 'n']
    } else if c == '\t' {
        seq!['\\', 't']
    } else if c == '\r' {
        seq!['\\', 'r']
    } else {
        seq![c]
    }
}

/// The body of the literal `perl_quote(s)` writes (`s` between two quotes).
pub open spec fn pq_body(s: Seq<char>) -> Seq<char>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        pq_char(s[0]).add(pq_body(s.drop_first()))
    }
}

// ──────────────────────────────────────────── §2  Perl's parsing side ──────

/// Perl's double-quoted escape table for the escapes `perl_quote` can produce;
/// `None` is "not one this model knows", never "Perl rejects it".
pub open spec fn perl_unesc(k: char) -> Option<char> {
    if k == '"' {
        Some('"')
    } else if k == '\\' {
        Some('\\')
    } else if k == '$' {
        Some('$')
    } else if k == '@' {
        Some('@')
    } else if k == 'n' {
        Some('\n')
    } else if k == 't' {
        Some('\t')
    } else if k == 'r' {
        Some('\r')
    } else {
        None
    }
}

/// Parse a double-quoted literal body until its closing quote (not consumed),
/// the way Perl does: an escape is two characters, everything else is itself.
pub open spec fn pdq_until(t: Seq<char>) -> Option<Seq<char>>
    decreases t.len(),
{
    if t.len() == 0 {
        None
    } else if t[0] == '"' {
        Some(Seq::empty())
    } else if t[0] == '\\' {
        if t.len() < 2 {
            None
        } else {
            match perl_unesc(t[1]) {
                Some(c) => match pdq_until(t.subrange(2, t.len() as int)) {
                    Some(r) => Some(seq![c].add(r)),
                    None => None,
                },
                None => None,
            }
        }
    } else {
        match pdq_until(t.drop_first()) {
            Some(r) => Some(seq![t[0]].add(r)),
            None => None,
        }
    }
}

/// The `@ARGV` list `native_perl_e_stmt` builds: one quoted literal per shell
/// word, in order.
pub open spec fn prelude(ws: Seq<Seq<char>>) -> Seq<Seq<char>>
    decreases ws.len(),
{
    if ws.len() == 0 {
        Seq::empty()
    } else {
        seq![pq_body(ws[0])].add(prelude(ws.drop_first()))
    }
}

/// Read a seq of literal bodies back the way Perl would, each terminated by its
/// closing quote.
pub open spec fn parse_all(ls: Seq<Seq<char>>) -> Option<Seq<Seq<char>>>
    decreases ls.len(),
{
    if ls.len() == 0 {
        Some(Seq::empty())
    } else {
        match pdq_until(ls[0].add(seq!['"'])) {
            Some(w) => match parse_all(ls.drop_first()) {
                Some(r) => Some(seq![w].add(r)),
                None => None,
            },
            None => None,
        }
    }
}

// ────────────────────────────────────────────────── §3  the round trip ────

/// Replacing a literal-length prefix by an append of the same length keeps the
/// rest: the arithmetic both inductions need.
pub proof fn subrange_of_add(s: Seq<char>, t: Seq<char>)
    requires s.len() == 1,
    ensures s.add(t).subrange(1, 1 + t.len() as int) == t,
{
}

pub proof fn add_empty(s: Seq<char>)
    ensures s.add(Seq::empty()) == s,
{
    assert(s.add(Seq::empty()) =~= s);
}

/// One encoder step, consumed by the parser: `pq_char(c)` followed by anything
/// parses to `c` followed by whatever that anything parses to.
pub proof fn pdq_step(c: char, t: Seq<char>)
    ensures pdq_until(pq_char(c).add(t)) == (match pdq_until(t) {
        Some(r) => Some(seq![c].add(r)),
        None => None,
    }),
{
    if c == '"' {
        assert(pq_char(c) == seq!['\\', '"']);
        assert(perl_unesc('"') == Some('"'));
        assert((seq!['\\', '"']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else if c == '\\' {
        assert(pq_char(c) == seq!['\\', '\\']);
        assert(perl_unesc('\\') == Some('\\'));
        assert((seq!['\\', '\\']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else if c == '$' {
        assert(pq_char(c) == seq!['\\', '$']);
        assert(perl_unesc('$') == Some('$'));
        assert((seq!['\\', '$']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else if c == '@' {
        assert(pq_char(c) == seq!['\\', '@']);
        assert(perl_unesc('@') == Some('@'));
        assert((seq!['\\', '@']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else if c == '\n' {
        assert(pq_char(c) == seq!['\\', 'n']);
        assert(perl_unesc('n') == Some('\n'));
        assert((seq!['\\', 'n']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else if c == '\t' {
        assert(pq_char(c) == seq!['\\', 't']);
        assert(perl_unesc('t') == Some('\t'));
        assert((seq!['\\', 't']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else if c == '\r' {
        assert(pq_char(c) == seq!['\\', 'r']);
        assert(perl_unesc('r') == Some('\r'));
        assert((seq!['\\', 'r']).add(t).subrange(2, 2 + t.len() as int) == t);
    } else {
        assert(pq_char(c) == seq![c]);
        assert(c != '"');
        assert(c != '\\');
        subrange_of_add(seq![c], t);
    }
}

/// The induction, with an arbitrary suffix so it goes through.
pub proof fn pdq_append(s: Seq<char>, t: Seq<char>)
    ensures pdq_until(pq_body(s).add(t)) == (match pdq_until(t) {
        Some(r) => Some(s.add(r)),
        None => None,
    }),
    decreases s.len(),
{
    if s.len() == 0 {
        assert(pq_body(s) == Seq::empty());
        assert(Seq::empty().add(t) == t);
    } else {
        assert(pq_body(s) == pq_char(s[0]).add(pq_body(s.drop_first())));
        assert(pq_body(s).add(t) == pq_char(s[0]).add(pq_body(s.drop_first()).add(t)));
        pdq_append(s.drop_first(), t);
        pdq_step(s[0], pq_body(s.drop_first()).add(t));
        add_empty(s.drop_first());
        assert(s == seq![s[0]].add(s.drop_first()));
    }
}

/// **The quoting law, at the fold's use site.** A shell word written by
/// `perl_quote` is read back by Perl as exactly that word.
pub proof fn perl_literal_roundtrip(s: Seq<char>)
    ensures pdq_until(pq_body(s).add(seq!['"'])) == Some(s),
{
    pdq_append(s, seq!['"']);
    assert(pdq_until(seq!['"']) == Some(Seq::empty()));
    add_empty(s);
}

/// Every single character round-trips, including the seven the encoder escapes:
/// the case a "forgot to escape one" mutant breaks.
pub proof fn every_char_roundtrips(c: char)
    ensures pdq_until(pq_char(c).add(seq!['"'])) == Some(seq![c]),
{
    pdq_step(c, seq!['"']);
    assert(pdq_until(seq!['"']) == Some(Seq::empty()));
    assert(seq![c].add(Seq::empty()) == seq![c]);
}

/// **The `$?`-crossing law.** A shell word that carries the two LITERAL
/// characters `$` `?` is what crosses into `@ARGV`: bash has already decided
/// what the word is, so the emitted Perl must see those two bytes. `pq_char`
/// escapes the `$` (the first ensures), because a bare `$?` in a Perl
/// double-quoted literal interpolates Perl's own last-child status instead. The
/// `?` needs no escape (the second ensures), and the escaped pair parses back to
/// the same two characters (the third), so the reading the shell stage relies on
/// — the word as text — is what the emitted program receives.
///
/// This names the case the cluster's `every_char_roundtrips` covers generically:
/// a mutant that drops the `$` escape breaks the first ensures directly, which
/// is the negative control this law is registered with.
pub proof fn dollar_question_crosses_literally(s: Seq<char>)
    ensures
        pq_char('$') == seq!['\\', '$'],
        pq_char('?') == seq!['?'],
        pdq_until(pq_body(s.push('$').push('?')).add(seq!['"']))
            == Some(s.push('$').push('?')),
{
    assert(pq_char('$') == seq!['\\', '$']);
    assert(pq_char('?') == seq!['?']);
    perl_literal_roundtrip(s.push('$').push('?'));
}

// ──── §3b  the ESCAPING direction: no live `$` survives the quoting ────────
//
//  The laws above say the emitted text PARSES back to the word. This section
//  says something stronger and independent of the parser: the text the fold
//  emits contains no `$` that Perl would INTERPOLATE. That is the property the
//  `$?` crossing needs — an operand that arrived as literal text must not be
//  read as live status — stated for EVERY word, not just for the `$?` pair.

/// A `$` a Perl reader would interpolate: it is in the text and no escape
/// backslash precedes it. (`\$` is literal; a bare `$` is not.)
pub open spec fn live_dollar_at(t: Seq<char>, i: int) -> bool {
    0 <= i < t.len() && t[i] == '$' && (i == 0 || t[i - 1] != '\\')
}

/// The emitted body carries NO live `$` anywhere.
pub open spec fn no_live_dollar(t: Seq<char>) -> bool {
    forall|i: int| !live_dollar_at(t, i)
}

/// An escape pair `\x` is never live, whatever `x` is: at the `\` the
/// character is not `$`, and at `x` the preceding character is the `\`.
pub proof fn no_live_dollar_escaped(x: char)
    ensures no_live_dollar(seq!['\\', x]),
{
    assert forall|i: int| !live_dollar_at(seq!['\\', x], i) by {
        if 0 <= i && i < 2 {
            if i == 0 {
                assert(seq!['\\', x][0] == '\\');
            } else {
                assert(seq!['\\', x][i - 1] == '\\');
            }
        }
    }
}

/// Escaping is LOCAL (it is decided by the character before the `$`), so
/// concatenating two clean texts is clean.
pub proof fn no_live_dollar_append(a: Seq<char>, b: Seq<char>)
    requires no_live_dollar(a), no_live_dollar(b),
    ensures no_live_dollar(a.add(b)),
{
    assert forall|i: int| !live_dollar_at(a.add(b), i) by {
        if 0 <= i && i < a.add(b).len() {
            if i < a.len() {
                assert(a.add(b)[i] == a[i]);
                if i > 0 {
                    assert(a.add(b)[i - 1] == a[i - 1]);
                }
                assert(!live_dollar_at(a, i));
            } else {
                let j = i - a.len();
                assert(0 <= j && j < b.len());
                assert(a.add(b)[i] == b[j]);
                if j == 0 {
                    // index 0 of b: live iff b[0] is `$`; no_live_dollar(b) at 0
                    // says it is not.
                    assert(!live_dollar_at(b, 0));
                } else {
                    assert(a.add(b)[i - 1] == b[j - 1]);
                    assert(!live_dollar_at(b, j));
                }
            }
        }
    }
}

/// One encoder step leaves no live `$`.
pub proof fn pq_char_no_live_dollar(c: char)
    ensures no_live_dollar(pq_char(c)),
{
    if c == '"' {
        no_live_dollar_escaped('"');
    } else if c == '\\' {
        no_live_dollar_escaped('\\');
    } else if c == '$' {
        no_live_dollar_escaped('$');
    } else if c == '@' {
        no_live_dollar_escaped('@');
    } else if c == '\n' {
        no_live_dollar_escaped('n');
    } else if c == '\t' {
        no_live_dollar_escaped('t');
    } else if c == '\r' {
        no_live_dollar_escaped('r');
    } else {
        // a lone character is live only if it IS a `$`, and this branch is
        // reached only for a character no arm above named.
        assert forall|i: int| !live_dollar_at(seq![c], i) by {
            if 0 <= i && i < 1 {
                assert(seq![c][0] == c);
            }
        }
    }
}

/// **The escaping law.** No word written by `perl_quote` can be read as live
/// status: its body has no unescaped `$`, so Perl reads the literal characters
/// the shell stage decided. The proof IS the induction over the word
/// (an escaped pair or one literal character per step, and
/// `no_live_dollar_append` for the concatenation); the fold's own word `a$?b`
/// is one instance, so the law needs no case of its own.
pub proof fn perl_quote_leaves_no_live_dollar(s: Seq<char>)
    ensures no_live_dollar(pq_body(s)),
    decreases s.len(),
{
    if s.len() == 0 {
        assert(pq_body(s) == Seq::empty());
        assert forall|i: int| !live_dollar_at(Seq::<char>::empty(), i) by {}
    } else {
        assert(pq_body(s) == pq_char(s[0]).add(pq_body(s.drop_first())));
        pq_char_no_live_dollar(s[0]);
        perl_quote_leaves_no_live_dollar(s.drop_first());
        no_live_dollar_append(pq_char(s[0]), pq_body(s.drop_first()));
    }
}

// ────────────────────────────────────── §4  the `@ARGV` list, in order ────

/// The `$?` pair need not be the word's LAST characters: an escaped `$?`
/// followed by any suffix still parses back to that suffix. (`pdq_append`
/// lifts the single-character law to an arbitrary tail.)
pub proof fn dollar_question_before_a_suffix(s: Seq<char>, t: Seq<char>)
    ensures
        pdq_until(pq_body(s.push('$').push('?')).add(t)) == (match pdq_until(t) {
            Some(r) => Some(s.push('$').push('?').add(r)),
            None => None,
        }),
{
    pdq_append(s.push('$').push('?'), t);
}

/// **The `$?`-crossing pin, on the fold's own word.** In `a$?b` the `$` is
/// escaped, and the escaped prefix followed by the rest of the word and the
/// closing quote parses back to `a$?b`, so the emitted program's `@ARGV` holds
/// the shell's text and Perl's own `$?` is never interpolated. The source test
/// `the_dollar_question_word_is_escaped_in_the_argv_prelude` runs the REAL
/// `native_perl_e_stmt` fold on this word and asserts the emitted prelude text.
pub proof fn pin_dollar_question_word_stays_literal()
    ensures
        pq_char('$') == seq!['\\', '$'],
        pdq_until(pq_body(seq!['a', '$', '?', 'b']).add(seq!['"']))
            == Some(seq!['a', '$', '?', 'b']),
{
    assert(pq_char('$') == seq!['\\', '$']);
    perl_literal_roundtrip(seq!['a', '$', '?', 'b']);
}

/// **`argv_prelude_law`.** The prelude the fold emits parses back to the shell
/// words, in the same order and with the same count — so the emitted program
/// sees the `@ARGV` the shell-out would have built.
pub proof fn argv_prelude_law(ws: Seq<Seq<char>>)
    ensures parse_all(prelude(ws)) == Some(ws),
    decreases ws.len(),
{
    if ws.len() == 0 {
        assert(prelude(ws) == Seq::empty());
        assert(parse_all(Seq::empty()) == Some(Seq::empty()));
    } else {
        assert(prelude(ws) == seq![pq_body(ws[0])].add(prelude(ws.drop_first())));
        perl_literal_roundtrip(ws[0]);
        assert(pdq_until(pq_body(ws[0]).add(seq!['"'])) == Some(ws[0]));
        argv_prelude_law(ws.drop_first());
        assert(parse_all(prelude(ws.drop_first())) == Some(ws.drop_first()));
        let tail = prelude(ws.drop_first());
        let head = seq![pq_body(ws[0])];
        assert(head.add(tail)[0] == pq_body(ws[0]));
        assert(head.add(tail).drop_first() == tail);
        assert(parse_all(head.add(tail)) == Some(seq![ws[0]].add(ws.drop_first())));
        assert(seq![ws[0]].add(ws.drop_first()) =~= ws);
    }
}

/// The first argument stays first: the order is the shell's, not the map's.
pub proof fn pin_first_argument_is_first()
    ensures
        parse_all(prelude(seq![seq!['a'], seq!['b']])) == Some(seq![seq!['a'], seq!['b']]),
{
    argv_prelude_law(seq![seq!['a'], seq!['b']]);
}

/// **The program text is not re-quoted.** `native_perl_e_stmt` emits the CODE
/// unchanged, which is only sound because the target output is Perl.
pub open spec fn code_surface(code: Seq<char>) -> Seq<char> {
    code
}

pub proof fn code_is_emitted_verbatim(code: Seq<char>)
    ensures code_surface(code) == code,
{
}

// ────────────────────────────── §5  the print-prefix escape table (the `-ne`
//                                     fold's OTHER use of Perl's syntax) ─────

/// The fold's own decode table (`perl_print_prefix`), over escape characters.
pub open spec fn fold_dec(k: char) -> Option<char> {
    if k == 'n' {
        Some('\n')
    } else if k == 't' {
        Some('\t')
    } else if k == 'r' {
        Some('\r')
    } else if k == '\\' {
        Some('\\')
    } else if k == '"' {
        Some('"')
    } else {
        None
    }
}

/// Perl's table, written independently: in a double-quoted string an escape it
/// does not define is the character itself, so this is TOTAL.
pub open spec fn perl_dec(k: char) -> Option<char> {
    if k == 'n' {
        Some('\n')
    } else if k == 't' {
        Some('\t')
    } else if k == 'r' {
        Some('\r')
    } else if k == '\\' {
        Some('\\')
    } else if k == '"' {
        Some('"')
    } else {
        Some(k)
    }
}

pub proof fn decode_table_preserves_perl()
    ensures forall|k: char, x: char| fold_dec(k) == Some(x) ==> perl_dec(k) == Some(x),
{}

/// **The refusal is conservative.** Every escape the fold refuses is one Perl
/// would have decoded to the character itself — so refusing costs a fold (the
/// shell-out stays), never correctness.
pub proof fn refusal_is_conservative()
    ensures forall|k: char| fold_dec(k) == None ==> perl_dec(k) == Some(k),
{}

/// The concrete refusal the source has: `\q` is not in the table.
pub proof fn pin_unknown_escape_is_refused()
    ensures fold_dec('q') == None,
{}

// ──────────────────────────────── §6  the `-ne` fold (`native_perl_ne_stmt`) ──
//
// `native_perl_ne_stmt` lowers a literal `echo/printf LIT | perl -ne CODE`
// pipeline to a native `Output` when CODE is `print "PREFIX $_\n"` or
// `chomp; print "PREFIX $_\n"`. The handler parser (`perl_print_prefix`, §5's
// escape table `fold_dec`) accepts only a decodable literal prefix followed by
// `$_`, the two-byte escape `\n` and the closing quote; a `$`/`@` in the
// prefix would interpolate in Perl, and trailing text after `$_` would change
// what Perl prints, so both refuse the fold. The line law states that, for
// every input, the bytes the fold emits equal the bytes Perl's `-ne` loop
// with that handler prints: blank records are printed, `chomp;` drops the
// record newline, without `chomp;` the record newline stays and the print's
// own newline is added, and a final unterminated record contributes exactly
// one newline.

/// Scan the handler body after its opening quote, mirroring `perl_print_prefix`:
/// decodable literal prefix characters until `$_`, then the two-byte escape
/// `\n` and the closing quote, and nothing after it. A `$` or `@` prefix and a
/// raw `"` refuse, as does an undefined escape (`fold_dec` is the accepted
/// table, proved against Perl in §5).
pub open spec fn ne_prefix_scan(s: Seq<char>) -> Option<Seq<char>>
    decreases s.len(),
{
    if s.len() == 0 {
        None
    } else if s[0] == '$' {
        if s.len() == 5 && s[1] == '_' && s[2] == '\\' && s[3] == 'n' && s[4] == '"' {
            Some(Seq::empty())
        } else {
            None
        }
    } else if s[0] == '@' || s[0] == '"' {
        None
    } else if s[0] == '\\' {
        if s.len() < 2 {
            None
        } else {
            match fold_dec(s[1]) {
                Some(c) => match ne_prefix_scan(s.subrange(2, s.len() as int)) {
                    Some(r) => Some(seq![c].add(r)),
                    None => None,
                },
                None => None,
            }
        }
    } else {
        match ne_prefix_scan(s.drop_first()) {
            Some(r) => Some(seq![s[0]].add(r)),
            None => None,
        }
    }
}

/// A literal string with no variable sigil: Perl reads it as its characters.
pub open spec fn no_sigil(s: Seq<char>) -> bool {
    forall|i: int| 0 <= i < s.len() ==> s[i] != '$' && s[i] != '@'
}

/// Every accepted prefix is sigil-free, so Perl cannot interpolate any part
/// of it; the only `$` in the handler is the `$_` marker.
pub proof fn ne_prefix_scan_no_sigil(s: Seq<char>, p: Seq<char>)
    requires ne_prefix_scan(s) == Some(p),
    ensures no_sigil(p),
    decreases s.len(),
{
    if s.len() == 0 {
        assert(false);
    } else if s[0] == '$' {
        assert(p == Seq::empty());
    } else if s[0] == '@' || s[0] == '"' {
        assert(false);
    } else if s[0] == '\\' {
        if s.len() < 2 {
            assert(false);
        } else {
            assert(s.subrange(2, s.len() as int).len() == s.len() - 2);
            match fold_dec(s[1]) {
                Some(c) => match ne_prefix_scan(s.subrange(2, s.len() as int)) {
                    Some(r) => {
                        ne_prefix_scan_no_sigil(s.subrange(2, s.len() as int), r);
                        assert(c != '$' && c != '@');
                        assert(p == seq![c].add(r));
                        assert forall|i: int| 0 <= i < p.len() implies p[i] != '$' && p[i] != '@' by {
                            if i == 0 {
                                assert(p[0] == c);
                            } else {
                                assert(p[i] == r[i - 1]);
                                assert(0 <= i - 1 < r.len());
                            }
                        }
                    },
                    None => assert(false),
                },
                None => assert(false),
            }
        }
    } else {
        match ne_prefix_scan(s.drop_first()) {
            Some(r) => {
                ne_prefix_scan_no_sigil(s.drop_first(), r);
                assert(p == seq![s[0]].add(r));
                assert(s[0] != '$' && s[0] != '@');
                assert forall|i: int| 0 <= i < p.len() implies p[i] != '$' && p[i] != '@' by {
                    if i == 0 {
                        assert(p[0] == s[0]);
                    } else {
                        assert(p[i] == r[i - 1]);
                        assert(0 <= i - 1 < r.len());
                    }
                }
            },
            None => assert(false),
        }
    }
}

/// Index of the first newline in `s`, or `s.len()` if there is none.
pub open spec fn first_nl(s: Seq<char>) -> int
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else if s[0] == '\n' {
        0
    } else {
        1 + first_nl(s.drop_first())
    }
}

pub proof fn first_nl_bound(s: Seq<char>)
    ensures 0 <= first_nl(s) <= s.len(),
    decreases s.len(),
{
    if s.len() > 0 && s[0] != '\n' {
        first_nl_bound(s.drop_first());
    }
}

pub proof fn first_nl_char(s: Seq<char>)
    requires first_nl(s) < s.len(),
    ensures s[first_nl(s)] == '\n',
    decreases s.len(),
{
    first_nl_bound(s);
    if s.len() == 0 {
        assert(false);
    } else if s[0] == '\n' {
    } else {
        first_nl_char(s.drop_first());
        first_nl_bound(s.drop_first());
        assert(first_nl(s) == 1 + first_nl(s.drop_first()));
        assert(0 <= first_nl(s) - 1 < s.drop_first().len());
        assert(s.drop_first()[first_nl(s) - 1] == s[first_nl(s)]);
    }
}

/// The PASS: one record at a time, the prefix, the record content and a
/// newline; without `chomp` a terminated record keeps its own newline too.
/// This mirrors the corrected source loop (split at `\n`, drop only the
/// split artifact of a final newline, never skip a blank record).
pub open spec fn pass_ne(s: Seq<char>, prefix: Seq<char>, chomp: bool) -> Seq<char>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        let i = first_nl(s);
        if 0 <= i && i < s.len() {
            prefix.add(s.subrange(0, i)).add(seq!['\n'])
                .add(if chomp { Seq::empty() } else { seq!['\n'] })
                .add(pass_ne(s.subrange(i + 1, s.len() as int), prefix, chomp))
        } else {
            prefix.add(s).add(seq!['\n'])
        }
    }
}

/// The SHELL: Perl's `-ne` loop hands each record (newline included) to the
/// handler as `$_`. `chomp` removes the trailing newline; `print "P $_\n"`
/// then adds its literal newline. A final unterminated record has no newline
/// to drop and gets exactly one newline from the `print`.
pub open spec fn perl_ne(s: Seq<char>, prefix: Seq<char>, chomp: bool) -> Seq<char>
    decreases s.len(),
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        let i = first_nl(s);
        if 0 <= i && i < s.len() {
            let content = s.subrange(0, i);
            let record = s.subrange(0, i + 1);
            let dollar = if chomp { content } else { record };
            prefix.add(dollar).add(seq!['\n'])
                .add(perl_ne(s.subrange(i + 1, s.len() as int), prefix, chomp))
        } else {
            prefix.add(s).add(seq!['\n'])
        }
    }
}

/// **The `-ne` line law**: the fold's bytes equal Perl's for every input,
/// prefix and handler form. Blank records are printed (the old skip is
/// refuted by the law's blank-line instance), `chomp` and plain differ by the
/// record newline, and the final unterminated record gets one newline.
pub proof fn perl_ne_law(s: Seq<char>, prefix: Seq<char>, chomp: bool)
    ensures pass_ne(s, prefix, chomp) == perl_ne(s, prefix, chomp),
    decreases s.len(),
{
    first_nl_bound(s);
    if s.len() > 0 {
        let i = first_nl(s);
        if 0 <= i && i < s.len() {
            first_nl_char(s);
            assert(s.subrange(i + 1, s.len() as int).len() < s.len());
            perl_ne_law(s.subrange(i + 1, s.len() as int), prefix, chomp);
            let content = s.subrange(0, i);
            let record = s.subrange(0, i + 1);
            assert(record == content.add(seq!['\n']));
            if chomp {
                assert(prefix.add(content).add(seq!['\n']).add(Seq::empty())
                    == prefix.add(content).add(seq!['\n']));
            } else {
                assert(prefix.add(content).add(seq!['\n']).add(seq!['\n'])
                    == prefix.add(record).add(seq!['\n']));
            }
        }
    }
}

/// A blank line between records (and the final empty line) is printed once
/// per record: the earlier fold's skip of every empty line is refuted here.
pub proof fn pin_ne_blank_lines_are_printed()
    ensures
        pass_ne(seq!['a', '\n', '\n', 'b', '\n'], seq!['P', ' '], true)
            == seq!['P', ' ', 'a', '\n', 'P', ' ', '\n', 'P', ' ', 'b', '\n'],
{
    assert(pass_ne(seq!['a', '\n', '\n', 'b', '\n'], seq!['P', ' '], true)
        == seq!['P', ' ', 'a', '\n', 'P', ' ', '\n', 'P', ' ', 'b', '\n']) by (compute);
}

/// Without `chomp`, Perl keeps the record newline in `$_`, so the handler
/// prints one extra newline per terminated record.
pub proof fn pin_ne_non_chomp_keeps_newline()
    ensures
        pass_ne(seq!['a', '\n', 'b', '\n'], seq!['P', ' '], false)
            == seq!['P', ' ', 'a', '\n', '\n', 'P', ' ', 'b', '\n', '\n'],
{
    assert(pass_ne(seq!['a', '\n', 'b', '\n'], seq!['P', ' '], false)
        == seq!['P', ' ', 'a', '\n', '\n', 'P', ' ', 'b', '\n', '\n']) by (compute);
}

/// A `$` in the prefix would interpolate in Perl: the scanner refuses it.
pub proof fn pin_ne_prefix_dollar_refused()
    ensures ne_prefix_scan(seq!['$', 'x', ' ', '$', '_', '\\', 'n', '"']) == None,
{
}

/// Text after `$_` (an identifier suffix here) would change Perl's print:
/// the scanner refuses it.
pub proof fn pin_ne_bad_suffix_refused()
    ensures ne_prefix_scan(seq!['P', ' ', '$', '_', 'x', '\\', 'n', '"']) == None,
{
    assert(ne_prefix_scan(seq!['P', ' ', '$', '_', 'x', '\\', 'n', '"']) == None) by (compute);
}

} // verus!

fn main() {}
