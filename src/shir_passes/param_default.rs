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
//! - `pwd` is the only builtin accepted, and only bare (`pwd -P` is the
//!   physical path, a different answer).

/// The value a literal default stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamDefault {
    /// `$(pwd)` — bash's LOGICAL directory, i.e. `$PWD` when it is set.
    WorkingDir,
    /// `$(name args…)` — a literal argv, run as a capture.
    Argv(Vec<String>),
}

/// Is `w` a plain word this verdict may hand to `subprocess` as one argv?
fn plain_word(w: &str) -> bool {
    !w.is_empty()
        && w.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '+' | '=' | ':' | '@' | '%' | ',' | '-')
        })
}

/// The head is a command NAME, not a path fragment or an option.
fn plain_head(w: &str) -> bool {
    w.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && plain_word(w)
}

/// Parse a default's shell text. `None` means "keep the shell".
pub fn parse(text: &str) -> Option<ParamDefault> {
    // the shIR may keep the source quotes around the default
    let t = text.trim().trim_matches('"').trim_matches('\'');
    let inner = t.strip_prefix("$(")?.strip_suffix(')')?;
    if inner.contains([
        '$', '`', '"', '\'', '{', '}', '\\', '*', '?', '[', ']', '(', ')', ';', '|', '<', '>', '&',
        '~', '#', '!', '\n', '\t',
    ]) {
        return None;
    }
    let words: Vec<&str> = inner.split_whitespace().collect();
    let head = *words.first()?;
    if !plain_head(head) {
        return None;
    }
    if !words.iter().all(|w| plain_word(w)) {
        return None;
    }
    // an OPTION belongs to the head only; a first word starting with `-`
    // was already refused by `plain_head`.
    if words[1..]
        .iter()
        .any(|w| w.starts_with('-') && w.len() == 1)
    {
        return None;
    }
    if head == "pwd" {
        return if words.len() == 1 {
            Some(ParamDefault::WorkingDir)
        } else {
            None
        };
    }
    if crate::transforms::type_query::is_bash_builtin(head) {
        return None;
    }
    Some(ParamDefault::Argv(words.into_iter().map(str::to_string).collect()))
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
    fn everything_that_is_not_one_literal_run_is_refused() {
        // a builtin is not a program (echo ~ is bash's tilde rule)
        assert_eq!(parse("$(echo ~)"), None);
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
