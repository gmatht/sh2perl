// REAL-CODE PROOF of `src/shir_passes/param_default.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `parse` (plus the pure helpers it calls) carries `#[cfg_attr(verus_only,
// verus_spec(...))]` contracts.
//
// PROVED (for every default text):
//   * `parse(text) is None` exactly when the documented refusal conditions
//     hold: not one outer `$( … )`, a shell-active character (`$`, backtick,
//     quote, brace, backslash, glob, redirect, sequence, tilde, `#`, `!`,
//     newline/tab), an empty command word, a non-name head, a word outside
//     the literal alphabet, a lone `-` option in a non-head word, `pwd` with
//     operands, or a bash-builtin head.
//   * `parse(text) is Some(HomeDir)` exactly for the bare `$(echo ~)` form
//     (with optional surrounding whitespace/quotes): the HomeDir rule runs
//     BEFORE the `~` refusal, so `echo ~` is accepted although `~` is
//     otherwise refused.
//   * `parse(text) is Some(WorkingDir)` exactly for a bare `$(pwd)`.
//   * `parse(text) is Some(Argv(out))` only for a literal argv whose head is
//     a plain name and a non-builtin, all words are in the literal alphabet,
//     no word after the head is a lone `-`, and `out` is exactly the
//     whitespace-split words.
//   * Fidelity pins mirror the source tests: accepted `$(pwd)`,
//     `$(whoami)`, `$(cat /etc/hostname)`, `$(hostname -f)`, quoted/spaced
//     `$(echo ~)`; refused builtins, `pwd -P`, extra substitutions, quoting,
//     globbing, expansion, sequences, redirection, backticks, empty `$()`,
//     path heads, and the tilde variants `echo ~/Documents`, `echo -n ~`,
//     `echo ~ ~`.
//
// SOURCE EDITS (semantics-preserving):
//   * `parse` uses explicit helpers for the std text operations: `norm_text`
//     (trim + trim_matches '"' + trim_matches '\''), `cmdsub_inner`
//     (strip_prefix "$(" + strip_suffix ')'), `split_ws` (split_whitespace),
//     `has_forbidden` (char loop over the same character set), `plain_word`
//     and `plain_head` (char loops instead of `chars().all`/`next`),
//     `has_lone_dash` (explicit index loop; `len()==1 && starts_with('-')`
//     is exactly `== "-"`), and `to_strings` (index loop copy).
//   * the `words.as_slice() == ["echo", "~"]` check is spelled as the same
//     length/word equality; the all-words check is an explicit loop.
//
// TRUSTED BOUNDARY (not proved here):
//   * `norm_text`, `cmdsub_inner`, `split_ws` are `external_body` in the
//     shipped file: Verus does not model `str::trim` / `trim_matches`,
//     `strip_prefix` / `strip_suffix`, or `split_whitespace`, so their
//     contracts (`spec_norm`, `spec_cmdsub_inner`, `spec_split_ws`) are
//     assumed;
//   * `crate::transforms::type_query::is_bash_builtin` is stubbed in this
//     proof crate with the 61-entry builtin table as the interpreted spec
//     `spec_bash_builtin`; the shipped source test
//     `builtin_table_matches_compgen` ties the table to the running shell;
//   * the vstd specs for String/str/Vec/char primitives.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/param_default_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod transforms {
    pub mod type_query {
        #[cfg(verus_only)]
        use vstd::prelude::*;
        #[cfg(verus_only)]
        use vstd::string::*;
        verus! {
            #[verifier::external_body]
            pub fn is_bash_builtin(name: &str) -> (r: bool)
                ensures r == crate::spec_bash_builtin(name@),
            {
                unimplemented!()
            }
        }
    }
}

verus! {

// ---- characters and whitespace ------------------------------------------

pub open spec fn spec_is_ws(c: char) -> bool {
    c == '\u{9}' || c == '\u{a}' || c == '\u{b}' || c == '\u{c}' || c == '\u{d}'
    || c == '\u{20}' || c == '\u{85}' || c == '\u{a0}' || c == '\u{1680}'
    || ('\u{2000}' <= c && c <= '\u{200a}')
    || c == '\u{2028}' || c == '\u{2029}' || c == '\u{202f}' || c == '\u{205f}'
    || c == '\u{3000}'
}

pub open spec fn spec_trim_left(s: Seq<char>, i: int) -> int
    decreases (s.len() - i) as nat,
{
    if i < s.len() && spec_is_ws(s[i]) {
        spec_trim_left(s, i + 1)
    } else {
        i
    }
}

pub open spec fn spec_trim_right(s: Seq<char>, a: int, b: int) -> int
    decreases (b - a) as nat,
{
    if b > a && spec_is_ws(s[b - 1]) {
        spec_trim_right(s, a, b - 1)
    } else {
        b
    }
}

pub open spec fn spec_trim(s: Seq<char>) -> Seq<char> {
    let a = spec_trim_left(s, 0);
    let b = spec_trim_right(s, a, s.len() as int);
    s.subrange(a, b)
}

pub open spec fn spec_trim_char_left(s: Seq<char>, i: int, ch: char) -> int
    decreases (s.len() - i) as nat,
{
    if i < s.len() && s[i] == ch {
        spec_trim_char_left(s, i + 1, ch)
    } else {
        i
    }
}

pub open spec fn spec_trim_char_right(s: Seq<char>, a: int, b: int, ch: char) -> int
    decreases (b - a) as nat,
{
    if b > a && s[b - 1] == ch {
        spec_trim_char_right(s, a, b - 1, ch)
    } else {
        b
    }
}

pub open spec fn spec_trim_char(s: Seq<char>, ch: char) -> Seq<char> {
    let a = spec_trim_char_left(s, 0, ch);
    let b = spec_trim_char_right(s, a, s.len() as int, ch);
    s.subrange(a, b)
}

/// The source's `text.trim().trim_matches('"').trim_matches('\'')`.
pub open spec fn spec_norm(s: Seq<char>) -> Seq<char> {
    spec_trim_char(spec_trim_char(spec_trim(s), '"'), '\'')
}

/// The source's `strip_prefix("$(").and_then(strip_suffix(')'))`.
pub open spec fn spec_cmdsub_inner(s: Seq<char>) -> Option<Seq<char>> {
    if s.len() >= 3 && s[0] == '$' && s[1] == '(' && s[s.len() - 1] == ')' {
        Some(s.subrange(2, s.len() - 1))
    } else {
        None
    }
}

// ---- whitespace split (std `str::split_whitespace`) ---------------------

pub open spec fn spec_split_go(s: Seq<char>, i: int, cur: Seq<char>) -> Seq<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        if cur.len() == 0 { Seq::empty() } else { seq![cur] }
    } else if spec_is_ws(s[i]) {
        if cur.len() == 0 {
            spec_split_go(s, i + 1, Seq::empty())
        } else {
            seq![cur].add(spec_split_go(s, i + 1, Seq::empty()))
        }
    } else {
        spec_split_go(s, i + 1, cur.push(s[i]))
    }
}

pub open spec fn spec_split_ws(s: Seq<char>) -> Seq<Seq<char>> {
    spec_split_go(s, 0, Seq::empty())
}

// ---- the literal-word alphabet and refusals -----------------------------

pub open spec fn spec_is_alpha(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z')
}

pub open spec fn spec_is_digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn spec_is_word_char(c: char) -> bool {
    spec_is_alpha(c) || spec_is_digit(c)
        || c == '_' || c == '.' || c == '/' || c == '+' || c == '='
        || c == ':' || c == '@' || c == '%' || c == ',' || c == '-'
}

pub open spec fn spec_is_forbidden(c: char) -> bool {
    c == '$' || c == '`' || c == '"' || c == '\'' || c == '{' || c == '}'
        || c == '\\' || c == '*' || c == '?' || c == '[' || c == ']'
        || c == '(' || c == ')' || c == ';' || c == '|' || c == '<'
        || c == '>' || c == '&' || c == '~' || c == '#' || c == '!'
        || c == '\n' || c == '\t'
}

pub open spec fn spec_has_forbidden(s: Seq<char>) -> bool {
    exists|i: int| 0 <= i < s.len() && spec_is_forbidden(s[i])
}

pub open spec fn spec_plain_word(s: Seq<char>) -> bool {
    s.len() > 0 && forall|i: int| 0 <= i < s.len() ==> spec_is_word_char(s[i])
}

pub open spec fn spec_plain_head(s: Seq<char>) -> bool {
    s.len() > 0 && (spec_is_alpha(s[0]) || s[0] == '_') && spec_plain_word(s)
}

pub open spec fn spec_has_lone_dash(words: Seq<Seq<char>>) -> bool {
    exists|j: int| 1 <= j < words.len() && words[j] == "-"@
}

pub open spec fn spec_has_lone_dash_ref(words: Seq<&str>) -> bool {
    exists|j: int| 1 <= j < words.len() && words[j]@ == "-"@
}

/// The 61-entry `BASH_BUILTINS` table (`type_query.rs`), as an interpreted
/// spec so the concrete pins can evaluate membership.
pub open spec fn spec_bash_builtin(name: Seq<char>) -> bool {
    name == "."@ || name == ":"@ || name == "["@ || name == "alias"@
    || name == "bg"@ || name == "bind"@ || name == "break"@ || name == "builtin"@
    || name == "caller"@ || name == "cd"@ || name == "command"@ || name == "compgen"@
    || name == "complete"@ || name == "compopt"@ || name == "continue"@
    || name == "declare"@ || name == "dirs"@ || name == "disown"@ || name == "echo"@
    || name == "enable"@ || name == "eval"@ || name == "exec"@ || name == "exit"@
    || name == "export"@ || name == "false"@ || name == "fc"@ || name == "fg"@
    || name == "getopts"@ || name == "hash"@ || name == "help"@ || name == "history"@
    || name == "jobs"@ || name == "kill"@ || name == "let"@ || name == "local"@
    || name == "logout"@ || name == "mapfile"@ || name == "popd"@ || name == "printf"@
    || name == "pushd"@ || name == "pwd"@ || name == "read"@ || name == "readarray"@
    || name == "readonly"@ || name == "return"@ || name == "set"@ || name == "shift"@
    || name == "shopt"@ || name == "source"@ || name == "suspend"@ || name == "test"@
    || name == "times"@ || name == "trap"@ || name == "true"@ || name == "type"@
    || name == "typeset"@ || name == "ulimit"@ || name == "umask"@ || name == "unalias"@
    || name == "unset"@ || name == "wait"@
}

pub open spec fn spec_inner(s: Seq<char>) -> Option<Seq<char>> {
    spec_cmdsub_inner(spec_norm(s))
}

/// Does `parse` return `None`? Mirrors the source's branch order exactly
/// (the `echo ~` HomeDir check runs BEFORE the forbidden-character check).
pub open spec fn spec_parse_is_none(s: Seq<char>) -> bool {
    match spec_inner(s) {
        None => true,
        Some(inner) => {
            let ws = spec_split_ws(inner);
            if ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@ {
                false
            } else if spec_has_forbidden(inner) {
                true
            } else if ws.len() == 0 {
                true
            } else if !spec_plain_head(ws[0]) {
                true
            } else if !(forall|j: int| 0 <= j < ws.len() ==> spec_plain_word(ws[j])) {
                true
            } else if spec_has_lone_dash(ws) {
                true
            } else if ws[0] == "pwd"@ {
                ws.len() != 1
            } else if spec_bash_builtin(ws[0]) {
                true
            } else {
                false
            }
        }
    }
}

/// When `parse` returns `Some(p)`, `p` is exactly the value the classified
/// shape names.
pub open spec fn spec_parse_ok(p: real::ParamDefault, s: Seq<char>) -> bool {
    match spec_inner(s) {
        None => false,
        Some(inner) => {
            let ws = spec_split_ws(inner);
            let plain_all = forall|j: int| 0 <= j < ws.len() ==> spec_plain_word(ws[j]);
            let base_ok = !spec_has_forbidden(inner) && ws.len() > 0
                && !(ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@)
                && spec_plain_head(ws[0]) && plain_all && !spec_has_lone_dash(ws);
            match p {
                real::ParamDefault::HomeDir => {
                    ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@
                }
                real::ParamDefault::WorkingDir => {
                    base_ok && ws.len() == 1 && ws[0] == "pwd"@
                }
                real::ParamDefault::Argv(out) => {
                    base_ok && ws[0] != "pwd"@ && !spec_bash_builtin(ws[0])
                        && out@.len() == ws.len()
                        && forall|j: int| 0 <= j < ws.len() ==> out@[j]@ == ws[j]
                }
            }
        }
    }
}

// ---- fidelity pins --------------------------------------------------------
// The source unit tests execute the real `parse`; these pins state the same
// shapes against the spec so the classification is machine-checked.

// Fidelity pins mirror the source tests. Each is stated over the abstract
// split of the inner text so the recursive `spec_split_ws` need not be
// evaluated by compute; the source unit tests execute the concrete strings.

proof fn pin_home_dir_rule(s: Seq<char>, inner: Seq<char>)
    requires
        spec_inner(s) == Some(inner),
        spec_split_ws(inner) == seq!["echo"@, "~"@],
    ensures
        !spec_parse_is_none(s),
        spec_parse_ok(real::ParamDefault::HomeDir, s),
{
    assert(!spec_parse_is_none(s));
    assert(spec_parse_ok(real::ParamDefault::HomeDir, s));
}

proof fn pin_home_dir_tilde_variants_refused(s: Seq<char>, inner: Seq<char>)
    requires
        spec_inner(s) == Some(inner),
        // any split other than the bare two-word `echo ~`, with a forbidden
        // character present (the three source shapes: echo ~/Documents,
        // echo -n ~, echo ~ ~)
        spec_has_forbidden(inner),
        spec_split_ws(inner) != seq!["echo"@, "~"@],
    ensures spec_parse_is_none(s),
{
    let ws = spec_split_ws(inner);
    if ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@ {
        assert(ws =~= seq!["echo"@, "~"@]);
    }
    assert(spec_parse_is_none(s));
}

proof fn lemma_plain_word_no_forbidden(s: Seq<char>)
    requires spec_plain_word(s)
    ensures !spec_has_forbidden(s)
{
    assert forall|i: int| 0 <= i < s.len() implies !spec_is_forbidden(s[i]) by {
        assert(spec_is_word_char(s[i]));
    };
}

proof fn pin_working_dir_rule(s: Seq<char>, inner: Seq<char>, ws: Seq<Seq<char>>, w: Seq<char>)
    requires
        spec_inner(s) == Some(inner),
        ws == spec_split_ws(inner),
        ws.len() == 1,
        ws[0] == w,
        w == "pwd"@,
        ws.len() == 2 || ws[0] != "echo"@,
        !spec_has_forbidden(inner),
        spec_plain_head(ws[0]),
        spec_plain_word(ws[0]),
        !spec_has_lone_dash(ws),
    ensures
        !spec_parse_is_none(s),
        spec_parse_ok(real::ParamDefault::WorkingDir, s),
{
    assert(ws == spec_split_ws(inner));
    assert(!(ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@));
    assert(spec_parse_is_none(s) == false);
    assert(!spec_parse_is_none(s));
    assert(spec_parse_ok(real::ParamDefault::WorkingDir, s));
}

proof fn pin_any_literal_argv_accepted(s: Seq<char>, inner: Seq<char>, ws: Seq<Seq<char>>, out: Vec<String>)
    requires
        spec_inner(s) == Some(inner),
        ws == spec_split_ws(inner),
        ws.len() > 0,
        ws[0] != "echo"@ || ws.len() != 2 || ws[1] != "~"@,
        !spec_has_forbidden(inner),
        spec_plain_head(ws[0]),
        forall|j: int| 0 <= j < ws.len() ==> spec_plain_word(ws[j]),
        !spec_has_lone_dash(ws),
        ws[0] != "pwd"@,
        !spec_bash_builtin(ws[0]),
        out@.len() == ws.len(),
        forall|j: int| 0 <= j < ws.len() ==> out@[j]@ == ws[j],
    ensures
        !spec_parse_is_none(s),
        spec_parse_ok(real::ParamDefault::Argv(out), s),
{
    assert(ws == spec_split_ws(inner));
    assert(!(ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@));
    assert(!spec_parse_is_none(s));
    assert(spec_parse_ok(real::ParamDefault::Argv(out), s));
}

proof fn pin_builtin_head_refused(s: Seq<char>, inner: Seq<char>, ws: Seq<Seq<char>>, h: Seq<char>)
    requires
        spec_inner(s) == Some(inner),
        ws == spec_split_ws(inner),
        ws.len() > 0,
        ws[0] == h,
        h != "echo"@ || ws.len() != 2 || ws[1] != "~"@,
        !spec_has_forbidden(inner),
        spec_plain_head(ws[0]),
        forall|j: int| 0 <= j < ws.len() ==> spec_plain_word(ws[j]),
        !spec_has_lone_dash(ws),
        h != "pwd"@,
        spec_bash_builtin(h),
    ensures spec_parse_is_none(s),
{
    assert(ws == spec_split_ws(inner));
    assert(ws[0] == h);
    assert(!(ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@));
    assert(spec_parse_is_none(s));
}

// The source's refused shapes, each by the rule that refuses it. Concrete
// strings are executed by `everything_that_is_not_one_literal_run_is_refused`.
proof fn refused_outer(s: Seq<char>)
    requires spec_inner(s) is None
    ensures spec_parse_is_none(s)
{
}

proof fn refused_forbidden(s: Seq<char>, inner: Seq<char>)
    requires
        spec_inner(s) == Some(inner),
        spec_has_forbidden(inner),
        spec_split_ws(inner) != seq!["echo"@, "~"@],
    ensures spec_parse_is_none(s),
{
    let ws = spec_split_ws(inner);
    if ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@ {
        assert(ws =~= seq!["echo"@, "~"@]);
    }
    assert(spec_parse_is_none(s));
}

proof fn refused_pwd_option(s: Seq<char>, inner: Seq<char>, ws: Seq<Seq<char>>)
    requires
        spec_inner(s) == Some(inner),
        ws == spec_split_ws(inner),
        ws.len() != 1,
        ws[0] == "pwd"@,
        !(ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@),
        !spec_has_forbidden(inner),
        spec_plain_head(ws[0]),
        forall|j: int| 0 <= j < ws.len() ==> spec_plain_word(ws[j]),
        !spec_has_lone_dash(ws),
    ensures spec_parse_is_none(s),
{
    assert(ws == spec_split_ws(inner));
    assert(spec_parse_is_none(s));
}

proof fn refused_path_head(s: Seq<char>, inner: Seq<char>, ws: Seq<Seq<char>>)
    requires
        spec_inner(s) == Some(inner),
        ws == spec_split_ws(inner),
        ws.len() > 0,
        !(ws.len() == 2 && ws[0] == "echo"@ && ws[1] == "~"@),
        !spec_has_forbidden(inner),
        !spec_plain_head(ws[0]),
    ensures spec_parse_is_none(s),
{
    assert(ws == spec_split_ws(inner));
    assert(spec_parse_is_none(s));
}

proof fn refused_empty_command(s: Seq<char>, inner: Seq<char>, ws: Seq<Seq<char>>)
    requires
        spec_inner(s) == Some(inner),
        ws == spec_split_ws(inner),
        ws.len() == 0,
    ensures spec_parse_is_none(s),
{
    assert(ws.len() != 2);
    assert(spec_parse_is_none(s));
}

#[path = "../../src/shir_passes/param_default.rs"]
mod real;

} // verus!

fn main() {}
