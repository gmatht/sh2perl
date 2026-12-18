//! Diagnostic probe for the M6b fs-predicate seam.
//! Prints, for the literal `[ -nt /a/b ]` / `[ -ot /a/b ]` / `[ -ef /a/b ]`
//! body forms and two comparative shapes, the real stored
//! `TestExpression.expression` string, the `test_tokens` output/count, and the
//! `test_render` Some/None. No causation assertions beyond what the printed
//! values show. No commit/push/PR/merge for this probe.

use std::fmt::Write;

fn main() {
    let mut out = String::new();

    probe_binary(&mut out, &[(" -nt ", "/a/b"), (" -ot ", "/a/b"), (" -ef ", "/a/b")]);
    probe_binary(&mut out, &[(" -nt ", "/a /b"), (" -ot ", "/a /b"), (" -ef ", "/a /b")]);
    probe_dbl(&mut out, &[" -nt ", "/a/b"]);
    probe_dbl(&mut out, &[" -ot ", "/a/b"]);
    probe_dbl(&mut out, &[" -ef ", "/a/b"]);

    print!("{}", out);
}

fn probe_binary(out: &mut String, forms: &[(&str, &str)]) {
    for (op, lhs) in forms {
        let rhs = "/a/b";
        let src = format!("if [ {op} {lhs} {rhs} ]; then echo newer; else echo not_newer; fi\n");
        probe_one(out, &src);
    }
}

fn probe_dbl(out: &mut String, op: &[&str]) {
    for op in op {
        let lhs = "/a/b";
        let rhs = "/a/b";
        let src = format!("if [[ {op} {lhs} {rhs} ]]; then echo newer; else echo not_newer; fi\n");
        probe_one(out, &src);
    }
}

fn probe_one(out: &mut String, src: &str) {
    let cmds = crate::Parser::new(src).parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = crate::python_backend::shir_to_python(&prog);

    let te = cmds
        .iter()
        .find_map(|c| match c { crate::ast::Command::TestExpression(t) => Some(t.expression.clone()), _ => None });
    let te_str = te.as_deref().unwrap_or("(no TestExpression found)");

    let toks = crate::python_backend::Render::test_tokens(te_str);
    let render = {
        let mut r = crate::python_backend::Render::default();
        r.test_render(te_str, false)
    };

    let render_txt = match render {
        Some(r) => format!("Some({})", r),
        None => "None".to_string(),
    };

    let mut block = String::new();
    writeln!(block, "=== probe one source ===").unwrap();
    writeln!(block, "{src}").unwrap();
    writeln!(block, "--- stored TestExpression.expression ---").unwrap();
    writeln!(block, "{te_str}").unwrap();
    writeln!(block, "--- test_tokens ---").unwrap();
    writeln!(block, "{:?}  (count={})", toks, toks.len()).unwrap();
    writeln!(block, "--- test_render ---").unwrap();
    writeln!(block, "{render_txt}").unwrap();
    writeln!(block, "--- shir_to_python contains __sh_bash( ---").unwrap();
    writeln!(block, "{}", py.contains("__sh_bash(")).unwrap();

    out.push_str(&block);
}
