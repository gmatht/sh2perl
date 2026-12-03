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
    fn indent(l: &str) -> usize {
        l.len() - l.trim_start().len()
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
    fn an_empty_program_and_a_blank_line_are_untouched() {
        let l = lines(&["", "print(\"x\")"]);
        assert_eq!(strip_dead_stores(true, &l).unwrap(), l);
    }
}
