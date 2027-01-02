//! dead-predecl — a zero-value runtime global nothing ever reads.
//!
//! A backend that carries shell state in module-level globals declares them
//! unconditionally, because at preamble-emission time the body (and the helper
//! set, which is filtered afterwards) has not been rendered yet. Some of those
//! globals then turn out to be dead: `__sh_mem_seq`, `__sh_arrays` and
//! `__sh_store` are declared whenever ANY `sh2.*` helper ships, and a program
//! whose only helper is `sh2_redirect` reads none of them. `__sh_rc = 0` is the
//! same shape after `status_reads` decided nothing observes the status.
//!
//! The verdict is a property of the *rendered text*, not of the IR (a helper
//! body is opaque to the IR), so it lives here, next to `status_register`, and
//! every part of it is testable without a renderer:
//!
//! 1. what a predeclaration *is* — a column-0 `NAME = <zero literal>`, the
//!    shape the idiom census counts as `predecl`;
//! 2. what a *read* is — an identifier-boundary mention anywhere else in the
//!    text (a helper body, `global NAME`, `globals()[…]`, a `globals()` sweep
//!    by name — all of them mention it);
//! 3. which names a consumer owns (the python renderer passes the runtime
//!    namespace, `__sh*`/`__SH*`, whose names its `__sh_env` sweep never
//!    exports: anything starting with `__` is skipped there).
//!
//! Dropping the line is safe exactly when the name has no other mention: no
//! helper, no body statement and no reflective access can reach it. A
//! predeclaration that IS read stays, unchanged, in place.

/// The zero-initialised predeclaration on a line: `NAME = ""`, `= 0`, `= []`
/// or `= {}`, at column 0 (top level). Indented assignments are program
/// statements inside a helper and are never candidates.
pub fn zero_init_name(line: &str) -> Option<&str> {
    let (name, value) = line.split_once(" = ")?;
    if name == "" || !value_starts_zero(value) {
        return None;
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    // exactly one of the four zero literals fills the line — `= {}` plus a
    // trailing comment is not a predeclaration (the census agrees).
    (value == "\"\"" || value == "0" || value == "[]" || value == "{}").then_some(name)
}

fn value_starts_zero(value: &str) -> bool {
    value.starts_with('"') || value.starts_with('0') || value.starts_with('[') || value.starts_with('{')
}

/// Is `name` mentioned on `line` as a whole identifier?
///
/// `__sh_mem` is a prefix of `__sh_mem_seq`, so a plain substring test would
/// keep every dead `__sh_mem` alive. Names are `[A-Za-z0-9_]+`, so the
/// boundary test is the neighbour character.
pub fn line_mentions(line: &str, name: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(pos) = line[from..].find(name) {
        let start = from + pos;
        let end = start + name.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
        if from >= line.len() {
            break;
        }
    }
    false
}

fn is_word_byte(b: u8) -> bool {
    ((b >= b'a' && b <= b'z') || (b >= b'A' && b <= b'Z') || (b >= b'0' && b <= b'9')) || b == b'_'
}

/// The emitted text with every unread predeclaration removed.
pub struct Strip {
    pub lines: Vec<String>,
    /// How many lines were dropped (the census' `predecl` delta).
    pub removed: usize,
}

/// Drop the column-0 zero-value predeclarations of names `in_scope` that no
/// line of `lines` reads.
///
/// A name survives when ANY line mentions it outside its own predeclaration
/// lines: a helper body that subscripts it, a `global NAME`, a `globals()[…]`
/// write, an f-string. When a name is declared twice, both declarations are
/// dropped only if neither is read.
pub fn strip_unread<F>(lines: &[String], in_scope: F) -> Strip
where
    F: Fn(&str) -> bool,
{
    // candidate declarations: name -> every line index declaring it
    let mut decls: Vec<(usize, String)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(n) = zero_init_name(l) {
            if in_scope(n) {
                decls.push((i, n.to_string()));
            }
        }
    }
    let mut drop = vec![false; lines.len()];
    let mut removed = 0;
    for (i, name) in &decls {
        let declared: Vec<usize> = decls
            .iter()
            .filter(|(_, n)| n == name)
            .map(|(j, _)| *j)
            .collect();
        let read = lines.iter().enumerate().any(|(j, l)| {
            !declared.contains(&j) && line_mentions(l, name)
        });
        if !read {
            drop[*i] = true;
            removed += 1;
        }
    }
    Strip {
        lines: lines
            .iter()
            .zip(drop.iter())
            .filter(|(_, d)| !**d)
            .map(|(l, _)| l.clone())
            .collect(),
        removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(src: &str) -> Vec<String> {
        src.lines().map(|s| s.to_string()).collect()
    }

    fn all(_: &str) -> bool {
        true
    }

    #[test]
    fn only_the_four_zero_literals_at_column_zero_are_predeclarations() {
        assert_eq!(zero_init_name("__sh_mem_seq = 0"), Some("__sh_mem_seq"));
        assert_eq!(zero_init_name("__sh_arrays = {}"), Some("__sh_arrays"));
        assert_eq!(zero_init_name("x = \"\""), Some("x"));
        assert_eq!(zero_init_name("x = []"), Some("x"));
        // not zero literals / not top level / not a declaration
        assert_eq!(zero_init_name("x = 1"), None);
        assert_eq!(zero_init_name("x = \"a\""), None);
        assert_eq!(zero_init_name("    __sh_bg = []"), None);
        assert_eq!(zero_init_name("x = []  # empty"), None);
        assert_eq!(zero_init_name("if x == 0:"), None);
        assert_eq!(zero_init_name("x += 0"), None);
    }

    #[test]
    fn a_prefix_name_is_not_a_mention() {
        assert!(line_mentions("__sh_mem[1] = a", "__sh_mem"));
        assert!(!line_mentions("__sh_mem_seq += 1", "__sh_mem"));
        assert!(line_mentions("g = dict(globals())  # __sh_store", "__sh_store"));
        assert!(!line_mentions("__sh_storefront = 1", "__sh_store"));
    }

    #[test]
    fn an_unread_global_goes_and_a_read_one_stays() {
        let src = "\
__sh_store = {}\n\
__sh_mem_seq = 0\n\
def __sh_cap(argv, env):\n    __sh_store[\"k\"] = argv\nreturn 0\n";
        let out = strip_unread(&lines(src), all);
        assert_eq!(out.removed, 1, "{:?}", out.lines);
        let text = out.lines.join("\n");
        assert!(!text.contains("__sh_mem_seq"), "{text}");
        assert!(text.contains("__sh_store = {}"), "{text}");
    }

    #[test]
    fn the_consumer_scope_decides_which_names_it_owns() {
        let src = "__sh_mem = {}\nps_tmp = 0\nprint(1)\n";
        let out = strip_unread(&lines(src), |n| n.starts_with("__sh"));
        assert_eq!(out.removed, 1);
        assert_eq!(out.lines.join("\n"), "ps_tmp = 0\nprint(1)");
    }

    #[test]
    fn a_global_declaration_or_reflective_read_keeps_it() {
        for read in ["global __sh_bg", "__sh_bg.append(1)", "globals()[\"__sh_bg\"] = []"] {
            let src = format!("__sh_bg = []\n{read}\n");
            let out = strip_unread(&lines(&src), all);
            assert_eq!(out.removed, 0, "read: {read}");
        }
    }

    #[test]
    fn a_name_declared_twice_is_dropped_by_both_when_neither_is_read() {
        let src = "__sh_bg = []\nif x:\n    pass\n__sh_bg = []\nprint(1)\n";
        let out = strip_unread(&lines(src), all);
        assert_eq!(out.removed, 2);
        assert!(!out.lines.join("\n").contains("__sh_bg"));
    }

    #[test]
    fn program_bindings_are_not_this_pass_concern() {
        // a shell variable predeclaration is W3's IR decision, not a textual
        // one: the consumer's scope keeps this pass to the runtime namespace.
        let src = "ch = \"\"\ns = \"HELLO\"\nprint(s)\n";
        let out = strip_unread(&lines(src), |n| n.starts_with("__sh"));
        assert_eq!(out.removed, 0);
        assert!(out.lines[0].starts_with("ch = "), "{:?}", out.lines);
    }
}
