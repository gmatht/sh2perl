//! Declared globals instead of the `globals()` dict.
//!
//! The python renderer keeps its module-level state (`__sh_rc`,
//! `__sh_last_cmd`, a `typeset -g` target) in the module namespace, and it
//! stores it through `globals()["name"] = value` because a plain assignment
//! inside a helper would bind a FUNCTION local. Python's own spelling for that
//! is a `global name` line at the top of the helper plus the plain assignment;
//! the output then reads the way a python reader writes it.
//!
//! The decision needs the enclosing function, which no single emit site can
//! see (the preamble and the body are emitted linearly), so this is a text
//! rule over the rendered lines, applied once at the program assembly point —
//! the same shape as `char_lit` (a shared rule the renderer only prints).
//!
//! What it does NOT touch, by decision:
//!
//! * `globals()[expr] = value` with a computed name (`__sh_store`) — that is a
//!   write to a namespace entry that only exists at run time.
//! * `globals().get("name", default)` — the maybe-unset channel; a plain read
//!   would raise `NameError` where the shell yields the default.
//! * `"name" in globals()` — the existence probe of the same channel.
//! * `globals().items()` — the export sweep has to enumerate the namespace.
//!
//! A name is left alone when declaring it would change meaning: it is a
//! parameter of the function (that is a `SyntaxError`), or the body binds it
//! locally (`for name in`, `as name`, `import name`, `del name`, a plain
//! `name = …`): then the `globals()` form was chosen precisely because a
//! plain assignment would be a local, and unifying the two would move data.

/// `globals()["name"]` / `globals()['name']` with a literal name.
///
/// Two alternatives instead of a backreference: the `regex` crate has no
/// `(?P=q)`, and the quote is presentational only.
const SUBSCRIPT: &str = concat!(
    r#"globals\(\)\s*\[\s*"(?P<d>[A-Za-z_][A-Za-z0-9_]*)"\s*\]"#,
    "|",
    r#"globals\(\)\s*\[\s*'(?P<s>[A-Za-z_][A-Za-z0-9_]*)'\s*\]"#,
);

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
    "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
    "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
    "try", "while", "with", "yield",
];

fn leading_spaces(s: &str) -> usize {
    s.bytes().take_while(|b| *b == b' ').count()
}

/// The code-only view of a line: a string literal becomes spaces.
///
/// Quote state carries across lines, so a line that ends inside a string is
/// not mistaken for code (a spawned `exec` source can hold any text).
fn mask_strings(line: &str, quote: &mut Option<char>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match *quote {
            Some(q) => {
                out.push(' ');
                if c == '\\' {
                    if it.next().is_some() {
                        out.push(' ');
                    }
                } else if c == q {
                    *quote = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    *quote = Some(c);
                    out.push(' ');
                } else {
                    out.push(c);
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Def(usize),
    Class,
}

/// Rewrite `globals()["x"] = v` into a declared global + a plain assignment.
///
/// Returns the input unchanged (a clone) when nothing qualifies.
pub fn declare_globals(lines: &[String]) -> Vec<String> {
    if !lines.iter().any(|l| l.contains("globals()[")) {
        return lines.to_vec();
    }
    // `Render::emit` accepts text with embedded newlines, so one element is not
    // necessarily one line; the enclosing-function rule needs real lines. The
    // caller joins the result with `\n`, which reproduces the same text.
    let flat: Vec<String> = lines
        .iter()
        .flat_map(|s| s.split('\n').map(str::to_string))
        .collect();
    let lines = &flat[..];
    let sub = regex::Regex::new(SUBSCRIPT).expect("static pattern");
    let header = regex::Regex::new(r"^(\s*)(?:async\s+)?def\s+(\w+)\s*\(").expect("static pattern");
    let class = regex::Regex::new(r"^(\s*)class\s+\w+").expect("static pattern");

    // Code-only view of every line, and the scope each line belongs to.
    let mut code: Vec<String> = Vec::with_capacity(lines.len());
    let mut quote: Option<char> = None;
    for l in lines {
        code.push(mask_strings(l, &mut quote));
    }
    let mut owner: Vec<Option<Scope>> = vec![None; lines.len()];
    let mut def_of_line: Vec<Option<usize>> = vec![None; lines.len()];
    let mut stack: Vec<(usize, Scope)> = Vec::new();
    let mut defs: Vec<(usize, usize, String)> = Vec::new(); // (line, indent, params)
    for (i, c) in code.iter().enumerate() {
        if c.trim().is_empty() {
            continue;
        }
        let ind = leading_spaces(c);
        while let Some((top, _)) = stack.last() {
            if ind <= *top {
                stack.pop();
            } else {
                break;
            }
        }
        if let Some(m) = header.captures(c) {
            let params = m.get(0).map(|m0| &c[m0.end()..]).unwrap_or("");
            let close = params.find(')').map(|k| &params[..k]).unwrap_or(params);
            defs.push((i, ind, close.to_string()));
            stack.push((ind, Scope::Def(defs.len() - 1)));
            owner[i] = stack
                .len()
                .checked_sub(2)
                .and_then(|k| stack.get(k))
                .map(|(_, s)| *s);
            continue;
        }
        if let Some(m) = class.captures(c) {
            stack.push((ind, Scope::Class));
            owner[i] = stack
                .len()
                .checked_sub(2)
                .and_then(|k| stack.get(k))
                .map(|(_, s)| *s);
            continue;
        }
        owner[i] = stack.last().map(|(_, s)| *s);
        if let Some(Scope::Def(d)) = owner[i] {
            def_of_line[i] = Some(d);
        }
    }

    // Candidate spans per line. Matched on the ORIGINAL line (the pattern
    // contains the quotes, which the code view blanks) and accepted only when
    // the code view shows `globals()` at the same offset — i.e. the call is
    // code, not text inside a string literal.
    let mut spans: Vec<Vec<(usize, usize, String)>> = vec![Vec::new(); lines.len()];
    for (i, c) in lines.iter().enumerate() {
        for m in sub.captures_iter(c) {
            let whole = m.get(0).expect("group 0");
            if !code[i][whole.start()..].starts_with("globals()") {
                continue;
            }
            let name = m
                .name("d")
                .or_else(|| m.name("s"))
                .expect("named group")
                .as_str()
                .to_string();
            if KEYWORDS.contains(&name.as_str()) {
                continue;
            }
            spans[i].push((whole.start(), whole.end(), name));
        }
    }
    if spans.iter().all(|v| v.is_empty()) {
        return flat;
    }

    // A name is safe in a function when the header does not take it as a
    // parameter and the body does not bind it any other way.
    let binds = |name: &str, body: &str| -> bool {
        let pats = [
            format!(r"\bfor\b[^:\n]*\b{name}\b[^:\n]*\bin\b"),
            format!(r"\bas\s+{name}\b"),
            format!(r"\bimport\s+[^\n]*\b{name}\b"),
            format!(r"\bdel\s+{name}\b"),
            // `(?!...)` is not available in the `regex` crate: a plain
            // assignment is `=` followed by anything but `=`.
            format!(r"(?m)\b{name}\s*=(?:[^=]|$)"),
            format!(r"\b{name}\s*(?:[+\-*/%&|^@]|//|\*\*|<<|>>)="),
        ];
        // A pattern that does not compile must fail loudly: a silent `false`
        // here would rewrite a name the guard exists to protect.
        pats.iter()
            .any(|p| regex::Regex::new(p).expect("static binding pattern").is_match(body))
    };

    let mut out = lines.to_vec();
    // Per def: names to declare, and whether each name is safe there.
    let mut declare: Vec<Vec<String>> = vec![Vec::new(); defs.len()];
    for (d, (hline, _ind, params)) in defs.iter().enumerate() {
        let mut safe: Vec<String> = Vec::new();
        // body = the lines this def owns, with the candidate spans blanked so
        // the store itself does not read as a plain assignment.
        let mut body = String::new();
        for i in 0..lines.len() {
            if def_of_line[i] != Some(d) {
                continue;
            }
            let mut c = code[i].clone();
            for (s, e, _) in &spans[i] {
                let mut blank = String::new();
                blank.push_str(&" ".repeat(e.saturating_sub(*s)));
                c.replace_range(*s..*e, &blank);
            }
            body.push_str(&c);
            body.push('\n');
        }
        // A `global name` the template already emits makes the plain form
        // safe by construction: the assignment is already a global write, so
        // the dict form is only a spelling. Such a name needs no new line.
        let already: Vec<String> = regex::Regex::new(r"(?m)^[ \t]*global[ \t]+([^\n]*)")
            .expect("static pattern")
            .captures_iter(&body)
            .flat_map(|c| {
                c.get(1)
                    .map(|g| {
                        g.as_str()
                            .split(',')
                            .map(|n| n.trim().to_string())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .collect();
        let mut seen: Vec<&str> = Vec::new();
        for i in 0..lines.len() {
            if def_of_line[i] != Some(d) {
                continue;
            }
            for (_, _, name) in &spans[i] {
                if seen.contains(&name.as_str()) {
                    continue;
                }
                seen.push(name);
                let word = regex::Regex::new(&format!(r"\b{}\b", regex::escape(name)))
                    .expect("escaped pattern");
                if word.is_match(params) {
                    continue;
                }
                if !already.contains(name) && binds(name, &body) {
                    continue;
                }
                safe.push(name.clone());
            }
        }
        safe.sort();
        safe.dedup();
        if !safe.is_empty() {
            declare[d] = safe.iter().filter(|n| !already.contains(n)).cloned().collect();
            // rewrite this def's own lines
            for i in 0..lines.len() {
                if def_of_line[i] != Some(d) || spans[i].is_empty() {
                    continue;
                }
                let mut line = out[i].clone();
                let mut mine: Vec<(usize, usize, String)> = spans[i]
                    .iter()
                    .filter(|(_, _, n)| safe.contains(n))
                    .cloned()
                    .collect();
                mine.sort_by_key(|(s, _, _)| *s);
                for (s, e, name) in mine.into_iter().rev() {
                    line.replace_range(s..e, &name);
                }
                out[i] = line;
            }
        }
    }
    // Module-level stores need no declaration: a plain assignment at module
    // level already writes the module namespace. Done BEFORE the insertions
    // below, which shift every line index after them.
    for i in 0..out.len() {
        if owner[i].is_some() || spans[i].is_empty() {
            continue;
        }
        let mut line = out[i].clone();
        let mut mine: Vec<(usize, usize, String)> = spans[i].clone();
        mine.sort_by_key(|(s, _, _)| *s);
        for (s, e, name) in mine.into_iter().rev() {
            line.replace_range(s..e, &name);
        }
        out[i] = line;
    }
    // Insert one `global …` per def, right after the header, in the body's
    // indentation.
    let mut insert_at: Vec<(usize, String)> = Vec::new();
    for (d, (hline, ind, _)) in defs.iter().enumerate() {
        if declare[d].is_empty() {
            continue;
        }
        let line = format!("{}global {}", " ".repeat(ind + 4), declare[d].join(", "));
        insert_at.push((*hline, line));
    }
    insert_at.sort_by_key(|(i, _)| *i);
    for (i, line) in insert_at.into_iter().rev() {
        out.insert(i + 1, line);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> String {
        let lines: Vec<String> = src.split('\n').map(|s| s.to_string()).collect();
        declare_globals(&lines).join("\n")
    }

    #[test]
    fn a_helper_store_becomes_a_declared_global() {
        let got = run("def __sh_cap(cmd):\n    __sh_se = __sh_bash(cmd, ())\n    globals()[\"__sh_rc\"] = __sh_se.code\n    return __sh_se");
        assert_eq!(
            got,
            "def __sh_cap(cmd):\n    global __sh_rc\n    __sh_se = __sh_bash(cmd, ())\n    __sh_rc = __sh_se.code\n    return __sh_se"
        );
    }

    #[test]
    fn names_are_sorted_and_one_line() {
        let got = run("def f():\n    globals()[\"b\"] = 1\n    globals()[\"a\"] = 2");
        assert_eq!(got, "def f():\n    global a, b\n    b = 1\n    a = 2");
    }

    #[test]
    fn a_module_level_store_needs_no_declaration() {
        let got = run("try:\n    x = 1\nexcept Exception:\n    globals()[\"rc\"] = 1");
        assert_eq!(got, "try:\n    x = 1\nexcept Exception:\n    rc = 1");
    }

    #[test]
    fn a_parameter_is_never_declared_global() {
        let src = "def f(__sh_rc):\n    globals()[\"__sh_rc\"] = 1";
        assert_eq!(run(src), src);
    }

    #[test]
    fn a_local_binding_keeps_the_dict_form() {
        for body in [
            "    for __sh_rc in (1, 2):\n        pass\n    globals()[\"__sh_rc\"] = 0",
            "    __sh_rc = 0\n    globals()[\"__sh_rc\"] = 1",
            "    with open(p) as __sh_rc:\n        pass\n    globals()[\"__sh_rc\"] = 0",
        ] {
            let src = format!("def f():\n{body}");
            assert_eq!(run(&src), src, "body: {body}");
        }
    }

    #[test]
    fn the_maybe_unset_channel_is_untouched() {
        let src = "def f():\n    v = globals().get(\"var\", \"\")\n    if \"var\" in globals():\n        pass";
        assert_eq!(run(src), src);
    }

    #[test]
    fn a_dynamic_name_is_untouched() {
        let src = "def __sh_store(p, v):\n    globals()[p] = v\n    globals()[_l[0]] = 1";
        assert_eq!(run(src), src);
    }

    #[test]
    fn a_string_literal_is_not_code() {
        let src = "def f():\n    code = \"globals()[\\\"x\\\"] = 1\"\n    return code";
        assert_eq!(run(src), src);
    }

    #[test]
    fn a_method_gets_the_declaration_at_its_own_indent() {
        let got = run("class C:\n    def m(self):\n        globals()[\"__sh_rc\"] = 3");
        assert_eq!(got, "class C:\n    def m(self):\n        global __sh_rc\n        __sh_rc = 3");
    }

    #[test]
    fn an_existing_global_line_is_not_repeated() {
        let got = run("def f():\n    global r\n    r = 0\n    globals()[\"r\"] = 1");
        assert_eq!(got, "def f():\n    global r\n    r = 0\n    r = 1");
    }

    #[test]
    fn an_element_with_embedded_newlines_is_split_first() {
        // `Render::emit` takes text with newlines; the scope walk must still
        // see the `def` line and the store as separate lines.
        let lines = vec!["def f():\n    globals()[\"x\"] = 1".to_string()];
        let got = declare_globals(&lines).join("\n");
        assert_eq!(got, "def f():\n    global x\n    x = 1");
    }

    #[test]
    fn a_method_is_not_mistaken_for_module_level() {
        let src = "class C:\n    def m(self):\n        globals()[\"__sh_rc\"] = 3";
        assert_ne!(run(src), "class C:\n    def m(self):\n        __sh_rc = 3");
    }
}
