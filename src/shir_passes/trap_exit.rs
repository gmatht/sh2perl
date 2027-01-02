//! W7 — a literal EXIT-trap body (`echo "…"; rm -f /tmp/…_*`) is native code.
//!
//! `trap 'body' EXIT` arrives in the IR as `exec("trap", [Str(body), Str("EXIT")])`
//! with the handler still shell TEXT. The python renderer replayed it via
//! `atexit.register(lambda: sys.stdout.write(__sh_bash(body, …).stdout.decode()))`
//! — a `bash -c` fork for a cleanup message and an `rm -f`.
//!
//! This pass decides whether the handler text is the narrow literal shape the
//! renderer can spell without a shell. Anything else keeps the shell path:
//!
//! - commands separated by `;` or newline, with balanced quotes;
//! - `echo` with literal words only, no option-like first word (`-n`/`-e`
//!   change output) and no unquoted glob;
//! - `rm` with literal operands, only `-r`/`-R`/`-f` flags, and pathname
//!   expansion only for unquoted `*`/`?`/`[` (a quoted one is a literal path);
//! - any expansion (`$`, backtick, backslash), pipeline, redirection, subshell,
//!   brace, tilde, comment, unknown command or malformed quote refuses the
//!   whole handler, so the renderer falls back to the exact shell path.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

/// A literal path word in an `rm` operand.
#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrapPath {
    pub text: String,
    /// Unquoted glob metacharacters (`*`, `?`, `[`) — pathname-expanded at exit.
    pub glob: bool,
}

/// One command in a literal EXIT handler.
#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq, Eq))]
pub enum TrapStep {
    /// `echo` with the words already joined: one line of output plus `\n`.
    Echo(String),
    /// `rm` with its parsed flags and literal/glob operands.
    Rm {
        recursive: bool,
        force: bool,
        paths: Vec<TrapPath>,
    },
}

#[cfg(verus_only)]
pub struct Word {
    pub text: String,
    pub glob: bool,
}

#[cfg(not(verus_only))]
struct Word {
    text: String,
    glob: bool,
}

/// Split a handler into top-level commands on `;` / newline outside quotes.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_strings_match(r, crate::spec_split_commands(body@)),
))]
fn split_commands(body: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in body.chars() {
        match quote {
            Some(q) => {
                cur.push(c);
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    cur.push(c);
                }
                ';' | '\n' => parts.push(std::mem::take(&mut cur)),
                _ => cur.push(c),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    parts.push(cur);
    Some(parts)
}

/// Tokenize one command into literal words. Quotes are removed; any shell
/// metacharacter that would expand, redirect, pipe or escape refuses.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_words_match(r, crate::spec_split_words(cmd@)),
))]
fn split_words(cmd: &str) -> Option<Vec<Word>> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut text = String::new();
        let mut glob = false;
        while i < chars.len() && !chars[i].is_whitespace() {
            let c = chars[i];
            if c == '\'' {
                i += 1;
                let mut closed = false;
                while i < chars.len() {
                    let d = chars[i];
                    if d == '\'' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    if d.is_control() {
                        return None;
                    }
                    text.push(d);
                    i += 1;
                }
                if !closed {
                    return None;
                }
            } else if c == '"' {
                i += 1;
                let mut closed = false;
                while i < chars.len() {
                    let d = chars[i];
                    if d == '"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    if matches!(d, '$' | '`' | '\\') || d.is_control() {
                        return None;
                    }
                    text.push(d);
                    i += 1;
                }
                if !closed {
                    return None;
                }
            } else {
                if matches!(
                    c,
                    '$' | '`'
                        | '\\'
                        | '|'
                        | '&'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | ';'
                        | '#'
                        | '~'
                ) || c.is_control()
                {
                    return None;
                }
                if matches!(c, '*' | '?' | '[') {
                    glob = true;
                }
                text.push(c);
                i += 1;
            }
        }
        out.push(Word { text, glob });
    }
    Some(out)
}

/// Parse a literal EXIT handler. `None` means "keep the shell path".
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_steps_match(r, crate::spec_parse_handler(body@)),
))]
pub fn parse_exit_handler(body: &str) -> Option<Vec<TrapStep>> {
    let parts = split_commands(body)?;
    let mut steps = Vec::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let words = split_words(part)?;
        if words.is_empty() {
            continue;
        }
        match words[0].text.as_str() {
            "echo" => {
                if words[1..]
                    .iter()
                    .any(|w| w.text.starts_with('-') || w.glob)
                {
                    return None;
                }
                let text = words[1..]
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                steps.push(TrapStep::Echo(text));
            }
            "rm" => {
                let mut recursive = false;
                let mut force = false;
                let mut paths = Vec::new();
                let mut opts = true;
                for w in &words[1..] {
                    if opts && w.text == "--" {
                        opts = false;
                        continue;
                    }
                    if opts && w.text.len() > 1 && w.text.starts_with('-') {
                        for ch in w.text[1..].chars() {
                            match ch {
                                'r' | 'R' => recursive = true,
                                'f' => force = true,
                                _ => return None,
                            }
                        }
                        continue;
                    }
                    opts = false;
                    if w.text.is_empty() || (w.text.len() > 1 && w.text.starts_with('-')) {
                        return None;
                    }
                    paths.push(TrapPath {
                        text: w.text.clone(),
                        glob: w.glob,
                    });
                }
                if paths.is_empty() {
                    return None;
                }
                steps.push(TrapStep::Rm {
                    recursive,
                    force,
                    paths,
                });
            }
            _ => return None,
        }
    }
    if steps.is_empty() {
        return None;
    }
    Some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean_path(text: &str, glob: bool) -> TrapPath {
        TrapPath {
            text: text.to_string(),
            glob,
        }
    }

    #[test]
    fn the_corpus_exit_cleanup_is_echo_and_rm_with_a_glob() {
        let body = "echo \"Cleaning up...\"; rm -f /tmp/064_23_temp_*";
        assert_eq!(
            parse_exit_handler(body),
            Some(vec![
                TrapStep::Echo("Cleaning up...".into()),
                TrapStep::Rm {
                    recursive: false,
                    force: true,
                    paths: vec![clean_path("/tmp/064_23_temp_*", true)],
                },
            ])
        );
    }

    #[test]
    fn quoted_glob_is_a_literal_path_and_flags_parse() {
        let body = "rm -rf \"/tmp/lit_*\" /tmp/real_?";
        assert_eq!(
            parse_exit_handler(body),
            Some(vec![TrapStep::Rm {
                recursive: true,
                force: true,
                paths: vec![clean_path("/tmp/lit_*", false), clean_path("/tmp/real_?", true)],
            }])
        );
        assert_eq!(
            parse_exit_handler("echo one two \"three; four\""),
            Some(vec![TrapStep::Echo("one two three; four".into())])
        );
        assert_eq!(
            parse_exit_handler("echo"),
            Some(vec![TrapStep::Echo(String::new())])
        );
    }

    #[test]
    fn anything_that_needs_a_shell_is_refused() {
        for body in [
            "echo \"$HOME\"; rm -f /tmp/x",
            "echo \"`date`\"",
            "echo hi; exit 1",
            "echo hi | cat",
            "echo hi > /tmp/out",
            "echo hi && rm -f /tmp/x",
            "echo $(date)",
            "echo \"unterminated",
            "echo -n hi",
            "echo *",
            "rm -f /tmp/{a,b}",
            "rm -f ~/x",
            "rm -v /tmp/x",
            "rm -f",
            "rm -f /tmp/x -r",
            "rm -f \"\"",
            "  ",
            "command echo hi",
            "# comment",
            "echo a\\ b",
        ] {
            assert_eq!(parse_exit_handler(body), None, "must keep shell path: {body:?}");
        }
    }
}
