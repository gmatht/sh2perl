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

pub struct Word {
    pub text: String,
    pub glob: bool,
}

/// `char::is_whitespace`, trusted as one primitive with the spec table
/// `spec_is_ws` (std is_whitespace is not modelled by Verus).
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_ws(c),
))]
fn is_ws(c: char) -> bool {
    c.is_whitespace()
}

/// `char::is_control`, trusted as one primitive with the spec table
/// `spec_is_ctl` (Unicode Cc: U+0000..U+001F and U+007F..U+009F).
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_ctl(c),
))]
fn is_ctl(c: char) -> bool {
    c.is_control()
}

/// std `str::trim`, trusted with the spec `spec_trim`.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r@ == crate::spec_trim(s@),
))]
fn trimmed(s: &str) -> &str {
    s.trim()
}

/// std `str::starts_with('-')`, trusted with the spec `spec_starts_dash`.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_starts_dash(s@),
))]
fn starts_dash(s: &str) -> bool {
    s.starts_with('-')
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (s@ == "--"@),
))]
fn is_double_dash(s: &str) -> bool {
    s == "--"
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (s@ == "echo"@),
))]
fn is_echo(s: &str) -> bool {
    s == "echo"
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (s@ == "rm"@),
))]
fn is_rm(s: &str) -> bool {
    s == "rm"
}

/// A word with more than one character whose first character is `-`: an
/// option word for `rm` (the flag parser scans it after the leading `-`).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_dash_option(s@),
))]
fn is_dash_option(s: &str) -> bool {
    let cs: Vec<char> = s.chars().collect();
    cs.len() > 1 && cs[0] == '-'
}

/// Join the accepted `echo` words after the head with one space (std
/// `join(" ")`, trusted with the spec `spec_join_echo`).
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r@ == crate::spec_join_echo(crate::spec_word_pairs(words@)),
))]
fn join_echo_words(words: &[Word]) -> String {
    words[1..]
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Split a handler into top-level commands on `;` / newline outside quotes.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_strings_match(r, crate::spec_split_commands(body@)),
))]
fn split_commands(body: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = body.chars().collect();
    split_commands_fuel(&chars, 0, None, String::new(), Vec::new(), usize::MAX)
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_strings_match(r,
        crate::spec_split_cmd_fuel(cs@, i as int, q, cur@, crate::spec_views(parts@), fuel as nat)),
    decreases fuel,
))]
fn split_commands_fuel(
    cs: &[char],
    i: usize,
    q: Option<char>,
    cur: String,
    parts: Vec<String>,
    fuel: usize,
) -> Option<Vec<String>> {
    if fuel == 0 || i >= cs.len() {
        if q.is_some() {
            return None;
        }
        proof! {
            match q {
                None => {
                    reveal_with_fuel(crate::spec_split_cmd_fuel, 1);
                    crate::lemma_views_push(parts@, cur);
                    crate::lemma_views_self(parts@);
                    assert(fuel as nat == 0 || i as int >= cs@.len());
                    assert(crate::spec_split_cmd_fuel(cs@, i as int, None, cur@,
                        crate::spec_views(parts@), fuel as nat)
                        == Some(crate::spec_views(parts@).push(cur@)));
                }
                Some(_) => {}
            }
        };
        let mut parts = parts;
        parts.push(cur);
        proof! {
            match q {
                None => {
                    crate::lemma_views_push(parts@.drop_last(), parts@[parts@.len() - 1]);
                    crate::lemma_views_self(parts@);
                    assert(parts@ =~= parts@.drop_last().push(parts@[parts@.len() - 1]));
                    assert(crate::spec_views(parts@)
                        =~= crate::spec_views(parts@.drop_last()).push(parts@[parts@.len() - 1]@));
                    assert(crate::spec_opt_strings_match(Some(parts),
                        Some(crate::spec_views(parts@.drop_last()).push(parts@[parts@.len() - 1]@))));
                }
                Some(_) => {}
            }
        };
        return Some(parts);
    }
    let c = cs[i];
    proof! {
        assert(fuel as nat > 0);
        assert(cs@.len() > i as int);
        assert(cs@[i as int] == c);
    };
    match q {
        Some(qc) => {
            if c == qc {
                proof! {
                    reveal_with_fuel(crate::spec_split_cmd_fuel, 1);
                    assert(cs@[i as int] == c);
                    assert(crate::spec_split_cmd_fuel(cs@, i as int, q, cur@,
                        crate::spec_views(parts@), fuel as nat)
                        == crate::spec_split_cmd_fuel(cs@, i as int + 1, None, cur@.push(c),
                            crate::spec_views(parts@), (fuel as nat - 1) as nat));
                };
                let mut cur = cur;
                cur.push(c);
                split_commands_fuel(cs, i + 1, None, cur, parts, fuel - 1)
            } else {
                proof! {
                    reveal_with_fuel(crate::spec_split_cmd_fuel, 1);
                    assert(cs@[i as int] == c);
                    assert(crate::spec_split_cmd_fuel(cs@, i as int, q, cur@,
                        crate::spec_views(parts@), fuel as nat)
                        == crate::spec_split_cmd_fuel(cs@, i as int + 1, q, cur@.push(c),
                            crate::spec_views(parts@), (fuel as nat - 1) as nat));
                };
                let mut cur = cur;
                cur.push(c);
                split_commands_fuel(cs, i + 1, q, cur, parts, fuel - 1)
            }
        }
        None => match c {
            '\'' | '"' => {
                proof! {
                    reveal_with_fuel(crate::spec_split_cmd_fuel, 1);
                    assert(cs@[i as int] == c);
                    assert(crate::spec_split_cmd_fuel(cs@, i as int, None, cur@,
                        crate::spec_views(parts@), fuel as nat)
                        == crate::spec_split_cmd_fuel(cs@, i as int + 1, Some(c), cur@.push(c),
                            crate::spec_views(parts@), (fuel as nat - 1) as nat));
                };
                let mut cur = cur;
                cur.push(c);
                split_commands_fuel(cs, i + 1, Some(c), cur, parts, fuel - 1)
            }
            ';' | '\n' => {
                proof! {
                    reveal_with_fuel(crate::spec_split_cmd_fuel, 1);
                    crate::lemma_views_push(parts@, cur);
                    assert(cs@[i as int] == ';' || cs@[i as int] == '\n');
                    assert(crate::spec_split_cmd_fuel(cs@, i as int, None, cur@,
                        crate::spec_views(parts@), fuel as nat)
                        == crate::spec_split_cmd_fuel(cs@, i as int + 1, None, Seq::empty(),
                            crate::spec_views(parts@).push(cur@), (fuel as nat - 1) as nat));
                };
                let mut parts = parts;
                parts.push(cur.clone());
                proof! {
                    crate::lemma_views_push(parts@.drop_last(), cur);
                    assert(parts@ =~= parts@.drop_last().push(cur));
                    assert(crate::spec_views(parts@)
                        =~= crate::spec_views(parts@.drop_last()).push(cur@));
                };
                split_commands_fuel(cs, i + 1, None, String::new(), parts, fuel - 1)
            }
            _ => {
                proof! {
                    reveal_with_fuel(crate::spec_split_cmd_fuel, 1);
                    assert(cs@[i as int] == c);
                    assert(crate::spec_split_cmd_fuel(cs@, i as int, None, cur@,
                        crate::spec_views(parts@), fuel as nat)
                        == crate::spec_split_cmd_fuel(cs@, i as int + 1, None, cur@.push(c),
                            crate::spec_views(parts@), (fuel as nat - 1) as nat));
                };
                let mut cur = cur;
                cur.push(c);
                split_commands_fuel(cs, i + 1, None, cur, parts, fuel - 1)
            }
        },
    }
}

/// Consume a single-quoted segment; the opening quote is before `i`.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_text_pos_match(r,
        crate::spec_scan_squote_fuel(cs@, i as int, text@, fuel as nat)),
    decreases fuel,
))]
fn scan_squote(
    cs: &[char],
    i: usize,
    text: String,
    fuel: usize,
) -> Option<(String, usize)> {
    if fuel == 0 || i >= cs.len() {
        return None;
    }
    let c = cs[i];
    if c == '\'' {
        return Some((text, i + 1));
    }
    if is_ctl(c) {
        return None;
    }
    let mut text = text;
    text.push(c);
    scan_squote(cs, i + 1, text, fuel - 1)
}

/// Consume a double-quoted segment; `$`, backtick, backslash and control
/// characters refuse (they need the shell), the closing quote ends it.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_text_pos_match(r,
        crate::spec_scan_dquote_fuel(cs@, i as int, text@, fuel as nat)),
    decreases fuel,
))]
fn scan_dquote(
    cs: &[char],
    i: usize,
    text: String,
    fuel: usize,
) -> Option<(String, usize)> {
    if fuel == 0 || i >= cs.len() {
        return None;
    }
    let c = cs[i];
    if c == '"' {
        return Some((text, i + 1));
    }
    if matches!(c, '$' | '`' | '\\') || is_ctl(c) {
        return None;
    }
    let mut text = text;
    text.push(c);
    scan_dquote(cs, i + 1, text, fuel - 1)
}

/// Scan one word from `i` (the caller has skipped whitespace and checked
/// `i < cs.len()`). Quotes are removed; any shell metacharacter refuses.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_word_pos_match(r,
        crate::spec_scan_word_fuel(cs@, i as int, text@, glob, fuel as nat)),
    decreases fuel,
))]
fn scan_word(
    cs: &[char],
    i: usize,
    text: String,
    glob: bool,
    fuel: usize,
) -> Option<(Word, usize)> {
    if fuel == 0 {
        return None;
    }
    if i >= cs.len() || is_ws(cs[i]) {
        return Some((Word { text, glob }, i));
    }
    let c = cs[i];
    if c == '\'' {
        match scan_squote(cs, i + 1, text, fuel - 1) {
            None => None,
            Some((text2, j)) => scan_word(cs, j, text2, glob, fuel - 1),
        }
    } else if c == '"' {
        match scan_dquote(cs, i + 1, text, fuel - 1) {
            None => None,
            Some((text2, j)) => scan_word(cs, j, text2, glob, fuel - 1),
        }
    } else if matches!(
        c,
        '$' | '`' | '\\' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}' | ';' | '#' | '~'
    ) || is_ctl(c)
    {
        None
    } else {
        let mut text = text;
        text.push(c);
        let glob = glob || matches!(c, '*' | '?' | '[');
        scan_word(cs, i + 1, text, glob, fuel - 1)
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_words_match(r,
        crate::spec_split_words_fuel(cs@, i as int, crate::spec_word_pairs(out@), fuel as nat)),
    decreases fuel,
))]
fn split_words_fuel(
    cs: &[char],
    i: usize,
    out: Vec<Word>,
    fuel: usize,
) -> Option<Vec<Word>> {
    if fuel == 0 {
        return None;
    }
    if i >= cs.len() {
        proof! {
            crate::lemma_words_self(out@);
        };
        return Some(out);
    }
    if is_ws(cs[i]) {
        return split_words_fuel(cs, i + 1, out, fuel - 1);
    }
    match scan_word(cs, i, String::new(), false, fuel - 1) {
        None => None,
        Some((w, j)) => {
            proof! {
                crate::lemma_word_pairs_push(out@, w);
            };
            let mut out = out;
            out.push(w);
            split_words_fuel(cs, j, out, fuel - 1)
        }
    }
}

/// Tokenize one command into literal words. Quotes are removed; any shell
/// metacharacter that would expand, redirect, pipe or escape refuses.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_words_match(r, crate::spec_split_words(cmd@)),
))]
fn split_words(cmd: &str) -> Option<Vec<Word>> {
    let chars: Vec<char> = cmd.chars().collect();
    split_words_fuel(&chars, 0, Vec::new(), usize::MAX)
}

/// Parse `-r`/`-R`/`-f` characters of one option word (the leading `-` is
/// before `i`); any other character refuses.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_flags_match(r,
        crate::spec_scan_flags_fuel(cs@, i as int, recursive, force, fuel as nat)),
    decreases fuel,
))]
fn scan_flags(
    cs: &[char],
    i: usize,
    recursive: bool,
    force: bool,
    fuel: usize,
) -> Option<(bool, bool)> {
    if fuel == 0 {
        return None;
    }
    if i >= cs.len() {
        return Some((recursive, force));
    }
    match cs[i] {
        'r' | 'R' => scan_flags(cs, i + 1, true, force, fuel - 1),
        'f' => scan_flags(cs, i + 1, recursive, true, fuel - 1),
        _ => None,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_rm_match(r,
        crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int, opts, recursive, force,
            crate::spec_paths(paths@), fuel as nat)),
    decreases fuel,
))]
fn rm_fuel(
    words: &[Word],
    idx: usize,
    opts: bool,
    recursive: bool,
    force: bool,
    paths: Vec<TrapPath>,
    fuel: usize,
) -> Option<(bool, bool, Vec<TrapPath>)> {
    if fuel == 0 || idx >= words.len() {
        if fuel == 0 && idx < words.len() {
            proof! {
                crate::lemma_words_self(words@);
                reveal_with_fuel(crate::spec_rm_fuel, 1);
                assert(crate::spec_word_pairs(words@).len() == words@.len());
                assert(fuel as nat == 0 && crate::spec_word_pairs(words@).len() > idx as int);
                assert(crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int, opts,
                    recursive, force, crate::spec_paths(paths@), fuel as nat) is None);
            };
            return None;
        }
        proof! {
            crate::lemma_words_self(words@);
            crate::lemma_paths_self(paths@);
            reveal_with_fuel(crate::spec_rm_fuel, 1);
            assert(crate::spec_word_pairs(words@).len() == words@.len());
            assert(fuel as nat == 0 || idx as int >= crate::spec_word_pairs(words@).len());
            assert(crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int, opts,
                recursive, force, crate::spec_paths(paths@), fuel as nat)
                == Some((recursive, force, crate::spec_paths(paths@))));
            assert(crate::spec_opt_rm_match(Some((recursive, force, paths)),
                Some((recursive, force, crate::spec_paths(paths@)))));
        };
        return Some((recursive, force, paths));
    }
    let w = &words[idx];
    proof! {
        crate::lemma_words_self(words@);
        reveal_with_fuel(crate::spec_rm_fuel, 1);
        assert(fuel as nat > 0);
        assert(words@.len() > idx as int);
        assert(crate::spec_word_pairs(words@).len() == words@.len());
        assert(crate::spec_word_pairs(words@)[idx as int].0 == w.text@);
        assert(crate::spec_word_pairs(words@)[idx as int].1 == w.glob);
    };
    if opts && is_double_dash(&w.text) {
        proof! {
            crate::lemma_words_self(words@);
            reveal_with_fuel(crate::spec_rm_fuel, 1);
            assert(w.text@ == "--"@);
            assert(crate::spec_word_pairs(words@)[idx as int].0 == w.text@);
            assert(crate::spec_word_pairs(words@)[idx as int].0 == "--"@);
            assert(crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int, opts,
                recursive, force, crate::spec_paths(paths@), fuel as nat)
                == crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int + 1, false,
                    recursive, force, crate::spec_paths(paths@), (fuel as nat - 1) as nat));
        };
        return rm_fuel(words, idx + 1, false, recursive, force, paths, fuel - 1);
    }
    if opts && is_dash_option(&w.text) {
        let cs: Vec<char> = w.text.chars().collect();
        proof! {
            crate::lemma_words_self(words@);
            reveal_with_fuel(crate::spec_rm_fuel, 1);
            assert(cs@ =~= w.text@);
            assert(crate::spec_word_pairs(words@)[idx as int].0 == w.text@);
            assert(crate::spec_is_dash_option(crate::spec_word_pairs(words@)[idx as int].0));
            assert(!(opts && crate::spec_word_pairs(words@)[idx as int].0 == "--"@));
            assert(crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int, opts,
                recursive, force, crate::spec_paths(paths@), fuel as nat)
                == match crate::spec_scan_flags_fuel(crate::spec_word_pairs(words@)[idx as int].0,
                    1, recursive, force, usize::MAX as nat) {
                    None => None,
                    Some((r, f)) => crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int + 1,
                        true, r, f, crate::spec_paths(paths@), (fuel as nat - 1) as nat),
                });
        };
        match scan_flags(&cs, 1, recursive, force, usize::MAX) {
            None => None,
            Some((r, f)) => rm_fuel(words, idx + 1, true, r, f, paths, fuel - 1),
        }
    } else {
        if w.text.is_empty() || is_dash_option(&w.text) {
            proof! {
                assert(crate::spec_word_pairs(words@)[idx as int].0.len() == 0
                    || crate::spec_is_dash_option(crate::spec_word_pairs(words@)[idx as int].0));
            };
            return None;
        }
        let new_path = TrapPath {
            text: w.text.clone(),
            glob: w.glob,
        };
        proof! {
            crate::lemma_paths_push(paths@, new_path);
            assert(crate::spec_is_dash_option(crate::spec_word_pairs(words@)[idx as int].0) == false);
            assert(crate::spec_word_pairs(words@)[idx as int].0.len() > 0);
            assert((crate::spec_word_pairs(words@)[idx as int].0,
                crate::spec_word_pairs(words@)[idx as int].1) == (new_path.text@, new_path.glob));
            assert(crate::spec_paths(paths@.push(new_path))
                =~= crate::spec_paths(paths@).push((new_path.text@, new_path.glob)));
            assert(crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int, opts,
                recursive, force, crate::spec_paths(paths@), fuel as nat)
                == crate::spec_rm_fuel(crate::spec_word_pairs(words@), idx as int + 1, false,
                    recursive, force,
                    crate::spec_paths(paths@).push((new_path.text@, new_path.glob)),
                    (fuel as nat - 1) as nat));
        };
        let mut paths = paths;
        paths.push(new_path);
        rm_fuel(words, idx + 1, false, recursive, force, paths, fuel - 1)
    }
}

/// The `echo` step: no glob or option-like word after the head; words joined
/// by one space.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_step_match(r, crate::spec_echo_step(crate::spec_word_pairs(words@))),
))]
fn echo_step(words: &[Word]) -> Option<TrapStep> {
    proof! {
        crate::lemma_words_self(words@);
    };
    if words.len() <= 1 {
        proof! {
            assert(crate::spec_word_pairs(words@).len() == words@.len());
            if exists|k: int| 1 <= k < crate::spec_word_pairs(words@).len()
                && (crate::spec_starts_dash(crate::spec_word_pairs(words@)[k].0)
                    || crate::spec_word_pairs(words@)[k].1) {
                let k = choose|k: int| 1 <= k < crate::spec_word_pairs(words@).len()
                    && (crate::spec_starts_dash(crate::spec_word_pairs(words@)[k].0)
                        || crate::spec_word_pairs(words@)[k].1);
                assert(k < words@.len());
                assert(false);
            }
        };
        return Some(TrapStep::Echo(join_echo_words(words)));
    }
    let mut j = 1;
    #[cfg_attr(verus_only, verus_spec(invariant
        1 <= j <= words.len(),
        forall|k: int| 1 <= k < j
            ==> !crate::spec_starts_dash(words@[k].text@) && !words@[k].glob,
        decreases words.len() - j,
    ))]
    while j < words.len() {
        let w = &words[j];
        proof! {
            crate::lemma_words_self(words@);
            assert(words@.len() > j as int);
            assert(crate::spec_word_pairs(words@).len() > j as int);
            assert(crate::spec_word_pairs(words@)[j as int].0 == w.text@);
            assert(crate::spec_word_pairs(words@)[j as int].1 == w.glob);
        };
        if starts_dash(&w.text) || w.glob {
            proof! {
                assert(crate::spec_starts_dash(crate::spec_word_pairs(words@)[j as int].0)
                    || crate::spec_word_pairs(words@)[j as int].1);
                assert(exists|k: int| 1 <= k < crate::spec_word_pairs(words@).len()
                    && (crate::spec_starts_dash(crate::spec_word_pairs(words@)[k].0)
                        || crate::spec_word_pairs(words@)[k].1));
            };
            return None;
        }
        j += 1;
    }
    proof! {
        assert(j == words.len());
        assert forall|k: int| 1 <= k < crate::spec_word_pairs(words@).len()
            implies !(crate::spec_starts_dash(crate::spec_word_pairs(words@)[k].0)
                || crate::spec_word_pairs(words@)[k].1) by {
            assert(crate::spec_word_pairs(words@)[k].0 == words@[k].text@);
            assert(crate::spec_word_pairs(words@)[k].1 == words@[k].glob);
        };
    };
    Some(TrapStep::Echo(join_echo_words(words)))
}

/// The `rm` step: only `-r`/`-R`/`-f` flags, `--` ends options, at least one
/// non-option path; a quoted glob is a literal path.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_step_match(r, crate::spec_rm_step(crate::spec_word_pairs(words@))),
))]
fn rm_step(words: &[Word]) -> Option<TrapStep> {
    let (recursive, force, paths) =
        rm_fuel(words, 1, true, false, false, Vec::new(), usize::MAX)?;
    if paths.is_empty() {
        return None;
    }
    Some(TrapStep::Rm {
        recursive,
        force,
        paths,
    })
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_steps_match(r,
        crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int, crate::spec_steps(steps@), fuel as nat)),
    decreases fuel,
))]
fn parse_parts_fuel(
    parts: &[String],
    idx: usize,
    steps: Vec<TrapStep>,
    fuel: usize,
) -> Option<Vec<TrapStep>> {
    proof! {
        crate::lemma_views_len(parts@);
    };
    if fuel == 0 || idx >= parts.len() {
        if fuel == 0 && idx < parts.len() {
            proof! {
                assert(crate::spec_views(parts@).len() == parts@.len());
                assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                    crate::spec_steps(steps@), fuel as nat) is None);
            };
            return None;
        }
        if steps.is_empty() {
            proof! {
                assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                    crate::spec_steps(steps@), fuel as nat) is None);
            };
            return None;
        }
        proof! {
            crate::lemma_steps_self(steps@);
            assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                crate::spec_steps(steps@), fuel as nat) is Some);
            assert(crate::spec_opt_steps_match(Some(steps), crate::spec_parse_parts_fuel(
                crate::spec_views(parts@), idx as int, crate::spec_steps(steps@), fuel as nat)));
        };
        return Some(steps);
    }
    let part = trimmed(&parts[idx]);
    if part.is_empty() {
        proof! {
            crate::lemma_views_len(parts@);
            crate::lemma_views_self(parts@);
            reveal_with_fuel(crate::spec_parse_parts_fuel, 1);
            assert(crate::spec_views(parts@).len() == parts@.len());
            assert(crate::spec_views(parts@).len() > idx as int);
            assert(parts@[idx as int]@ == crate::spec_views(parts@)[idx as int]);
            assert(part@ == crate::spec_trim(crate::spec_views(parts@)[idx as int]));
            assert(crate::spec_trim(crate::spec_views(parts@)[idx as int]).len() == 0);
            assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                crate::spec_steps(steps@), fuel as nat)
                == crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int + 1,
                    crate::spec_steps(steps@), (fuel as nat - 1) as nat));
        };
        return parse_parts_fuel(parts, idx + 1, steps, fuel - 1);
    }
    let words = match split_words(part) {
        Some(w) => w,
        None => {
            proof! {
                crate::lemma_views_len(parts@);
                crate::lemma_views_self(parts@);
                reveal_with_fuel(crate::spec_parse_parts_fuel, 1);
                assert(crate::spec_views(parts@).len() == parts@.len());
                assert(crate::spec_views(parts@).len() > idx as int);
                assert(parts@[idx as int]@ == crate::spec_views(parts@)[idx as int]);
                assert(part@ == crate::spec_trim(crate::spec_views(parts@)[idx as int]));
                assert(crate::spec_trim(crate::spec_views(parts@)[idx as int]).len() > 0);
                assert(crate::spec_split_words(part@) is None);
                assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                    crate::spec_steps(steps@), fuel as nat) is None);
            };
            return None;
        }
    };
    proof! {
        crate::lemma_views_len(parts@);
        crate::lemma_views_self(parts@);
        reveal_with_fuel(crate::spec_parse_parts_fuel, 1);
        assert(crate::spec_views(parts@).len() == parts@.len());
        assert(crate::spec_views(parts@).len() > idx as int);
        assert(parts@[idx as int]@ == crate::spec_views(parts@)[idx as int]);
        assert(part@ == crate::spec_trim(crate::spec_views(parts@)[idx as int]));
        assert(crate::spec_trim(crate::spec_views(parts@)[idx as int]).len() > 0);
        assert(crate::spec_split_words(part@) is Some);
        assert(words@.len() == crate::spec_split_words(part@).unwrap().len());
        crate::lemma_words_pairs_ext(words@, crate::spec_split_words(part@).unwrap());
        assert(crate::spec_word_pairs(words@) =~= crate::spec_split_words(part@).unwrap());
    };
    if words.is_empty() {
        proof! {
            assert(crate::spec_split_words(part@).unwrap().len() == 0);
            assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                crate::spec_steps(steps@), fuel as nat)
                == crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int + 1,
                    crate::spec_steps(steps@), (fuel as nat - 1) as nat));
        };
        return parse_parts_fuel(parts, idx + 1, steps, fuel - 1);
    }
    let head = words[0].text.as_str();
    proof! {
        assert(head@ == words@[0].text@);
        assert(crate::spec_word_pairs(words@)[0].0 == head@);
        assert(crate::spec_split_words(part@).unwrap()[0].0 == head@);
    };
    if is_echo(head) {
        let step = echo_step(&words)?;
        proof! {
            reveal_with_fuel(crate::spec_parse_parts_fuel, 1);
            assert(crate::spec_split_words(part@).unwrap()[0].0 == "echo"@);
            assert(crate::spec_echo_step(crate::spec_split_words(part@).unwrap())
                == crate::spec_echo_step(crate::spec_word_pairs(words@)));
            crate::lemma_spec_steps_push(steps@, step);
            let ws = crate::spec_split_words(part@).unwrap();
            match crate::spec_echo_step(ws) {
                Some(st) => {
                    crate::lemma_step_of_matches(step, st);
                    assert(crate::spec_step_of(step) == st);
                    assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                        crate::spec_steps(steps@), fuel as nat)
                        == crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int + 1,
                            crate::spec_steps(steps@).push(st), (fuel as nat - 1) as nat));
                    assert(crate::spec_steps(steps@).push(st)
                        =~= crate::spec_steps(steps@.push(step)));
                }
                None => { assert(false); }
            }
        };
        let mut steps = steps;
        steps.push(step);
        parse_parts_fuel(parts, idx + 1, steps, fuel - 1)
    } else if is_rm(head) {
        let step = rm_step(&words)?;
        proof! {
            reveal_with_fuel(crate::spec_parse_parts_fuel, 1);
            assert(crate::spec_split_words(part@).unwrap()[0].0 == "rm"@);
            assert(crate::spec_rm_step(crate::spec_split_words(part@).unwrap())
                == crate::spec_rm_step(crate::spec_word_pairs(words@)));
            crate::lemma_spec_steps_push(steps@, step);
            let ws = crate::spec_split_words(part@).unwrap();
            match crate::spec_rm_step(ws) {
                Some(st) => {
                    crate::lemma_step_of_matches(step, st);
                    assert(crate::spec_step_of(step) == st);
                    assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                        crate::spec_steps(steps@), fuel as nat)
                        == crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int + 1,
                            crate::spec_steps(steps@).push(st), (fuel as nat - 1) as nat));
                    assert(crate::spec_steps(steps@).push(st)
                        =~= crate::spec_steps(steps@.push(step)));
                }
                None => { assert(false); }
            }
        };
        let mut steps = steps;
        steps.push(step);
        parse_parts_fuel(parts, idx + 1, steps, fuel - 1)
    } else {
        proof! {
            assert(crate::spec_split_words(part@).unwrap()[0].0 != "echo"@);
            assert(crate::spec_split_words(part@).unwrap()[0].0 != "rm"@);
            assert(crate::spec_parse_parts_fuel(crate::spec_views(parts@), idx as int,
                crate::spec_steps(steps@), fuel as nat) is None);
        };
        None
    }
}

/// Parse a literal EXIT handler. `None` means "keep the shell path".
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_opt_steps_match(r, crate::spec_parse_handler(body@)),
))]
pub fn parse_exit_handler(body: &str) -> Option<Vec<TrapStep>> {
    let parts = split_commands(body)?;
    proof! {
        match crate::spec_split_commands(body@) {
            Some(sp) => {
                crate::lemma_views_match(parts@, sp);
                assert(crate::spec_views(parts@) =~= sp);
            }
            None => {}
        };
    };
    parse_parts_fuel(&parts, 0, Vec::new(), usize::MAX)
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
