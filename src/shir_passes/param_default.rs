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

/// The value a literal default stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    let words: Vec<&str> = inner.split_whitespace().collect();
    // `$(echo ~)` is the tilde rule behind a builtin, not a program run.
    if words.as_slice() == ["echo", "~"] {
        return Some(ParamDefault::HomeDir);
    }
    if inner.contains([
        '$', '`', '"', '\'', '{', '}', '\\', '*', '?', '[', ']', '(', ')', ';', '|', '<', '>', '&',
        '~', '#', '!', '\n', '\t',
    ]) {
        return None;
    }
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
