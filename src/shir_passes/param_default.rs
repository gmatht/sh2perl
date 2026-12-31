//! M6d — `${VAR:-$(cmd)}` whose default is ONE literal command substitution.
//!
//! The parser keeps a parameter default as shell TEXT: `${PWD:-$(pwd)}`
//! arrives as `param(":-", "PWD", "$(pwd)")`, and the python renderer used to
//! replay it as `bash -c "echo $(pwd)"` (the `echo` restores the trailing
//! newline the substitution strips). That is a fork for a value.
//!
//! A default is the one place where a capture's STATUS is never observable:
//! bash sets `$?` from the enclosing WORD's command, so the substitution
//! inside `${…:-…}` cannot be read afterwards. That is why `pwd` may lower to
//! the logical `$PWD` here even though a bare `$(pwd)` capture may not (the
//! reverted 000__03/000__04e lift: `sh2_redirect` gates its `||` on a status
//! the substitution used to store).
//!
//! Deliberately conservative — the text is parsed, so every form that is not
//! one plain argv keeps the shell:
//!
//! - exactly one `$( … )` and nothing around it (no `$(a)$(b)`, no `x$(a)`);
//! - no `$`, backtick, quote, brace, backslash, glob or other shell
//!   metacharacter inside (those mean the text is doing more than one word);
//! - words from `[A-Za-z0-9_./+=:@%,-]`, with options only after the head;
//! - a builtin head is refused (`/bin/echo`/`/bin/true` are handled by
//!   `run_spec_branch`, not here: a *default* must not fork twice);
//! - `pwd` is accepted only bare (and maps to the logical `$PWD`); `echo ~`
//!   is accepted only in that exact two-word shape and maps to bash's tilde
//!   rule (`$HOME` when set, even empty; else the passwd home directory).

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

/// The value a literal default stands for.
#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq, Eq))]
pub enum ParamDefault {
    /// `$(pwd)` — bash's LOGICAL directory, i.e. `$PWD` when it is set.
    WorkingDir,
    /// `$(name args…)` — a literal argv, run as a capture.
    Argv(Vec<String>),
    /// `$(echo ~)` — bash's tilde rule: `$HOME` when set (even empty), else
    /// the passwd home directory. `echo` strips nothing but the newline the
    /// substitution removes anyway.
    HomeDir,
}

/// Trim spaces and the source quotes an IR default may carry (std `str::trim`
/// and `trim_matches`). Kept as one trusted helper so the proof can name the
/// std behaviour once (`spec_norm`).
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r@ == crate::spec_norm(text@),
))]
fn norm_text(text: &str) -> &str {
    text.trim().trim_matches('"').trim_matches('\'')
}

/// Strip one outer `$( … )` pair (std `strip_prefix` / `strip_suffix`).
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r is Some <==> crate::spec_cmdsub_inner(t@) is Some,
        r is Some ==> r->Some_0@ == crate::spec_cmdsub_inner(t@)->Some_0,
))]
fn cmdsub_inner(t: &str) -> Option<&str> {
    Some(t.strip_prefix("$(")?.strip_suffix(')')?)
}

/// Split on whitespace runs (std `split_whitespace`). Trusted (`external_body`),
/// its contract is the whitespace-split spec `spec_split_ws`.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r@.len() == crate::spec_split_ws(inner@).len(),
        forall|j: int| 0 <= j < r@.len() ==> r@[j]@ == crate::spec_split_ws(inner@)[j],
))]
fn split_ws(inner: &str) -> Vec<&str> {
    inner.split_whitespace().collect()
}

/// The shell-active characters that make a default more than one literal run.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_forbidden(c),
))]
fn is_forbidden(c: char) -> bool {
    matches!(
        c,
        '$' | '`' | '"' | '\'' | '{' | '}' | '\\' | '*' | '?' | '[' | ']' | '(' | ')' | ';' | '|'
            | '<' | '>' | '&' | '~' | '#' | '!' | '\n' | '\t'
    )
}

/// Does `s` contain any shell-active character? (loop over the chars)
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_has_forbidden(s@),
))]
fn has_forbidden(s: &str) -> bool {
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= cs@.len(),
        cs@ == s@,
        forall|j: int| 0 <= j < i ==> !crate::spec_is_forbidden(cs@[j]),
        decreases cs@.len() - i,
    ))]
    while i < cs.len() {
        if is_forbidden(cs[i]) {
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_is_forbidden(cs@[i as int]));
                assert(crate::spec_has_forbidden(s@));
            }
            return true;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == cs@.len());
        assert forall|j: int| 0 <= j < s@.len()
            implies !crate::spec_is_forbidden(s@[j]) by {
            assert(0 <= j < cs@.len());
        };
        assert(!crate::spec_has_forbidden(s@));
    }
    false
}

/// Is `c` one of the characters a plain argv word may contain?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_word_char(c),
))]
fn is_word_char(c: char) -> bool {
    (c >= 'a' && c <= 'z')
        || (c >= 'A' && c <= 'Z')
        || (c >= '0' && c <= '9')
        || matches!(c, '_' | '.' | '/' | '+' | '=' | ':' | '@' | '%' | ',' | '-')
}

/// Is `w` a plain word this verdict may hand to `subprocess` as one argv?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_plain_word(w@),
))]
fn plain_word(w: &str) -> bool {
    let cs: Vec<char> = w.chars().collect();
    if cs.len() == 0 {
        #[cfg(verus_only)]
        proof! { assert(!crate::spec_plain_word(w@)); }
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= cs@.len(),
        cs@ == w@,
        forall|j: int| 0 <= j < i ==> crate::spec_is_word_char(cs@[j]),
        decreases cs@.len() - i,
    ))]
    while i < cs.len() {
        if !is_word_char(cs[i]) {
            #[cfg(verus_only)]
            proof! {
                assert(!crate::spec_is_word_char(cs@[i as int]));
                assert(!crate::spec_plain_word(w@));
            }
            return false;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == cs@.len());
        assert forall|j: int| 0 <= j < w@.len()
            implies crate::spec_is_word_char(w@[j]) by {
            assert(0 <= j < cs@.len());
        };
        assert(crate::spec_plain_word(w@));
    }
    true
}

/// The head is a command NAME, not a path fragment or an option.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_plain_head(w@),
))]
fn plain_head(w: &str) -> bool {
    let cs: Vec<char> = w.chars().collect();
    if cs.len() == 0 {
        #[cfg(verus_only)]
        proof! { assert(!crate::spec_plain_head(w@)); }
        return false;
    }
    let c = cs[0];
    let start_ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_';
    if !start_ok {
        #[cfg(verus_only)]
        proof! {
            assert(cs@ == w@);
            assert(!(crate::spec_is_alpha(w@[0]) || w@[0] == '_'));
            assert(!crate::spec_plain_head(w@));
        }
        return false;
    }
    #[cfg(verus_only)]
    proof! {
        assert(cs@ == w@);
        assert(crate::spec_is_alpha(w@[0]) || w@[0] == '_');
    }
    plain_word(w)
}

/// `words[1..]` contains a lone `-` (an option belongs to the head only).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_has_lone_dash_ref(words@),
))]
fn has_lone_dash(words: &[&str]) -> bool {
    if words.len() <= 1 {
        #[cfg(verus_only)]
        proof! {
            assert forall|j: int| 1 <= j < words@.len()
                implies words@[j]@ != "-"@ by {
            };
            assert(!crate::spec_has_lone_dash_ref(words@));
        }
        return false;
    }
    let mut i = 1;
    #[cfg_attr(verus_only, verus_spec(invariant
        1 <= i <= words@.len(),
        forall|j: int| 1 <= j < i ==> words@[j]@ != "-"@,
        decreases words@.len() - i,
    ))]
    while i < words.len() {
        if words[i] == "-" {
            #[cfg(verus_only)]
            proof! {
                assert(words@[i as int]@ == "-"@);
                assert(crate::spec_has_lone_dash_ref(words@));
            }
            return true;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert forall|j: int| 1 <= j < words@.len()
            implies words@[j]@ != "-"@ by {
            assert(1 <= j < i);
        };
        assert(!crate::spec_has_lone_dash_ref(words@));
    }
    false
}

/// Copy the accepted word list into owned argv strings.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r@.len() == words@.len(),
        forall|j: int| 0 <= j < words@.len() ==> r@[j]@ == words@[j]@,
))]
fn to_strings(words: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= words@.len(),
        out@.len() == i,
        forall|j: int| 0 <= j < i ==> out@[j]@ == words@[j]@,
        decreases words@.len() - i,
    ))]
    while i < words.len() {
        out.push(words[i].to_string());
        i += 1;
    }
    out
}

/// Parse a default's shell text. `None` means "keep the shell".
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        (r is None) <==> crate::spec_parse_is_none(text@),
        (r is Some) <==> !crate::spec_parse_is_none(text@),
        r is Some ==> crate::spec_parse_ok(r->Some_0, text@),
))]
pub fn parse(text: &str) -> Option<ParamDefault> {
    // the shIR may keep the source quotes around the default
    let t = norm_text(text);
    let inner = cmdsub_inner(t)?;
    let words: Vec<&str> = split_ws(inner);
    #[cfg(verus_only)]
    proof! {
        assert(crate::spec_inner(text@) is Some);
        assert(crate::spec_inner(text@)->Some_0 == inner@);
        assert(words@.len() == crate::spec_split_ws(inner@).len());
        assert forall|j: int| 0 <= j < words@.len()
            implies words@[j]@ == crate::spec_split_ws(inner@)[j] by {
            assert(words@[j]@ == crate::spec_split_ws(inner@)[j]);
        };
    }
    // `$(echo ~)` is the tilde rule behind a builtin, not a program run.
    if words.len() == 2 && words[0] == "echo" && words[1] == "~" {
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_split_ws(inner@).len() == 2);
            assert(crate::spec_split_ws(inner@)[0] == "echo"@);
            assert(crate::spec_split_ws(inner@)[1] == "~"@);
            assert(!crate::spec_parse_is_none(text@));
            assert(crate::spec_parse_ok(ParamDefault::HomeDir, text@));
        }
        return Some(ParamDefault::HomeDir);
    }
    if has_forbidden(inner) {
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_has_forbidden(inner@));
            assert(crate::spec_parse_is_none(text@));
        }
        return None;
    }
    if words.len() == 0 {
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_split_ws(inner@).len() == 0);
            assert(crate::spec_parse_is_none(text@));
        }
        return None;
    }
    let head = words[0];
    if !plain_head(head) {
        #[cfg(verus_only)]
        proof! {
            assert(head@ == words@[0]@);
            assert(words@[0]@ == crate::spec_split_ws(inner@)[0]);
            assert(!crate::spec_plain_head(crate::spec_split_ws(inner@)[0]));
            assert(crate::spec_parse_is_none(text@));
        }
        return None;
    }
    #[cfg(verus_only)]
    proof! {
        assert(head@ == words@[0]@);
        assert(words@[0]@ == crate::spec_split_ws(inner@)[0]);
        assert(crate::spec_inner(text@) == Some(inner@));
        assert(!(crate::spec_split_ws(inner@).len() == 2
            && crate::spec_split_ws(inner@)[0] == "echo"@
            && crate::spec_split_ws(inner@)[1] == "~"@));
        assert(!crate::spec_has_forbidden(inner@));
        assert(crate::spec_split_ws(inner@).len() > 0);
        assert(crate::spec_plain_head(crate::spec_split_ws(inner@)[0]));
    }
    let mut wi = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= wi <= words@.len(),
        crate::spec_inner(text@) == Some(inner@),
        !(crate::spec_split_ws(inner@).len() == 2
            && crate::spec_split_ws(inner@)[0] == "echo"@
            && crate::spec_split_ws(inner@)[1] == "~"@),
        !crate::spec_has_forbidden(inner@),
        crate::spec_split_ws(inner@).len() > 0,
        crate::spec_plain_head(crate::spec_split_ws(inner@)[0]),
        words@.len() == crate::spec_split_ws(inner@).len(),
        forall|j: int| 0 <= j < words@.len()
            ==> words@[j]@ == crate::spec_split_ws(inner@)[j],
        forall|j: int| 0 <= j < wi ==> crate::spec_plain_word(words@[j]@),
        decreases words@.len() - wi,
    ))]
    while wi < words.len() {
        if !plain_word(words[wi]) {
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_inner(text@) is Some);
                assert(crate::spec_inner(text@)->Some_0 == inner@);
                assert(words@.len() == crate::spec_split_ws(inner@).len());
                assert(words@[wi as int]@ == crate::spec_split_ws(inner@)[wi as int]);
                assert(!crate::spec_plain_word(words@[wi as int]@));
                assert(!crate::spec_plain_word(crate::spec_split_ws(inner@)[wi as int]));
                assert(!(crate::spec_split_ws(inner@).len() == 2
                    && crate::spec_split_ws(inner@)[0] == "echo"@
                    && crate::spec_split_ws(inner@)[1] == "~"@));
                assert(!crate::spec_has_forbidden(inner@));
                assert(crate::spec_split_ws(inner@).len() != 0);
                assert(crate::spec_plain_head(crate::spec_split_ws(inner@)[0]));
                assert(!(forall|j: int| 0 <= j < crate::spec_split_ws(inner@).len()
                    ==> crate::spec_plain_word(crate::spec_split_ws(inner@)[j])));
                assert(crate::spec_parse_is_none(text@));
            }
            return None;
        }
        wi += 1;
    }
    // an OPTION belongs to the head only; a first word starting with `-`
    // was already refused by `plain_head`.
    if has_lone_dash(&words) {
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_has_lone_dash_ref(words@));
            let j: int = choose|j: int|
                1 <= j < words@.len() && words@[j]@ == "-"@;
            assert(1 <= j < crate::spec_split_ws(inner@).len());
            assert(words@[j]@ == crate::spec_split_ws(inner@)[j]);
            assert(crate::spec_split_ws(inner@)[j] == "-"@);
            assert(crate::spec_has_lone_dash(crate::spec_split_ws(inner@)));
            assert(crate::spec_parse_is_none(text@));
        }
        return None;
    }
    #[cfg(verus_only)]
    proof! {
        assert(crate::spec_has_lone_dash_ref(words@)
            == crate::spec_has_lone_dash(crate::spec_split_ws(inner@)));
    }
    if head == "pwd" {
        if words.len() == 1 {
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_split_ws(inner@).len() == 1);
                assert(crate::spec_split_ws(inner@)[0] == "pwd"@);
                assert(!crate::spec_parse_is_none(text@));
                assert(crate::spec_parse_ok(ParamDefault::WorkingDir, text@));
            }
            return Some(ParamDefault::WorkingDir);
        } else {
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_split_ws(inner@)[0] == "pwd"@);
                assert(crate::spec_split_ws(inner@).len() != 1);
                assert(crate::spec_parse_is_none(text@));
            }
            return None;
        }
    }
    if crate::transforms::type_query::is_bash_builtin(head) {
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_bash_builtin(crate::spec_split_ws(inner@)[0]));
            assert(crate::spec_parse_is_none(text@));
        }
        return None;
    }
    let out = to_strings(&words);
    #[cfg(verus_only)]
    proof! {
        assert(!crate::spec_parse_is_none(text@));
        assert(crate::spec_parse_ok(ParamDefault::Argv(out), text@));
    }
    Some(ParamDefault::Argv(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_pwd_is_the_logical_directory() {
        assert_eq!(parse("$(pwd)"), Some(ParamDefault::WorkingDir));
        assert_eq!(parse(" \"$(pwd)\" "), Some(ParamDefault::WorkingDir));
    }

    #[test]
    fn a_literal_argv_is_a_capture() {
        assert_eq!(
            parse("$(whoami)"),
            Some(ParamDefault::Argv(vec!["whoami".to_string()]))
        );
        assert_eq!(
            parse("$(cat /etc/hostname)"),
            Some(ParamDefault::Argv(vec![
                "cat".to_string(),
                "/etc/hostname".to_string()
            ]))
        );
        // options are part of the argv
        assert_eq!(
            parse("$(hostname -f)"),
            Some(ParamDefault::Argv(vec![
                "hostname".to_string(),
                "-f".to_string()
            ]))
        );
    }

    #[test]
    fn a_bare_echo_tilde_is_the_home_directory() {
        assert_eq!(parse("$(echo ~)"), Some(ParamDefault::HomeDir));
        assert_eq!(parse(" \"$(echo ~)\" "), Some(ParamDefault::HomeDir));
        assert_eq!(parse("$(echo  ~ )"), Some(ParamDefault::HomeDir));
        // only the bare tilde word: a prefixed path or an option is more shell
        assert_eq!(parse("$(echo ~/Documents)"), None);
        assert_eq!(parse("$(echo -n ~)"), None);
        assert_eq!(parse("$(echo ~ ~)"), None);
    }

    #[test]
    fn everything_that_is_not_one_literal_run_is_refused() {
        // a builtin is not a program
        assert_eq!(parse("$(echo hi)"), None);
        assert_eq!(parse("$(true)"), None);
        // pwd with an option answers a DIFFERENT question
        assert_eq!(parse("$(pwd -P)"), None);
        // more than one substitution, or text around it
        assert_eq!(parse("$(a)$(b)"), None);
        assert_eq!(parse("x$(whoami)"), None);
        assert_eq!(parse("$(whoami)!"), None);
        // quoting, globbing, expansion, redirection, sequences
        assert_eq!(parse("$(cat \"a b\")"), None);
        assert_eq!(parse("$(cat a*)"), None);
        assert_eq!(parse("$(cat $f)"), None);
        assert_eq!(parse("$(a; b)"), None);
        assert_eq!(parse("$(a | b)"), None);
        assert_eq!(parse("$(a > out)"), None);
        assert_eq!(parse("`pwd`"), None);
        assert_eq!(parse("$( )"), None);
        // a path is not a command name
        assert_eq!(parse("$(/bin/pwd)"), None);
    }
}
