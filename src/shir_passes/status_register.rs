//! status-register — is the emitted status register (`__sh_rc`) observed?
//!
//! The python renderer carries the shell's `$?` in one module-level register.
//! `status_reads` decides, per statement, whether a store can be observed;
//! what is left after that are *helper-internal* stores (`__sh_cap` records a
//! capture's status, `sh2_redirect` returns `__sh_rc == 0`). When the emitted
//! program never reads the register anywhere, those stores are dead by
//! construction and can go.
//!
//! That is a decision about the *rendered text*, so it lives here rather than
//! inline in the renderer: the scan is a small text analysis (a helper body is
//! opaque to the IR), and every part of it — what counts as a store, what
//! counts as a read, the eval seam, and the `pass` that keeps a python block
//! non-empty — is testable without a renderer.
//!
//! Sharing: the register name is a python-backend convention, but the shape
//! (a module-level status variable written by helpers and read by `$?`
//! consumers) is what any backend carrying a status register has; a consumer
//! passes its own `may_strip` verdict from `status_reads`.

/// The register a consumer's emitted preamble uses.
pub const REGISTER: &str = "__sh_rc";

/// A store the strip owns: plain assignment, `global` re-declaration, or the
/// `globals()[…] = …` form helpers use to write it from a nested function.
pub fn is_store_line(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("__sh_rc = ")
        || t == "global __sh_rc"
        || (t.starts_with("globals()[") && t.contains(REGISTER) && t.contains("] ="))
}

/// Any remaining mention of the register on a line that is not one of our own
/// stores is a read: `sys.exit(__sh_rc)`, `return __sh_rc == 0`, `str(__sh_rc)`.
pub fn line_reads(line: &str) -> bool {
    line.contains(REGISTER) && !is_store_line(line)
}

/// Dynamic code (`eval "…"`, sourced text) asks for the status in text we
/// cannot see — the emitted `__sh_eval` seam — so such a program keeps the
/// register even when no visible line reads it.
pub fn has_eval_seam(lines: &[String]) -> bool {
    lines.iter().any(|l| l.contains("__sh_eval("))
}

/// Can the register's stores be removed from this program's lines?
///
/// `may_strip` is the consumer's liveness verdict (no reader anywhere and a
/// tail that leaves zero). Even then a visible read or an eval seam keeps it.
pub fn stores_are_dead(may_strip: bool, lines: &[String]) -> bool {
    may_strip && !has_eval_seam(lines) && !lines.iter().any(|l| line_reads(l))
}

/// The status register at a CAPTURE site.
///
/// `__sh_cap`/`__sh_cap_fd` store the command's status so that a later `$?`
/// read — or the process exit — can see it. One helper template serves every
/// call site, so the template keeps the register iff at least one site's status
/// is observable. `sites` is the per-site read-set verdict the consumer derived
/// (the python renderer feeds `status_reads::status_store_liveness` per
/// statement); all `false` means every capture is followed by a store that
/// overwrites it before any read, so the helper only returns text.
///
/// The unsound direction is a *missed* live site: an empty or short slice is
/// treated as "nothing observes", so a consumer that cannot localise a site
/// must hand it a `true` rather than drop it.
pub fn capture_keeps_register(sites: &[bool]) -> bool {
    sites.iter().any(|&s| s)
}

/// Do any of the preamble's own helper sources read the register?
///
/// A helper that reads it consumes the status of a command handed to it:
/// `sh2_redirect`/`sh2_block` return `__sh_rc == 0` for the command they wrap,
/// so a capture passed in must still write the register even when no line of
/// the program body reads it. A consumer checks this before choosing a
/// register-free template, since one template serves every call site.
pub fn preamble_reads_register<'a, I: IntoIterator<Item = &'a str>>(sources: I) -> bool {
    sources.into_iter().any(|src| src.lines().any(line_reads))
}

/// Could any statement after `idx` read the register?
///
/// `raise` and `sys.exit(…)` end the flow; `if`/`elif`/`else`/`try`/`except`/
/// `finally` headers only introduce it (the statements under them are checked
/// in turn, since they follow the store too). Everything else could read.
fn no_reader_follows(lines: &[String], idx: usize) -> bool {
    lines.iter().skip(idx + 1).filter(|l| !l.trim().is_empty()).all(|l| {
        let t = l.trim();
        t.starts_with("raise")
            || t.starts_with("sys.exit(")
            || t.starts_with("if ")
            || t.starts_with("elif ")
            || t.starts_with("else:")
            || t.starts_with("try:")
            || t.starts_with("except")
            || t.starts_with("finally:")
            || t == "pass"
    })
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// Drop the stores of a helper body that nothing after them can read.
///
/// The `__sh_exit` shape: it stores the code, then only `raise`s (the
/// `__ShSubExit` handler assigns the same code from the exception) or calls
/// `sys.exit` (the process ends). Such a store is dead even when the body reads
/// the register later, because no read can happen between the store and the
/// end of the helper.
///
/// Unlike `strip_dead_stores` this removes *single* stores while the helper's
/// other statements stay, so the block must still be valid: the line is dropped
/// when a following sibling exists, kept as `pass` when it was its block's only
/// statement.
pub fn strip_unread_stores(lines: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        if !is_store_line(l) || !no_reader_follows(lines, i) {
            kept.push(l.clone());
            continue;
        }
        let sibling = lines
            .iter()
            .skip(i + 1)
            .find(|n| !n.trim().is_empty())
            .map(|n| indent(n) >= indent(l))
            .unwrap_or(false);
        if sibling {
            continue;
        }
        // nothing follows at this depth: the store was its block's only
        // statement when its header (a `:` line) directly precedes it.
        let opens_block = kept
            .iter()
            .rev()
            .find(|n| !n.trim().is_empty())
            .map(|p| p.trim_end().ends_with(':'))
            .unwrap_or(false);
        if opens_block {
            kept.push(format!("{}pass", " ".repeat(indent(l))));
        }
    }
    kept
}

/// Remove every store line, or return `None` when the register must stay.
///
/// A store can be the ONLY statement of a python block
/// (`except OSError: __sh_rc = 127`), so removing it outright leaves an
/// `IndentationError`. The test for "the block still has a statement" is the
/// *preceding* line: a line indented at least as deep as the store is a
/// sibling inside the same block; a shallower one is the block's header. Without one, the store becomes `pass` at the same
/// indentation; with one, it is dropped.
pub fn strip_dead_stores(may_strip: bool, lines: &[String]) -> Option<Vec<String>> {
    if !stores_are_dead(may_strip, lines) {
        return None;
    }
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        if !is_store_line(l) {
            kept.push(l.clone());
            continue;
        }
        let next = lines.iter().skip(i + 1).find(|n| !n.trim().is_empty());
        let ends_block = match next {
            None => true,
            Some(n) => indent(n) <= indent(l),
        };
        if ends_block {
            kept.push(format!("{}pass", " ".repeat(indent(l))));
        }
    }
    Some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn store_lines_are_recognised_in_every_spelling() {
        assert!(is_store_line("__sh_rc = 0"));
        assert!(is_store_line("    __sh_rc = subprocess.call(argv)"));
        assert!(is_store_line("    global __sh_rc"));
        assert!(is_store_line(r#"    globals()["__sh_rc"] = 127"#));
        assert!(is_store_line("    globals()['__sh_rc'] = 127"));
        assert!(!is_store_line("    return __sh_rc == 0"));
        assert!(!is_store_line("sys.exit(__sh_rc)"));
    }

    #[test]
    fn reads_are_anything_that_mentions_the_register_outside_a_store() {
        assert!(line_reads("sys.exit(__sh_rc)"));
        assert!(line_reads("    return __sh_rc == 0"));
        assert!(line_reads("if __sh_rc != 0:"));
        assert!(!line_reads("__sh_rc = 0"));
        assert!(!line_reads("    globals()[\"__sh_rc\"] = 3"));
        assert!(!line_reads("print(\"unrelated\")"));
    }

    #[test]
    fn a_program_with_a_visible_reader_keeps_the_register() {
        let l = lines(&["__sh_rc = 0", "print(\"x\")"]);
        assert!(strip_dead_stores(true, &l).is_some());
        let l = lines(&["__sh_rc = 0", "sys.exit(__sh_rc)"]);
        assert!(strip_dead_stores(true, &l).is_none());
    }

    #[test]
    fn an_eval_seam_keeps_the_register() {
        let l = lines(&["__sh_rc = 0", "__sh_eval(\"test \\\"$x\\\"\")"]);
        assert!(strip_dead_stores(true, &l).is_none());
        assert!(!stores_are_dead(true, &l));
    }

    #[test]
    fn a_consumer_verdict_of_false_keeps_the_register() {
        let l = lines(&["__sh_rc = 0"]);
        assert!(strip_dead_stores(false, &l).is_none());
    }

    #[test]
    fn a_store_that_ends_its_block_becomes_pass() {
        // `except OSError:` whose only statement is the store
        let l = lines(&[
            "def f():",
            "    try:",
            "        run()",
            "    except OSError:",
            "        __sh_rc = 127",
            "    return 0",
        ]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(
            out,
            lines(&[
                "def f():",
                "    try:",
                "        run()",
                "    except OSError:",
                "        pass",
                "    return 0",
            ])
        );
    }

    #[test]
    fn a_store_with_a_same_indent_follower_is_still_a_block_header_case() {
        // `raise` is a sibling of the store, not a child of it, so the
        // store was the block's first statement: `pass` keeps it valid.
        let l = lines(&[
            "    except OSError:",
            "        __sh_rc = 1",
            "        raise",
        ]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(
            out,
            lines(&["    except OSError:", "        pass", "        raise"])
        );
    }

    #[test]
    fn a_store_followed_by_a_deeper_line_is_dropped() {
        // a store cannot be followed by a nested suite in python today; the
        // branch exists so the rule is "the block continues" rather than
        // "always pass", and is pinned here.
        let l = lines(&["        __sh_rc = 1", "            nested()"]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(out, lines(&["            nested()"]));
    }

    #[test]
    fn a_lone_store_in_a_block_becomes_pass_even_with_a_following_sibling() {
        let l = lines(&[
            "    except subprocess.CalledProcessError as e:",
            "        __sh_rc = e.returncode",
            "        return 1",
        ]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(
            out,
            lines(&[
                "    except subprocess.CalledProcessError as e:",
                "        pass",
                "        return 1",
            ])
        );
    }

    #[test]
    fn a_trailing_store_becomes_pass() {
        let l = lines(&["def f():", "    __sh_rc = 1", ""]);
        let out = strip_dead_stores(true, &l).expect("stripped");
        assert_eq!(out, lines(&["def f():", "    pass", ""]));
    }

    #[test]
    fn a_capture_template_keeps_the_register_only_for_a_live_site() {
        assert!(!capture_keeps_register(&[]));
        assert!(!capture_keeps_register(&[false, false]));
        assert!(capture_keeps_register(&[false, true]));
    }

    #[test]
    fn a_preamble_helper_that_reads_the_register_needs_it_kept() {
        assert!(!preamble_reads_register(Vec::<&str>::new()));
        assert!(!preamble_reads_register([
            "def __sh_atoi(s):\n    return int(s or 0)",
            "def __sh_cap(argv, env):\n    __sh_rc = 0\n    return \"\"",
        ]));
        assert!(preamble_reads_register([
            "def sh2_redirect(cap, redirects):\n    return __sh_rc == 0",
        ]));
    }

    #[test]
    fn a_store_whose_continuation_only_exits_is_unread() {
        // the `__sh_exit` shape: store, subshell raise, process exit
        let l = lines(&[
            "def __sh_exit(v):",
            "    try:",
            "        __c = int(str(v).strip())",
            "    except (ValueError, TypeError):",
            "        __c = 2",
            "    globals()[\"__sh_rc\"] = __c",
            "    if globals().get(\"__sh_sub_depth\", 0) > 0:",
            "        raise __ShSubExit(__c)",
            "    sys.exit(__c)",
        ]);
        let out = strip_unread_stores(&l);
        assert!(!out.iter().any(|x| is_store_line(x)), "store removed: {out:?}");
        assert!(!out.iter().any(|x| x.trim() == "pass"), "no pass needed: {out:?}");
        assert!(out.iter().any(|x| x.trim() == "sys.exit(__c)"));
    }

    #[test]
    fn a_store_before_a_return_is_kept() {
        // `__sh_cap`: the status is the body's later `$?`; `return` may read.
        let l = lines(&[
            "    except OSError:",
            "        __sh_rc = 127",
            "        return \"\"",
        ]);
        assert_eq!(strip_unread_stores(&l), l);
    }

    #[test]
    fn an_unread_store_that_was_its_blocks_only_statement_becomes_pass() {
        let l = lines(&["    if sub_depth > 0:", "        __sh_rc = 1", "    else:", "        sys.exit(1)"]);
        let out = strip_unread_stores(&l);
        assert_eq!(
            out,
            lines(&["    if sub_depth > 0:", "        pass", "    else:", "        sys.exit(1)"])
        );
    }

    #[test]
    fn a_trailing_unread_store_with_no_header_is_dropped() {
        let l = lines(&["    x = 1", "    __sh_rc = 3", ""]);
        let out = strip_unread_stores(&l);
        assert_eq!(out, lines(&["    x = 1", ""]));
    }

    #[test]
    fn an_empty_program_and_a_blank_line_are_untouched() {
        let l = lines(&["", "print(\"x\")"]);
        assert_eq!(strip_dead_stores(true, &l).unwrap(), l);
    }
}
