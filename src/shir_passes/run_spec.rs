//! W7 — a static argv is a process run, not shell text (M6a).
//!
//! `cmd <<< value` is three facts: an argv, one stdin payload and (optionally)
//! one stdout file. The python renderer used to spell that whole statement as
//! shell text and hand it to `bash -c`, which is both unreadable and
//! unnecessary: the frontend already carries the argv words and the redirect
//! targets as IR. This module is the shared *decision* — does this statement
//! have the shape of a plain run? — so the renderer only has to print it
//! (`subprocess.run([...], input=...)` via `__sh_here`).
//!
//! Deliberately conservative, because a wrong acceptance changes behaviour:
//!
//! - exactly one `exec`/`builtin` call with a *literal* command word; the
//!   words after it may be values (`"$f"`, a glob splice): that is the same
//!   spelling the capture path already renders (`__sh_cap(["cat", f])`), so
//!   a `2>` or a `||` no longer has to be spelled as shell text to keep up
//!   with it. A word the SHELL would rewrite before exec (`~file`) still
//!   keeps the shell path, and so does a word the renderer cannot splice;
//! - the head must not be a bash builtin (`readarray`, `wait`, `unset` …):
//!   a builtin is not a program and `subprocess` cannot exec it. A builtin
//!   head that is a program (`echo`) is accepted only for LITERAL words, so
//!   `echo -n` can never be confused with a system echo; 
//! - stdin: at most one fd-0 `herestring` or `heredoc` (its payload is data,
//!   not an argv word — see [`heredoc_payload`] for what a heredoc body may
//!   contain), or at most one fd-0 `r` input FILE (its path may be dynamic —
//!   `wc -c < "$file"` — because the value is the redirection target);
//! - stdout: at most one fd-1 `w`/`a` file target;
//! - stderr: at most one fd-2 `w` file target (`2>err`), or `2>&1` — the
//!   merge is only representable for a CAPTURE, where fd 1 is the pipe;
//! - anything else (an append `2>>`, a dup other than `2>&1`, `;`/`&&`/`|`,
//!   a pipeline stage wrapper) is refused. The append/dup/compound classes
//!   are W7's later RunSpec-as-value work, not this cut.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{InterpPart, IrExpr, IrRedirect, IrStmt, StrStyle};
use crate::transforms::type_query::is_bash_builtin;

/// A statement that is a plain process run plus representable redirections.
#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq))]
#[cfg_attr(verus_only, derive(Clone))]
pub struct RunSpec {
    /// The command and its words. The HEAD is always a literal `Str` (the
    /// builtin check reads it); a word after it may be a value, which the
    /// renderer spells with the same expression path `__sh_cap` uses.
    pub argv: Vec<IrExpr>,
    /// `<<< value` — the value plus one trailing newline is the child's stdin.
    pub stdin: Option<StdinPayload>,
    /// `> file` / `>> file`.
    pub stdout: Option<StdoutTarget>,
    /// `2>&1` when fd 1 is still the caller's pipe: the child's diagnostics
    /// join the captured value. Only representable because the run is a
    /// CAPTURE — a statement's `2>&1` would send stderr to the real stdout.
    pub stderr: Option<StderrTarget>,
    /// Whether a stderr FILE target was opened in append mode (`2>>`).
    pub stderr_append: bool,
}

#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq))]
#[cfg_attr(verus_only, derive(Clone))]
pub enum StderrTarget {
    MergeStdout,
    /// `2> file` — the child's diagnostics go to this path. A capture can
    /// carry it (`__sh_cap_fd`); `2>>` is refused because the helper opens
    /// with `"w"` only, and a wrong truncate is worse than a shell re-entry.
    File(IrExpr),
}

#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq))]
#[cfg_attr(verus_only, derive(Clone))]
pub enum StdinPayload {
    HereString(IrExpr),
    /// `<<EOF` / `<<'EOF'` — the body (which already ends in `\n`) is the
    /// child's stdin. The expression is the body with its expansions spelled
    /// as reads, so an interpolating heredoc is data too, not shell text.
    Heredoc(IrExpr),
    /// `< file` — the child reads the file at this path as fd 0.
    File(IrExpr),
}

#[cfg_attr(not(verus_only), derive(Debug, Clone, PartialEq))]
#[cfg_attr(verus_only, derive(Clone))]
pub struct StdoutTarget {
    pub path: IrExpr,
    pub append: bool,
}

impl RunSpec {
    /// The command word: literal, because every rule about the head (`is a
    /// bash builtin`, `is a rewritten word`) is decided on its text.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures match r {
            Some(s) => crate::spec_head(self.argv@) == Some(s@),
            None => crate::spec_head(self.argv@) is None,
        },
    ))]
    pub fn head(&self) -> Option<&str> {
        match self.argv.first() {
            Some(IrExpr::Str(c, _)) => Some(c.as_str()),
            _ => None,
        }
    }

    /// The whole argv as literal strings, or `None` when any word is a value
    /// (or a word the shell still rewrites): only the builtin-head rule needs
    /// this, because bash's `echo` and a system `echo` differ for options.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures crate::spec_literal_words_match(self.argv@, r),
    ))]
    pub fn literal(&self) -> Option<Vec<String>> {
        literal_words(&self.argv)
    }

    /// Is this the shape a capture helper renders natively? The capture IS
    /// the value, so a stdout file has no place; an empty argv word is not a
    /// run; and a stderr merge needs the `__sh_cap` arm, which takes `__err`
    /// — the FILE-stdin spelling goes through `__sh_cap_file`, which has no
    /// stderr channel. Everything else keeps the shell text.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures r == crate::spec_is_capture(self.stdout, self.argv@, self.stderr, self.stdin),
    ))]
    pub fn is_capture(&self) -> bool {
        let mut has_empty = false;
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(invariant
            0 <= i <= self.argv@.len(),
            has_empty == crate::spec_argv_has_empty_prefix(self.argv@, i as int),
            decreases self.argv@.len() - i,
        ))]
        while i < self.argv.len() {
            if matches!(&self.argv[i], IrExpr::Str(s, _) if s.is_empty()) {
                has_empty = true;
            }
            i += 1;
        }
        proof! {
            assert(has_empty == crate::spec_argv_has_empty(self.argv@));
        };
        let stderr_file = matches!(self.stderr, Some(StderrTarget::File(_)));
        let payload = matches!(
            self.stdin,
            Some(StdinPayload::HereString(_)) | Some(StdinPayload::Heredoc(_))
        );
        self.stdout.is_none() && !has_empty && !(stderr_file && payload)
    }
}

/// Is this `Str` a word the shell itself would still rewrite? A glob is
/// spelled `\x01SH2GLOB\x01*.txt` (the arm that re-globs it is the CHILD
/// bash), and a leading `~` is tilde expansion; neither is an argv word, so
/// passing either to `subprocess` runs a literal `\x01SH2GLOB\x01…`/`~…`
/// path that no file has.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_has_glob_marker(s@),
))]
fn has_glob_marker(s: &str) -> bool {
    s.contains("\u{1}SH2GLOB\u{1}")
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_str_starts_tilde(s@),
))]
fn starts_tilde(s: &str) -> bool {
    s.starts_with('~')
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_str_starts_dash(s@),
))]
fn str_starts_dash(s: &str) -> bool {
    s.starts_with('-')
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_str_contains_bs(s@),
))]
fn str_contains_bs(s: &str) -> bool {
    s.contains('\\')
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_rewritten_word(s@),
))]
fn is_rewritten_word(s: &str) -> bool {
    has_glob_marker(s) || starts_tilde(s)
}

/// A `$` reference in a heredoc body: its name and the index just past it.
/// `i` is the first char after the `$`.
///
/// Only reads this pass can spell exactly: a plain name, a positional
/// (`$1` — ONE digit, like bash: `$12` is `${1}2`), and the specials the
/// renderer reads natively. `${name}` accepts the braced plain/positional
/// forms only; any operator (`${v:-d}`, `${#v}`, `${v/a/b}`), a command
/// substitution (`$( … )`), arithmetic (`$(( … ))`) or a backtick is refused
/// — that body would need a parser, so it keeps the shell.
#[cfg_attr(verus_only, verus_verify(external_body))]
fn heredoc_param(chars: &[char], i: usize) -> Option<(String, usize)> {
    let c = *chars.get(i)?;
    // `$( … )` is a command substitution and `$(( … ))` arithmetic: both
    // would need a parser, so the body keeps the shell.
    if c == '(' {
        return None;
    }
    if c == '{' {
        let start = i + 1;
        let mut end = start;
        while end < chars.len() && chars[end] != '}' {
            end += 1;
        }
        if end >= chars.len() {
            return None;
        }
        let name: String = chars[start..end].iter().collect();
        let plain = !name.is_empty()
            && ((name.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_') == Some(true)
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                || name.chars().all(|c| c.is_ascii_digit()));
        return if plain { Some((name, end + 1)) } else { None };
    }
    if c.is_ascii_digit() {
        return Some((c.to_string(), i + 1));
    }
    if c.is_ascii_alphabetic() || c == '_' {
        let mut end = i;
        while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
            end += 1;
        }
        return Some((chars[i..end].iter().collect(), end));
    }
    match c {
        '?' | '$' | '#' | '@' | '*' | '-' => Some((c.to_string(), i + 1)),
        // `$!` has no native read, so the body keeps the shell.
        '!' => None,
        // any other char after `$` is a literal `$` (bash's rule): the empty
        // name means "`$` is text" and nothing after it is consumed.
        _ => Some((String::new(), i)),
    }
}

/// A heredoc body as an expression, or `None` when it uses shell features
/// this pass cannot spell as a value.
///
/// bash expands a here-document like a double-quoted word without word
/// splitting, globbing or tilde expansion: `$name`/`${name}`, the positional
/// and special parameters, `\` before `$`/`` ` ``/`\`/newline, and command
/// substitution. This cut accepts the literal text and the parameter reads;
/// a substitution keeps the shell path (and so does any operator form), which
/// is the honest split: the payload is then not a value this pass can build.
///
/// The expansion target is spelled `getVar(name)` — the same read the rest of
/// the IR uses — so `$?`, `$1`, `$#` and a plain variable keep their native
/// readings instead of a second, divergent expansion table.
#[cfg_attr(verus_only, verus_verify(external_body))]
pub fn heredoc_payload(r: &IrRedirect) -> Option<IrExpr> {
    let body = match &r.target {
        IrExpr::Str(s, _) => s.as_str(),
        _ => return None,
    };
    if !r.interpolate {
        // `<<'EOF'`: verbatim, no expansion at all.
        return Some(IrExpr::Str(body.to_string(), StrStyle::SingleQuoted));
    }
    let chars: Vec<char> = body.chars().collect();
    let mut parts: Vec<InterpPart> = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                match chars.get(i + 1) {
                    // the escapes a heredoc actually processes
                    Some('$') | Some('`') | Some('\\') => {
                        lit.push(chars[i + 1]);
                        i += 2;
                    }
                    // `\` + newline is a line continuation
                    Some('\n') => i += 2,
                    // any other backslash is literal
                    _ => {
                        lit.push('\\');
                        i += 1;
                    }
                }
                continue;
            }
            // a backtick is a command substitution: that body needs a parser
            '`' => return None,
            '$' => {
                if i + 1 >= chars.len() {
                    lit.push('$');
                    i += 1;
                    continue;
                }
                let (name, end) = heredoc_param(&chars, i + 1)?;
                if name.is_empty() {
                    // `$` before a non-parameter char is just a `$`
                    lit.push('$');
                    i = end;
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(InterpPart::Lit(std::mem::take(&mut lit)));
                }
                parts.push(InterpPart::Expr(Box::new(IrExpr::Call {
                    func: "getVar".to_string(),
                    args: vec![IrExpr::Str(name, StrStyle::DoubleQuoted)],
                })));
                i = end;
                continue;
            }
            c => {
                lit.push(c);
                i += 1;
            }
        }
    }
    if !lit.is_empty() {
        parts.push(InterpPart::Lit(lit));
    }
    Some(match parts.as_slice() {
        [] => IrExpr::Str(String::new(), StrStyle::SingleQuoted),
        [InterpPart::Lit(s)] => IrExpr::Str(s.clone(), StrStyle::SingleQuoted),
        _ => IrExpr::Interpolate(parts),
    })
}

/// An argv whose every word is literal text: `None` as soon as one is a
/// value or a word the shell would still rewrite (a glob splice, `~file`).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_literal_words_match(argv@, r),
))]
fn literal_words(argv: &[IrExpr]) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= argv@.len(),
        out@.len() == i,
        forall|j: int| 0 <= j < i
            ==> crate::spec_word_is_plain(argv@[j])
                && out@[j]@ == crate::spec_word_text(argv@[j]),
        decreases argv@.len() - i,
    ))]
    while i < argv.len() {
        match &argv[i] {
            IrExpr::Str(s, _) if !is_rewritten_word(s) => {
                proof! {
                    assert(crate::spec_word_is_plain(argv@[i as int]));
                    assert(out@.len() == i as int);
                };
                out.push(s.clone());
            }
            _ => {
                proof! {
                    assert(argv@.len() > i as int);
                    assert(!crate::spec_word_is_plain(argv@[i as int]));
                    assert(exists|j: int| 0 <= j < argv@.len()
                        && !crate::spec_word_is_plain(argv@[j]));
                };
                return None;
            }
        }
        i += 1;
    }
    proof! {
        assert(i as int == argv@.len());
        assert(out@.len() == argv@.len());
        assert(forall|j: int| 0 <= j < argv@.len()
            ==> crate::spec_word_is_plain(argv@[j])
                && out@[j]@ == crate::spec_word_text(argv@[j]));
    };
    Some(out)
}

/// The spec for a destructured `IrStmt::Redirect` (this is the form the
/// renderer's herestring arm already has in hand).
pub fn run_spec_parts(inner: &[IrStmt], redirects: &[IrRedirect]) -> Option<RunSpec> {
    run_spec_parts_impl(inner, redirects, false)
}

/// The same verdict for one side of a `||` fallback. The only difference is
/// the head rule: `/bin/true`, `/bin/false` and `/bin/echo` exist as real
/// programs, and for a literal argv their output is the builtin's, so a
/// fallback may exec them where a plain statement must not (`__sh_exec` of
/// `echo` would skip the renderer's native echo folding, and `true` as a
/// statement is already free).
pub fn run_spec_branch(inner: &[IrStmt], redirects: &[IrRedirect]) -> Option<RunSpec> {
    run_spec_parts_impl(inner, redirects, true)
}

/// The spec for a CAPTURE body (`$(pwd)`), where a builtin that is also a real
/// program may stand in for the shell builtin. A capture reads the child's
/// stdout, so only a builtin whose program prints the same bytes qualifies —
/// the same [`execable_builtin`] list the `&&`/`||` branches use. Everything
/// else (a redirect other than the representable ones, a non-literal word, a
/// builtin with no program) stays refused.
pub fn run_spec_capture(inner: &[IrStmt]) -> Option<RunSpec> {
    run_spec_parts_impl(inner, &[], true)
}

/// A builtin head that is also a real program with identical literal-argv
/// output. `true`/`false` take no operands; `echo` is accepted only for words
/// that are not options and contain no backslash — `-e`/`-n` handling differs
/// between bash's builtin and a system `echo`, and that difference is exactly
/// why a builtin head is refused elsewhere.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_execable_builtin(crate::spec_views_strings(argv@)),
))]
pub fn execable_builtin(argv: &[String]) -> bool {
    if argv.len() == 0 {
        return false;
    }
    let head = argv[0].as_str();
    if head == "true" || head == "false" {
        proof! {
            assert(argv@.len() > 0);
            assert(argv@[0]@ == head@);
            crate::lemma_views_strings_index(argv@, 0);
            assert(crate::spec_views_strings(argv@)[0] == argv@[0]@);
            assert(crate::spec_views_strings(argv@)[0] == "true"@
                || crate::spec_views_strings(argv@)[0] == "false"@);
        };
        return argv.len() == 1;
    }
    if head == "pwd" {
        proof! {
            assert(argv@.len() > 0);
            assert(argv@[0]@ == head@);
            crate::lemma_views_strings_index(argv@, 0);
            assert(crate::spec_views_strings(argv@)[0] == argv@[0]@);
            assert(crate::spec_views_strings(argv@)[0] == "pwd"@);
        };
        return argv.len() == 1;
    }
    if head == "echo" {
        let mut i = 1;
        #[cfg_attr(verus_only, verus_spec(invariant
            1 <= i <= argv@.len(),
            argv@[0]@ == head@,
            head@ == "echo"@,
            forall|j: int| 1 <= j < i
                ==> !crate::spec_str_starts_dash(argv@[j]@)
                    && !crate::spec_str_contains_bs(argv@[j]@),
            decreases argv@.len() - i,
        ))]
        while i < argv.len() {
            let w = argv[i].as_str();
            if str_starts_dash(w) || str_contains_bs(w) {
                proof! {
                    assert(argv@.len() > i as int);
                    assert(w@ == argv@[i as int]@);
                    assert(argv@[0]@ == head@);
                    assert(crate::spec_str_starts_dash(argv@[i as int]@)
                        || crate::spec_str_contains_bs(argv@[i as int]@));
                    assert(exists|j: int| 1 <= j < argv@.len()
                        && (crate::spec_str_starts_dash(argv@[j]@)
                            || crate::spec_str_contains_bs(argv@[j]@)));
                    crate::lemma_views_strings_index(argv@, 0);
                    crate::lemma_views_strings_index(argv@, i as int);
                    assert(crate::spec_views_strings(argv@)[0] == "echo"@);
                    assert(exists|j: int| 1 <= j < crate::spec_views_strings(argv@).len()
                        && (crate::spec_str_starts_dash(crate::spec_views_strings(argv@)[j])
                            || crate::spec_str_contains_bs(crate::spec_views_strings(argv@)[j])));
                };
                return false;
            }
            i += 1;
        }
        proof! {
            assert(i as int == argv@.len());
            assert(forall|j: int| 1 <= j < argv@.len()
                ==> !crate::spec_str_starts_dash(argv@[j]@)
                    && !crate::spec_str_contains_bs(argv@[j]@));
            assert(argv@.len() > 0);
            assert(argv@[0]@ == head@);
            crate::lemma_views_strings_index(argv@, 0);
            assert(crate::spec_views_strings(argv@)[0] == "echo"@);
            assert forall|j: int| 1 <= j < crate::spec_views_strings(argv@).len() implies
                !crate::spec_str_starts_dash(crate::spec_views_strings(argv@)[j])
                    && !crate::spec_str_contains_bs(crate::spec_views_strings(argv@)[j]) by {
                assert(crate::spec_views_strings(argv@).len() == argv@.len());
                crate::lemma_views_strings_index(argv@, j);
                assert(crate::spec_views_strings(argv@)[j] == argv@[j]@);
            };
        };
        return true;
    }
    proof! {
        assert(argv@.len() > 0);
        assert(argv@[0]@ == head@);
        crate::lemma_views_strings_index(argv@, 0);
        assert(crate::spec_views_strings(argv@)[0] == argv@[0]@);
        assert(crate::spec_views_strings(argv@)[0] != "true"@);
        assert(crate::spec_views_strings(argv@)[0] != "false"@);
        assert(crate::spec_views_strings(argv@)[0] != "pwd"@);
        assert(crate::spec_views_strings(argv@)[0] != "echo"@);
    };
    false
}

/// `echo word…` where a system `echo` prints exactly what the builtin would,
/// as the raw argv (`["echo", "text"]`). Words must be literal and none may
/// be an option or hold a backslash (see [`execable_builtin`]); a non-literal
/// word is refused because bash would split/expand it.
pub fn execable_echo_argv(args: &[IrExpr]) -> Option<Vec<String>> {
    if args.len() == 0 {
        return None;
    }
    let head = match &args[0] {
        IrExpr::Str(c, _) => c.as_str(),
        _ => return None,
    };
    if head != "echo" {
        return None;
    }
    if args.len() < 2 {
        return None;
    }
    let words = match &args[1] {
        IrExpr::Array(items) => items,
        _ => return None,
    };
    let mut argv = vec!["echo".to_string()];
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= words@.len(),
        argv@.len() == i + 1,
        argv@[0]@ == "echo"@,
        forall|j: int| 0 <= j < i
            ==> crate::spec_word_is_plain(words@[j])
                && argv@[j + 1]@ == crate::spec_word_text(words@[j]),
        decreases words@.len() - i,
    ))]
    while i < words.len() {
        match &words[i] {
            IrExpr::Str(s, _) if !is_rewritten_word(s) => {
                proof! {
                    assert(crate::spec_word_is_plain(words@[i as int]));
                };
                argv.push(s.clone());
            }
            _ => {
                proof! {
                    assert(words@.len() > i as int);
                    assert(!crate::spec_word_is_plain(words@[i as int]));
                    assert(exists|j: int| 0 <= j < words@.len()
                        && !crate::spec_word_is_plain(words@[j]));
                };
                return None;
            }
        }
        i += 1;
    }
    proof! {
        assert(i as int == words@.len());
        assert(argv@.len() == words@.len() + 1);
    };
    if execable_builtin(&argv) {
        Some(argv)
    } else {
        None
    }
}

/// `execable`: accept a builtin head whose PROGRAM prints the same bytes for
/// this literal argv ([`execable_builtin`]) — a capture, a side of a `||`
/// (`/bin/true` and friends), or a statement whose redirect the native fold
/// cannot carry.
#[cfg_attr(verus_only, verus_verify(external_body))]
fn run_spec_parts_impl(
    inner: &[IrStmt],
    redirects: &[IrRedirect],
    execable: bool,
) -> Option<RunSpec> {
    // A redirect NESTED inside the shape (`( cmd <<< v )` arrives as
    // subshell(Arrow[Redirect{cmd}]), whose redirect belongs to the same
    // run): fold it into the list this call sees.
    if let [IrStmt::Redirect {
        inner: nested,
        redirects: more,
    }] = inner
    {
        let mut all: Vec<IrRedirect> = redirects.to_vec();
        all.extend(more.iter().cloned());
        return run_spec_parts_impl(nested, &all, execable);
    }
    // `( cmd ) <<< x`: a group/subshell around ONE simple command adds no
    // semantics to a run with no side effects of its own (bash forks, but a
    // single external command has nothing whose state the fork protects), so
    // unwrap it. A group with two statements is refused by the recursion.
    if let [IrStmt::Expr(IrExpr::Call { func, args })] = inner {
        if func == "subshell" || func == "group" {
            if let Some(IrExpr::Arrow(body)) = args.first() {
                return run_spec_parts_impl(body, redirects, execable);
            }
            return None;
        }
    }
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
        return None;
    };
    if func != "exec" && func != "builtin" {
        return None;
    }
    // The command word stays literal: `~cmd` and a glob word are still
    // rewritten by the shell before exec, and the builtin rule reads the text.
    let cmd = match args.first() {
        Some(IrExpr::Str(c, _)) if !is_rewritten_word(c) => c.clone(),
        _ => return None,
    };
    let words = match args.get(1) {
        Some(IrExpr::Array(items)) => items,
        _ => return None,
    };
    let mut argv: Vec<IrExpr> = Vec::with_capacity(words.len() + 1);
    argv.push(IrExpr::Str(cmd.clone(), StrStyle::SingleQuoted));
    for w in words {
        // A leading `~` is tilde expansion: `subprocess` would hand the child
        // the literal `~…` path, which no file has. Glob words are fine (the
        // renderer splices `*__sh_glob(…)`), and a value word is ONE word,
        // which is exactly what the capture path already assumes for `"$f"`.
        if matches!(w, IrExpr::Str(s, _) if s.starts_with('~')) {
            return None;
        }
        argv.push(w.clone());
    }
    if is_bash_builtin(&cmd) && !(execable && execable_builtin(&literal_words(&argv)?)) {
        return None;
    }
    let mut stdin = None;
    let mut stdout = None;
    let mut stderr = None;
    let mut stderr_append = false;
    for r in redirects {
        // bash's default descriptor depends on the operator: an input
        // redirect (`<`, `<<<`) targets fd 0, an output one fd 1. A caller
        // dialect that omits `fd` must not be read as stdout.
        let fd = if matches!(r.mode.as_str(), "r" | "herestring" | "heredoc") {
            r.fd.unwrap_or(0)
        } else {
            r.fd.unwrap_or(1)
        };
        match (fd, r.mode.as_str()) {
            (0, "herestring") if stdin.is_none() => {
                stdin = Some(StdinPayload::HereString(r.target.clone()));
            }
            // `<<-` (`heredoc-tabs`) is deliberately NOT here: the parser
            // already strips its leading tabs, but no program needs the seam
            // yet (its `<<-` bodies are `cat`, which folds), so the mode keeps
            // the shell path instead of carrying an unmeasured branch.
            (0, "heredoc") if stdin.is_none() => {
                stdin = Some(StdinPayload::Heredoc(heredoc_payload(r)?));
            }
            (0, "r") if stdin.is_none() => {
                // A redirect target is a path, not a word the shell splits
                // or globs. `&0` is a descriptor dup (`0<&0`), never a file;
                // a glob/tilde `Str` keeps the shell path (same refusal as
                // an argv word). A dynamic target (`$file`) is fine: its
                // rendered value is the path.
                if matches!(&r.target, IrExpr::Str(t, _) if t.starts_with('&') || is_rewritten_word(t)) {
                    return None;
                }
                stdin = Some(StdinPayload::File(r.target.clone()));
            }
            // `2> file` / `2>> file` — a real file target, order-independent
            // beside a separate `>out`. A dup OTHER than `&1` (`2>&3`) is not
            // a file. Append (`2>>`) is representable now: the capture helper
            // opens with "a" when stderr_append is set (M6c).
            (2, "w") | (2, "a") if stderr.is_none() && !matches!(&r.target, IrExpr::Str(t, _) if t.starts_with('&')) => {
                stderr = Some(StderrTarget::File(r.target.clone()));
                stderr_append = r.mode == "a";
            }
            (2, "w") if stderr.is_none() && matches!(&r.target, IrExpr::Str(t, _) if t == "&1") => {
                // `2>&1`: merge fd 2 into the CURRENT fd 1. Exact only while
                // fd 1 is the pipe the capture reads; a stdout redirect makes
                // the order matter (`cmd 2>&1 1>f` keeps stderr on the pipe,
                // `cmd 1>f 2>&1` sends it to the file), so any stdout target
                // refuses below.
                stderr = Some(StderrTarget::MergeStdout);
            }
            (1, "w") | (1, "a") if stdout.is_none() => {
                // `2>&1` / `>&3` is a DESCRIPTOR DUP spelled as a target
                // (`&2`); `open("&2", "w")` would create a file, so it is
                // not a file target at all.
                if matches!(&r.target, IrExpr::Str(t, _) if t.starts_with('&')) {
                    return None;
                }
                stdout = Some(StdoutTarget {
                    path: r.target.clone(),
                    append: r.mode == "a",
                });
            }
            _ => return None,
        }
    }
    if stderr.is_some() && stdout.is_some() {
        // `cmd 1>file 2>&1` and `cmd 2>&1 1>file` differ; neither is
        // `stdout=file, stderr=STDOUT`. Keep the shell for both.
        return None;
    }
    Some(RunSpec {
        argv,
        stdin,
        stdout,
        stderr,
        stderr_append,
    })
}

/// Which streams a discard-only redirect set sends to `/dev/null`.
///
/// A discard-only set contains only output redirections (`w`/`a`) to the
/// literal `/dev/null` on fd 1 and/or fd 2, plus `2>&1` when fd 1 has already
/// been discarded by an earlier entry (so stderr follows stdout to null).
/// Any other target, mode, descriptor, or ordering is refused: the caller
/// must keep the shell path instead of dropping a side effect.
#[cfg_attr(not(verus_only), derive(Debug, Clone, Copy, PartialEq, Eq))]
#[cfg_attr(verus_only, derive(Clone, Copy))]
pub struct DiscardRedirects {
    pub stdout: bool,
    pub stderr: bool,
}

#[cfg_attr(verus_only, verus_verify(external_body))]
pub fn discard_only(redirects: &[IrRedirect]) -> Option<DiscardRedirects> {
    if redirects.is_empty() {
        return None;
    }
    let mut stdout = false;
    let mut stderr = false;
    let mut seen_out = false;
    let mut seen_err = false;
    for r in redirects {
        let fd = r.fd.unwrap_or(1);
        if !matches!(r.mode.as_str(), "w" | "a") {
            return None;
        }
        let target = match &r.target {
            IrExpr::Str(t, _) => t.as_str(),
            _ => return None,
        };
        match (fd, target) {
            (1, "/dev/null") if !seen_out => {
                seen_out = true;
                stdout = true;
            }
            (2, "/dev/null") if !seen_err => {
                seen_err = true;
                stderr = true;
            }
            (2, "&1") if !seen_err && stdout => {
                seen_err = true;
                stderr = true;
            }
            _ => return None,
        }
    }
    Some(DiscardRedirects { stdout, stderr })
}

/// The spec for a whole statement list: a bare call, or one `Redirect` around
/// it. Anything with more than one statement (a `;`/`&&` compound) is refused.
pub fn run_spec(stmts: &[IrStmt]) -> Option<RunSpec> {
    match stmts {
        [IrStmt::Expr(IrExpr::Call { .. })] => run_spec_parts(stmts, &[]),
        [IrStmt::Redirect { inner, redirects }] => run_spec_parts(inner, redirects),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::StrStyle;

    fn s(x: &str) -> IrExpr {
        IrExpr::Str(x.to_string(), StrStyle::SingleQuoted)
    }
    fn call(words: &[&str]) -> IrExpr {
        IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                s(words[0]),
                IrExpr::Array(words[1..].iter().map(|w| s(w)).collect()),
            ],
        }
    }
    fn here(data: IrExpr) -> IrRedirect {
        IrRedirect {
            fd: Some(0),
            mode: "herestring".to_string(),
            target: data,
            interpolate: true,
        }
    }
    fn out(target: &str, mode: &str) -> IrRedirect {
        IrRedirect {
            fd: Some(1),
            mode: mode.to_string(),
            target: s(target),
            interpolate: true,
        }
    }

    #[test]
    fn herestring_into_an_external_is_a_run() {
        let inner = vec![IrStmt::Expr(call(&["tr", "a-z", "A-Z"]))];
        let got = run_spec(&[IrStmt::Redirect {
            inner,
            redirects: vec![here(IrExpr::Int(7))],
        }])
        .expect("a herestring into a literal argv is a spec");
        assert_eq!(got.literal().expect("literal"), ["tr", "a-z", "A-Z"]);
        assert_eq!(got.stdin, Some(StdinPayload::HereString(IrExpr::Int(7))));
        assert!(got.stdout.is_none());
    }

    #[test]
    fn stdout_target_carries_its_mode() {
        let inner = vec![IrStmt::Expr(call(&["grep", "-m", "1"]))];
        let got = run_spec(&[IrStmt::Redirect {
            inner,
            redirects: vec![here(s("x")), out("/dev/null", "w")],
        }])
        .expect("herestring + a stdout file");
        assert_eq!(
            got.stdout,
            Some(StdoutTarget {
                path: s("/dev/null"),
                append: false
            })
        );
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["cat"]))],
            redirects: vec![here(s("x")), out("log", "a")],
        }])
        .expect("append");
        assert_eq!(got.stdout.expect("target").append, true);
    }

    #[test]
    fn a_file_stdin_is_a_run_with_a_dynamic_path() {
        // `wc -c < "$file"`: one static argv, one input file whose path is
        // a variable — the shell text `'wc' '-c' 0<"$f"` is not needed.
        let dyn_path = IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![s("file")],
        };
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["wc", "-c"]))],
            redirects: vec![IrRedirect {
                fd: Some(0),
                mode: "r".to_string(),
                target: dyn_path.clone(),
                interpolate: true,
            }],
        }])
        .expect("one static command with a file stdin is a spec");
        assert_eq!(got.literal().expect("literal"), ["wc", "-c"]);
        assert_eq!(got.stdin, Some(StdinPayload::File(dyn_path.clone())));
        // A dialect that omits `fd` on an input redirect is still fd 0.
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["wc", "-c"]))],
            redirects: vec![IrRedirect {
                fd: None,
                mode: "r".to_string(),
                target: dyn_path.clone(),
                interpolate: true,
            }],
        }])
        .expect("an fd-less input redirect is fd 0");
        assert_eq!(got.stdin, Some(StdinPayload::File(dyn_path)));
        // `0<&0` is a dup and a glob is still rewritten by the shell
        for bad in [
            IrExpr::Str("&0".to_string(), StrStyle::SingleQuoted),
            IrExpr::Str(format!("{}*.txt", "\u{1}SH2GLOB\u{1}"), StrStyle::SingleQuoted),
        ] {
            assert!(run_spec(&[IrStmt::Redirect {
                inner: vec![IrStmt::Expr(call(&["wc", "-c"]))],
                redirects: vec![IrRedirect {
                    fd: Some(0),
                    mode: "r".to_string(),
                    target: bad,
                    interpolate: true,
                }],
            }])
            .is_none());
        }
    }

    #[test]
    fn a_stderr_file_target_is_a_spec() {
        // `$(stat -c%s f 2>/dev/null)`: the diagnostics go to a real file,
        // which is order-independent beside a separate stdout target.
        let mk = |fd: i32, mode: &str, target: &str| IrRedirect {
            fd: Some(fd),
            mode: mode.to_string(),
            target: s(target),
            interpolate: true,
        };
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["stat", "-c%s", "/nope"]))],
            redirects: vec![mk(2, "w", "/dev/null")],
        }])
        .expect("2> file");
        assert_eq!(
            got.stderr,
            Some(StderrTarget::File(s("/dev/null")))
        );
        // `2>&3` is a dup, not a file.
        assert!(run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["stat", "/nope"]))],
            redirects: vec![mk(2, "w", "&3")],
        }])
        .is_none());
        // `2>>` is now representable (M6c): the helper opens with "a".
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["stat", "/nope"]))],
            redirects: vec![mk(2, "a", "log")],
        }])
        .expect("2>> file");
        assert_eq!(got.stderr, Some(StderrTarget::File(s("log"))));
        assert!(got.stderr_append);
    }

    #[test]
    fn echo_with_literal_words_has_a_program_spelling() {
        let echoes = |words: &[&str]| vec![IrExpr::Array(words.iter().map(|w| s(w)).collect())];
        assert_eq!(
            execable_echo_argv(&[
                IrExpr::Str("echo".to_string(), StrStyle::SingleQuoted),
                IrExpr::Array(vec![s("text with pattern")]),
            ]),
            Some(vec!["echo".to_string(), "text with pattern".to_string()])
        );
        // an option or a backslash is where the builtin and a system echo
        // can differ; a non-literal word is a split/expansion the shell owns.
        let echo = |args: Vec<IrExpr>| {
            let mut v = vec![IrExpr::Str("echo".to_string(), StrStyle::SingleQuoted)];
            v.extend(args);
            v
        };
        assert!(execable_echo_argv(&echo(echoes(&["-n", "hi"]))).is_none());
        assert!(execable_echo_argv(&echo(echoes(&["a\\b"]))).is_none());
        assert!(execable_echo_argv(&echo(vec![IrExpr::Array(vec![IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![s("f")],
        }])]))
        .is_none());
        // a different builtin is not an echo
        assert!(execable_echo_argv(&[
            IrExpr::Str("true".to_string(), StrStyle::SingleQuoted),
            IrExpr::Array(vec![]),
        ])
        .is_none());
    }

    #[test]
    fn a_capture_may_exec_the_builtin_pwd() {
        // `$(pwd)` is one command with no words: a program, not shell text.
        let cmd = |words: &[&str]| vec![IrStmt::Expr(call(words))];
        let spec = run_spec_capture(&cmd(&["pwd"])).expect("pwd");
        assert_eq!(spec.literal().expect("literal"), vec!["pwd".to_string()]);
        assert!(spec.is_capture());
        // the option forms change the answer and stay refused, and a builtin
        // with no program is still not exec'd
        assert!(run_spec_capture(&cmd(&["pwd", "-P"])).is_none());
        assert!(run_spec_capture(&cmd(&["readarray", "x"])).is_none());
        assert!(run_spec_capture(&cmd(&["command"])).is_none());
        // a plain capture still refuses every builtin head
        assert!(run_spec(&cmd(&["pwd"])).is_none());
    }

    #[test]
    fn a_branch_may_exec_the_builtins_that_are_programs() {
        // `/bin/echo`, `/bin/true`, `/bin/false` exist and print the same
        // thing for a literal argv, so a `||` fallback may exec them …
        let argv = |words: &[&str]| vec![IrStmt::Expr(call(words))];
        assert_eq!(
            run_spec_branch(&argv(&["echo", "(empty)"]), &[])
                .expect("echo")
                .literal()
                .expect("literal"),
            ["echo", "(empty)"]
        );
        assert!(run_spec_branch(&argv(&["true"]), &[]).is_some());
        assert!(run_spec_branch(&argv(&["false"]), &[]).is_some());
        // … but a plain statement must not (the renderer folds echo itself).
        assert!(run_spec(&argv(&["echo", "hi"])).is_none());
        // an option or a backslash is where bash's builtin and a system
        // `echo` can differ, and every other builtin is not a program.
        assert!(run_spec_branch(&argv(&["echo", "-n", "hi"]), &[]).is_none());
        assert!(run_spec_branch(&argv(&["echo", "a\\b"]), &[]).is_none());
        assert!(run_spec_branch(&argv(&["readarray", "x"]), &[]).is_none());
        assert!(run_spec_branch(&argv(&["true", "x"]), &[]).is_none());
        assert!(run_spec_branch(&argv(&["pwd"]), &[]).is_some());
        assert!(run_spec_branch(&argv(&["pwd", "-P"]), &[]).is_none());
    }

    #[test]
    fn a_captured_2_to_1_merges_stderr() {
        // `$(dpkg-query ... 2>&1)`: stderr joins the captured stdout.
        let mk = |fd: i32, target: &str| IrRedirect {
            fd: Some(fd),
            mode: "w".to_string(),
            target: s(target),
            interpolate: true,
        };
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["dpkg-query", "-W"]))],
            redirects: vec![mk(2, "&1")],
        }])
        .expect("2>&1 into a capture");
        assert_eq!(got.stderr, Some(StderrTarget::MergeStdout));
        assert!(got.stdout.is_none());
        // A stdout file changes the meaning (order-dependent): refuse.
        assert!(run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["dpkg-query", "-W"]))],
            redirects: vec![mk(1, "out"), mk(2, "&1")],
        }])
        .is_none());
        assert!(run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["dpkg-query", "-W"]))],
            redirects: vec![mk(2, "&1"), mk(1, "out")],
        }])
        .is_none());
        // Only `&1`; `2>&3` is another descriptor.
        assert!(run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["dpkg-query", "-W"]))],
            redirects: vec![mk(2, "&3")],
        }])
        .is_none());
    }

    #[test]
    fn a_capture_refuses_a_stdout_file_and_a_file_stdin_with_stderr() {
        let mk = |fd: i32, mode: &str, target: &str| IrRedirect {
            fd: Some(fd),
            mode: mode.to_string(),
            target: s(target),
            interpolate: true,
        };
        let inner = || vec![IrStmt::Expr(call(&["tr", "a", "b"]))];
        let cap = |redirs: Vec<IrRedirect>| {
            run_spec(&[IrStmt::Redirect {
                inner: inner(),
                redirects: redirs,
            }])
            .expect("a run")
        };
        assert!(cap(vec![]).is_capture());
        // a herestring payload is data, not an input file
        assert!(cap(vec![here(s("x")), mk(2, "w", "&1")]).is_capture());
        // the capture is the value: a stdout file is not a capture
        assert!(!cap(vec![out("/dev/null", "w")]).is_capture());
        // M6c: `__sh_cap_file` now carries a stderr merge too.
        assert!(cap(vec![
            IrRedirect {
                fd: Some(0),
                mode: "r".to_string(),
                target: s("/etc/hosts"),
                interpolate: true,
            },
            mk(2, "w", "&1"),
        ])
        .is_capture());
    }

    #[test]
    fn discard_only_redirects_are_exactly_devnull_sinks() {
        let mk = |fd: i32, mode: &str, target: &str| IrRedirect {
            fd: Some(fd),
            mode: mode.to_string(),
            target: s(target),
            interpolate: true,
        };
        assert_eq!(
            discard_only(&[mk(2, "w", "/dev/null")]),
            Some(DiscardRedirects { stdout: false, stderr: true })
        );
        assert_eq!(
            discard_only(&[mk(1, "w", "/dev/null")]),
            Some(DiscardRedirects { stdout: true, stderr: false })
        );
        assert_eq!(
            discard_only(&[mk(1, "w", "/dev/null"), mk(2, "w", "&1")]),
            Some(DiscardRedirects { stdout: true, stderr: true })
        );
        assert_eq!(
            discard_only(&[mk(2, "a", "/dev/null"), mk(1, "w", "/dev/null")]),
            Some(DiscardRedirects { stdout: true, stderr: true })
        );
        // order matters for `2>&1 >/dev/null`: stderr goes to the old stdout
        assert!(discard_only(&[mk(2, "w", "&1"), mk(1, "w", "/dev/null")]).is_none());
        // a real file, a dup to another fd, an input redirect or an empty list
        assert!(discard_only(&[mk(2, "w", "err.log")]).is_none());
        assert!(discard_only(&[mk(2, "w", "&3")]).is_none());
        assert!(discard_only(&[mk(0, "r", "/dev/null")]).is_none());
        assert!(discard_only(&[]).is_none());
    }

    #[test]
    fn a_bash_builtin_head_is_refused() {
        // `readarray` is not a program: `subprocess.run(["readarray"])` is
        // ENOENT, so this must keep the shell path.
        let inner = vec![IrStmt::Expr(call(&["readarray", "-t", "files"]))];
        assert!(run_spec(&[IrStmt::Redirect {
            inner,
            redirects: vec![here(s("a"))],
        }])
        .is_none());
    }

    #[test]
    fn a_glob_word_is_a_splice_and_a_tilde_word_keeps_the_shell() {
        // A glob word is spliced by the renderer (`*__sh_glob(…)`), which is
        // the spelling a plain capture already uses; a `~` word is tilde
        // expansion, which nothing here performs, so that run keeps the shell.
        let glob = format!("{}*.txt", "\u{1}SH2GLOB\u{1}");
        let got = run_spec(&[IrStmt::Expr(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                s("ls"),
                IrExpr::Array(vec![IrExpr::Str(glob, StrStyle::SingleQuoted)]),
            ],
        })])
        .expect("a glob word is a run");
        assert!(got.literal().is_none(), "a splice is not literal text");
        assert!(run_spec(&[IrStmt::Expr(IrExpr::Call {
            func: "exec".to_string(),
            args: vec![s("ls"), IrExpr::Array(vec![s("~/.profile")])],
        })])
        .is_none());
    }

    #[test]
    fn a_dynamic_argv_word_is_one_word() {
        // `$(grep -q "$pat" f 2>/dev/null)`: the pattern is a VALUE, and the
        // renderer spells it the same way `__sh_cap` does (`["grep", "-q", pat]`)
        // — one word, not a splice.
        let dyn_word = IrExpr::Call {
            func: "param".to_string(),
            args: vec![s(""), s("x")],
        };
        let inner = vec![IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![s("grep"), IrExpr::Array(vec![s("-q"), dyn_word.clone()])],
        })];
        let got = run_spec(&[IrStmt::Redirect {
            inner,
            redirects: vec![here(s("a"))],
        }])
        .expect("a dynamic word is still one run");
        assert_eq!(got.head(), Some("grep"));
        assert_eq!(got.argv.len(), 3);
        assert_eq!(got.argv[2], dyn_word);
        assert!(got.literal().is_none(), "a value is not literal text");
        // … while a BUILTIN head needs literal words: bash's `echo` and a
        // system echo differ for options, so a value could be `-n`.
        assert!(run_spec_branch(
            &[IrStmt::Expr(IrExpr::Call {
                func: "builtin".to_string(),
                args: vec![s("echo"), IrExpr::Array(vec![dyn_word])],
            })],
            &[]
        )
        .is_none());
    }

    #[test]
    fn stderr_and_dup_redirects_are_refused() {
        let mk = |fd: i32, mode: &str, target: &str| IrRedirect {
            fd: Some(fd),
            mode: mode.to_string(),
            target: s(target),
            interpolate: true,
        };
        let inner = vec![IrStmt::Expr(call(&["grep", "x"]))];
        // `2> file` is a real FILE target in the verdict. A capture renders
        // it through `__sh_cap_fd`; the herestring STATEMENT arms refuse it
        // (`__sh_here` has no stderr channel) and keep the shell text, so
        // the verdict alone does not change their output.
        let got = run_spec(&[IrStmt::Redirect {
            inner: inner.clone(),
            redirects: vec![here(s("a")), mk(2, "w", "/dev/null")],
        }])
        .expect("2> file");
        assert_eq!(got.stderr, Some(StderrTarget::File(s("/dev/null"))));
        assert!(!got.is_capture(), "a payload plus a stderr file is not a capture");
        // `2>&1` — a descriptor dup, not a file
        assert!(run_spec(&[IrStmt::Redirect {
            inner,
            redirects: vec![here(s("a")), mk(1, "w", "&2")],
        }])
        .is_none());
    }

    #[test]
    fn a_compound_or_search_below_top_level_is_refused() {
        // `cmd; cmd` and `cmd && cmd` arrive as two statements / a wrapper.
        let two = [
            IrStmt::Expr(call(&["tr", "a", "b"])),
            IrStmt::Expr(call(&["cat"])),
        ];
        assert!(run_spec(&two).is_none());
        let wrapped = [IrStmt::Expr(IrExpr::Call {
            func: "and".to_string(),
            args: vec![
                IrExpr::Arrow(vec![IrStmt::Expr(call(&["tr", "a", "b"]))]),
                s("x"),
            ],
        })];
        assert!(run_spec(&wrapped).is_none());
    }

    #[test]
    fn a_group_around_one_command_is_unwrapped() {
        // `( grep -c '.*' ) <<<'test'` — the frontend spells the parens as a
        // `subshell(Arrow[body])` Call; one command inside is still one run.
        let inner = vec![IrStmt::Expr(IrExpr::Call {
            func: "subshell".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Expr(call(&[
                "grep", "-c", ".*",
            ]))])],
        })];
        let got = run_spec(&[IrStmt::Redirect {
            inner,
            redirects: vec![here(s("test"))],
        }])
        .expect("a one-command group is unwrapped");
        assert_eq!(got.literal().expect("literal"), ["grep", "-c", ".*"]);
    }

    #[test]
    fn a_redirect_inside_the_group_belongs_to_the_run() {
        // `( tr … <<< v )` — the frontend puts the herestring INSIDE the
        // subshell body, so the outer list is empty.
        let inner = vec![IrStmt::Expr(IrExpr::Call {
            func: "subshell".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Redirect {
                inner: vec![IrStmt::Expr(call(&["tr", "a-z", "A-Z"]))],
                redirects: vec![here(s("abc"))],
            }])],
        })];
        let got = run_spec(&inner).expect("one command in a group with its stdin");
        assert_eq!(got.literal().expect("literal"), ["tr", "a-z", "A-Z"]);
        assert_eq!(got.stdin, Some(StdinPayload::HereString(s("abc"))));
    }

    fn heredoc(body: &str, interpolate: bool) -> IrRedirect {
        IrRedirect {
            fd: Some(0),
            mode: "heredoc".to_string(),
            target: s(body),
            interpolate,
        }
    }
    fn gv(name: &str) -> IrExpr {
        IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted)],
        }
    }

    #[test]
    fn a_quoted_heredoc_is_verbatim_text() {
        // `<<'EOF'`: nothing expands, `$` is a character.
        let got = heredoc_payload(&heredoc("$not_a_var \\$x\n", false)).expect("verbatim");
        assert_eq!(got, IrExpr::Str("$not_a_var \\$x\n".to_string(), StrStyle::SingleQuoted));
    }

    #[test]
    fn an_interpolating_heredoc_becomes_reads() {
        // `${VAR} more ${VAR2} text` — three literals, two reads.
        let got = heredoc_payload(&heredoc("${VAR} more ${VAR2} text\n", true)).expect("a value");
        assert_eq!(
            got,
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(gv("VAR"))),
                InterpPart::Lit(" more ".to_string()),
                InterpPart::Expr(Box::new(gv("VAR2"))),
                InterpPart::Lit(" text\n".to_string()),
            ])
        );
        // positionals are ONE digit (`$12` is `${1}2`), and `$?` is a read
        assert_eq!(
            heredoc_payload(&heredoc("$1\n", true)).expect("positional"),
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(gv("1"))),
                InterpPart::Lit("\n".to_string()),
            ])
        );
        assert_eq!(
            heredoc_payload(&heredoc("done: $?\n", true)).expect("status"),
            IrExpr::Interpolate(vec![
                InterpPart::Lit("done: ".to_string()),
                InterpPart::Expr(Box::new(gv("?"))),
                InterpPart::Lit("\n".to_string()),
            ])
        );
        assert_eq!(
            heredoc_payload(&heredoc("$12\n", true)).expect("one digit"),
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(gv("1"))),
                InterpPart::Lit("2\n".to_string()),
            ])
        );
    }

    #[test]
    fn heredoc_escapes_and_literals_keep_their_meaning() {
        // `\$`, `` \` ``, `\\` lose the backslash; any other keeps it.
        assert_eq!(
            heredoc_payload(&heredoc("a\\$b \\`c\\` \\\\ d\n", true)).expect("escapes"),
            IrExpr::Str("a$b `c` \\ d\n".to_string(), StrStyle::SingleQuoted)
        );
        // `\` + newline is a line continuation
        assert_eq!(
            heredoc_payload(&heredoc("x\\\ny\n", true)).expect("continuation"),
            IrExpr::Str("xy\n".to_string(), StrStyle::SingleQuoted)
        );
        // a lone `$` is a character
        assert_eq!(
            heredoc_payload(&heredoc("cost: $\n", true)).expect("lone dollar"),
            IrExpr::Str("cost: $\n".to_string(), StrStyle::SingleQuoted)
        );
    }

    #[test]
    fn a_heredoc_needing_a_parser_keeps_the_shell() {
        for body in ["$(uname -s)\n", "`date`\n", "${v:-fallback}\n", "${#v}\n", "$((1+2))\n", "$!\n"] {
            assert!(
                heredoc_payload(&heredoc(body, true)).is_none(),
                "{body:?} is not a readable payload yet"
            );
            assert!(run_spec(&[IrStmt::Redirect {
                inner: vec![IrStmt::Expr(call(&["cat"]))],
                redirects: vec![heredoc(body, true)],
            }])
            .is_none());
        }
    }

    #[test]
    fn a_heredoc_run_carries_its_payload_and_target() {
        let got = run_spec(&[IrStmt::Redirect {
            inner: vec![IrStmt::Expr(call(&["cat"]))],
            redirects: vec![heredoc("${HOST}\n", true), out("/dev/null", "w")],
        }])
        .expect("heredoc into a literal argv");
        assert_eq!(got.literal().expect("literal"), ["cat"]);
        assert!(matches!(&got.stdin, Some(StdinPayload::Heredoc(IrExpr::Interpolate(_)))));
        assert_eq!(got.stdout.as_ref().map(|t| &t.path), Some(&s("/dev/null")));
    }

    #[test]
    fn a_bare_literal_command_is_a_run_without_stdin() {
        let got = run_spec(&[IrStmt::Expr(call(&["cat"]))]).expect("plain run");
        assert_eq!(got.literal().expect("literal"), ["cat"]);
        assert!(got.stdin.is_none() && got.stdout.is_none());
    }
}
