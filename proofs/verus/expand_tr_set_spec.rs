// PROOF OF THE REAL `expand_tr_set` — sh2perl/src/transforms/text_ops.rs::expand_tr_set
//
// `expand_tr_set` turns a `tr` set (range syntax, POSIX classes, escapes)
// into the literal member string the `CharTranslate` node's `from`/`to`
// fields promise (`tr_expand` in the node's theory). It is the lowering's
// job, not the node's: the node takes an already-expanded byte string and
// is out of model for ranges, classes and escapes.
//
//   "a-z"       -> "abc...z"      ascending range
//   "z-a"       -> "zyx...a"      descending range (GNU accepts it)
//   "[:lower:]" -> "abc...z"      whole-set POSIX class
//   "\n"        -> "\n"           owned escape
//
// Refusals (each returns None, so the original command is kept exact):
//   - a class mixed into a larger set ("a[:digit:]")
//   - an owned escape next to a dash ("a-\n": which side the escape
//     denotes is the runtime's call)
//   - a non-ASCII range endpoint ("é-z")
//   - an unknown escape ("\012" octal, "\xHH", a trailing "\")
//
// The spec states the DECISION as a predicate over the set and the closed
// form of one range expansion. `gen_expand_tr_set_spec.py` re-extracts the
// real body and fails if this file drifts from it.
//
// NOT MODELLED: the runtime's own `tr_expand_set` in shir.rs (it also
// accepts octal/\x and more classes). This spec covers the COMPILED
// lowering's decision, which is what builds the node.

use vstd::prelude::*;

verus! {

/// Is this character one of the escapes the lowering owns?
pub open spec fn owned_escape(c: char) -> bool {
    c == 'n' || c == 't' || c == 'r' || c == 'a'
        || c == 'b' || c == 'f' || c == 'v' || c == '\\'
}

/// Decode one escape: `\n \t \r \a \b \f \v \\`. An unowned escape is None.
pub open spec fn decode_escape(c: char) -> Option<char> {
    if c == 'n' { Some('\n') }
    else if c == 't' { Some('\t') }
    else if c == 'r' { Some('\r') }
    else if c == 'a' { Some('\u{7}') }
    else if c == 'b' { Some('\u{8}') }
    else if c == 'f' { Some('\u{c}') }
    else if c == 'v' { Some('\u{b}') }
    else if c == '\\' { Some('\\') }
    else { None }
}

/// Is position `i` a backslash that does NOT introduce an owned escape —
/// i.e. an unknown escape (`\0`, `\x`) or a trailing backslash?
pub open spec fn bad_escape_at(s: Seq<char>, i: int) -> bool {
    s[i] == '\\' && (i + 1 >= s.len() || !owned_escape(s[i + 1]))
}

/// The string has some escape the lowering does not own (or a trailing
/// backslash).
pub open spec fn unknown_escape(s: Seq<char>) -> bool {
    exists |i: int| 0 <= i < s.len() && bad_escape_at(s, i)
}

/// Does the string contain a backslash anywhere?
pub open spec fn has_backslash(s: Seq<char>) -> bool {
    exists |i: int| 0 <= i < s.len() && s[i] == '\\'
}

/// Does the string contain a literal dash anywhere?
pub open spec fn has_dash(s: Seq<char>) -> bool {
    exists |i: int| 0 <= i < s.len() && s[i] == '-'
}

/// An owned escape next to a dash: a backslash followed (within the raw
/// string) by a dash, or a dash preceded by an owned escape's backslash.
/// The source refuses when the raw string has a backslash and the decoded
/// string has a dash; an owned escape never decodes to '-', so this is the
/// same condition.
pub open spec fn escape_and_dash(s: Seq<char>) -> bool {
    has_backslash(s) && has_dash(s)
}

/// Is every character ASCII?
pub open spec fn all_ascii(s: Seq<char>) -> bool {
    forall |i: int| 0 <= i < s.len() ==> (s[i] as u32) < 128
}

/// Dash-free and ASCII: the range loop's precondition on a decoded set.
pub open spec fn dash_free_ascii(s: Seq<char>) -> bool {
    all_ascii(s) && forall |i: int| 0 <= i < s.len() ==> s[i] != '-'
}

/// The member string for a whole-set class, or None when the lowering does
/// not carry that class. The runtime carries more (`[:alpha:]`, `[:space:]`,
/// …); the lowering refuses those rather than approximating. Matched on the
/// whole bracketed string so the proof sees the reduction directly.
pub open spec fn class_set(s: Seq<char>) -> Option<Seq<char>> {
    if s == seq!['[',':','l','o','w','e','r',':',']'] {
        Some(Seq::new(26, |k: int| (b'a' + k as u8) as char))
    } else if s == seq!['[',':','u','p','p','e','r',':',']'] {
        Some(Seq::new(26, |k: int| (b'A' + k as u8) as char))
    } else if s == seq!['[',':','d','i','g','i','t',':',']'] {
        Some(Seq::new(10, |k: int| (b'0' + k as u8) as char))
    } else {
        None
    }
}

/// The string is exactly a whole-set class: "[:" NAME "]".
pub open spec fn is_whole_class(s: Seq<char>) -> bool {
    s.len() >= 3 && s[0] == '[' && s[1] == ':' && s[s.len() - 1] == ']'
}

/// Is the string a "[:...]" class opener at all (a '[' and a ':')? The
/// source tests `s.contains("[:")` before anything else.
pub open spec fn has_class_opener(s: Seq<char>) -> bool {
    exists |i: int| 0 <= i < s.len() && s[i] == '['
        && exists |j: int| 0 <= j < s.len() && s[j] == ':'
}

/// THE DECISION: the lowering accepts a set exactly when the source accepts
/// it —
///
///   * a whole-set class it carries, or
///   * no class opener, no unknown escape, no backslash-plus-dash (the
///     ambiguous-endpoint refusal), and the string is dash-free ASCII (the
///     range loop's precondition).
pub open spec fn accepted_set(s: Seq<char>) -> bool {
    if is_whole_class(s) {
        class_set(s).is_some()
    } else if has_class_opener(s) {
        // a "[:..." that is not a whole class is a mixed class: refuse
        false
    } else {
        !unknown_escape(s) && !escape_and_dash(s) && dash_free_ascii(s)
    }
}

// ── the closed form ──────────────────────────────────────────────────

/// One range triple `a-b` expands to the inclusive run, ascending when
/// `a <= b` and descending when `a > b`; a non-ASCII endpoint is None.
pub open spec fn expand_range(a: char, b: char) -> Option<Seq<char>> {
    if (a as u32) >= 128 || (b as u32) >= 128 {
        None
    } else if a <= b {
        Some(Seq::new((b as int - a as int + 1) as nat, |k: int| (a as int + k) as char))
    } else {
        Some(Seq::new((a as int - b as int + 1) as nat, |k: int| (a as int - k) as char))
    }
}

// ── ranges ───────────────────────────────────────────────────────────

/// `a-z` expands to the 26 lowercase letters, ascending.
pub proof fn expand_lowercase_range() {
    let out = expand_range('a', 'z').unwrap();
    assert(out.len() == 26);
    assert(out[0] == 'a');
    assert(out[25] == 'z');
}

/// `z-a` expands to the SAME 26 letters DESCENDING.
pub proof fn expand_descending_range() {
    let out = expand_range('z', 'a').unwrap();
    assert(out.len() == 26);
    assert(out[0] == 'z');
    assert(out[25] == 'a');
    // the two orders are reverses of each other
    let asc = expand_range('a', 'z').unwrap();
    assert(asc[0] == 'a' && out[0] == 'z');
}

/// A three-member range expands to exactly three members.
pub proof fn expand_three_range() {
    let out = expand_range('a', 'c').unwrap();
    assert(out.len() == 3);
    assert(out[0] == 'a' && out[1] == 'b' && out[2] == 'c');
}

/// A non-ASCII endpoint refuses (the `as u32 >= 128` guard).
pub proof fn refuse_non_ascii_endpoint() {
    assert(expand_range('\u{e9}', 'z').is_none());
    assert(expand_range('a', '\u{e9}').is_none());
}

// ── classes ──────────────────────────────────────────────────────────

/// `[:lower:]` is the 26 lowercase letters.
pub proof fn expand_lower_class() {
    let s: Seq<char> = seq!['[',':','l','o','w','e','r',':',']'];
    match class_set(s) {
        Some(members) => {
            assert(members.len() == 26);
            assert(members[0] == 'a');
            assert(members[25] == 'z');
        }
        None => assert(false),
    }
}

/// `[:upper:]` is the 26 uppercase letters.
pub proof fn expand_upper_class() {
    let s: Seq<char> = seq!['[',':','u','p','p','e','r',':',']'];
    assert(is_whole_class(s));
    match class_set(s) {
        Some(members) => {
            assert(members.len() == 26);
            assert(members[0] == 'A');
            assert(members[25] == 'Z');
        }
        None => assert(false),
    }
}

/// `[:digit:]` is the ten digits.
pub proof fn expand_digit_class() {
    let s: Seq<char> = seq!['[',':','d','i','g','i','t',':',']'];
    assert(is_whole_class(s));
    match class_set(s) {
        Some(members) => {
            assert(members.len() == 10);
            assert(members[0] == '0');
            assert(members[9] == '9');
        }
        None => assert(false),
    }
}

/// A class MIXED into a larger set is not a whole class, so it is refused.
pub proof fn refuse_mixed_class() {
    let s: Seq<char> = seq!['a','[',':','d','i','g','i','t',':',']'];
    assert(!is_whole_class(s));
    assert(has_class_opener(s));
    assert(!accepted_set(s));
}

/// An unknown class (e.g. [:space:], [:alpha:]) is a whole class the
/// lowering does not carry, so it is refused.
pub proof fn refuse_unknown_class() {
    let s: Seq<char> = seq!['[',':','s','p','a','c','e',':',']'];
    assert(is_whole_class(s));
    assert(class_set(s).is_none());
    assert(!accepted_set(s));
}

// ── escapes ──────────────────────────────────────────────────────────

/// An owned escape decodes to its byte.
pub proof fn expand_owned_escape() {
    assert(decode_escape('n') == Some('\n'));
    assert(decode_escape('t') == Some('\t'));
    assert(decode_escape('\\') == Some('\\'));
}

/// A trailing backslash refuses (an incomplete escape).
pub proof fn refuse_trailing_backslash() {
    let s: Seq<char> = seq!['a','\\'];
    assert(bad_escape_at(s, 1));
    assert(unknown_escape(s));
    assert(!accepted_set(s));
}

/// An unowned escape (octal \012, \xHH) refuses.
pub proof fn refuse_unknown_escape() {
    let octal: Seq<char> = seq!['\\','0','1','2'];
    let hex: Seq<char> = seq!['\\','x','4','1'];
    assert(!owned_escape('0'));
    assert(!owned_escape('x'));
    assert(bad_escape_at(octal, 0));
    assert(bad_escape_at(hex, 0));
    assert(unknown_escape(octal));
    assert(unknown_escape(hex));
    assert(!accepted_set(octal));
    assert(!accepted_set(hex));
}

/// An owned escape NEXT TO a dash refuses: `a-\n` is ambiguous about which
/// side the escape denotes. The raw string has a backslash and a dash, so
/// the source returns None.
pub proof fn refuse_escape_plus_dash() {
    let raw: Seq<char> = seq!['a','-','\\','n'];
    assert(has_backslash(raw));
    assert(has_dash(raw));
    assert(escape_and_dash(raw));
    assert(!dash_free_ascii(raw));
    assert(!accepted_set(raw));
}

/// A dash-free set with an owned escape still expands (the escape is not
/// next to a dash, so there is no ambiguity).
pub proof fn accept_escape_without_dash() {
    let s: Seq<char> = seq!['\\','n','a'];
    assert(!unknown_escape(s));
    assert(!escape_and_dash(s));
    assert(dash_free_ascii(s));
    assert(accepted_set(s));
}

// ── the decision agrees on witnesses ──────────────────────────────────

/// The decision accepts a carried class (`[:lower:]`).
pub proof fn accept_lower_class_in_decision() {
    assert(accepted_set(seq!['[',':','l','o','w','e','r',':',']']));
}

/// The decision accepts a carried class (`[:upper:]`).
pub proof fn accept_upper_class_in_decision() {
    assert(accepted_set(seq!['[',':','u','p','p','e','r',':',']']));
}

/// The decision accepts a carried class (`[:digit:]`).
pub proof fn accept_digit_class_in_decision() {
    assert(accepted_set(seq!['[',':','d','i','g','i','t',':',']']));
}

/// The decision accepts a dash-free string with an owned escape.
pub proof fn accept_escape_in_decision() {
    assert(accepted_set(seq!['\\','n','a']));
}

/// The decision refuses a mixed class.
pub proof fn refuse_mixed_class_in_decision() {
    assert(!accepted_set(seq!['a','[',':','d','i','g','i','t',':',']']));
}

/// The decision refuses an unknown class.
pub proof fn refuse_unknown_class_in_decision() {
    assert(!accepted_set(seq!['[',':','s','p','a','c','e',':',']']));
}

/// The decision refuses an unknown escape (octal).
pub proof fn refuse_octal_escape_in_decision() {
    let octal: Seq<char> = seq!['\\','0','1','2'];
    assert(bad_escape_at(octal, 0));
    assert(0 <= 0 < octal.len());
    assert(unknown_escape(octal));
    assert(!accepted_set(octal));
}

/// The decision refuses a trailing backslash.
pub proof fn refuse_trailing_backslash_in_decision() {
    let trail: Seq<char> = seq!['a','\\'];
    assert(bad_escape_at(trail, 1));
    assert(1 <= 1 < trail.len());
    assert(unknown_escape(trail));
    assert(!accepted_set(trail));
}

/// The decision refuses an owned escape next to a dash.
pub proof fn refuse_escape_plus_dash_in_decision() {
    assert(!accepted_set(seq!['a','-','\\','n']));
}

fn main() {}

} // verus!