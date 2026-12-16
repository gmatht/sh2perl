//! Independent M6a/M6b shape verifier (mirrors w7_tests::render(), but as a
//! separate file so it is clearly a distinct check). Render each witness
//! through the real parser→IR→python path and assert the exact spellings plus
//! the absence of the seams the plan removes. No bash/python3 fork — the
//! bash==python3 equivalence is already enforced by w7_tests (which run both).

use super::shir_to_python;
use crate::shir::ast_to_ir;
use crate::Parser;

fn render(src: &str) -> String {
    let mut p = Parser::new(src);
    let cmds = p.parse().expect("parse");
    shir_to_python(&ast_to_ir(&cmds))
}

fn ok(cond: bool, tag: &str, detail: &str) {
    if !cond {
        panic!("FAIL {tag}: {detail}");
    }
}

#[test]
fn m6a_herestring_witnesses_render_via_sh_here_without_a_shell() {
    // 063_18_complex_here_string: tr … <<< "$(echo …)"
    let py = render("tr '[:upper:]' '[:lower:]' <<< \"$(echo \"UPPER: ${var:-x}\")\"\n");
    ok(py.contains("__sh_here([\"tr\", \"[:upper:]\", \"[:lower:]\"],"),
        "063_18_complex_here_string", "missing __sh_here(argv) call");
    ok(!py.contains("__sh_bash_in("), "063_18_complex_here_string", "unexpected __sh_bash_in");
    ok(!py.contains("\"bash\", \"-c\""), "063_18_complex_here_string", "unexpected bash -c");

    // parse-herestring: grep -q hello <<< "hello world"
    let py = render("grep -q hello <<< \"hello world\"\necho \"exit: $?\"\n");
    ok(py.contains("__sh_here([\"grep\", \"-q\", \"hello\"]"),
        "parse-herestring", "missing __sh_here(argv) call");
    ok(!py.contains("__sh_bash_in("), "parse-herestring", "unexpected __sh_bash_in");

    // 063_18_redirect_here_string: cat >/dev/null <<< "hello world"
    let py = render("cat >/dev/null <<< \"hello world\"\n");
    ok(py.contains("__sh_here([\"cat\"]"), "063_18_redirect_here_string", "missing __sh_here call");
    ok(py.contains("__out=open(\"/dev/null\", \"w\")"), "063_18_redirect_here_string",
        "missing stdout file target on the same run");
    ok(!py.contains("__sh_bash_in("), "063_18_redirect_here_string", "unexpected __sh_bash_in");
    ok(!py.contains("\"bash\", \"-c\""), "063_18_redirect_here_string", "unexpected bash -c");
}

#[test]
fn m6b_exec_argv_predicates_render_natively_for_literal_operands() {
    // `test a -nt b` etc. — literal operands render as os.path.exists("a"),
    // not os.path.exists(str("a")) and not a __sh_bash round trip.
    let py = render("test a -nt b\ntest a -ot b\ntest a -ef b\nexit 0\n");
    ok(py.contains("(os.path.exists(\"a\") and (not os.path.exists(\"b\") or os.path.getmtime(\"a\") > os.path.getmtime(\"b\")))"),
        "test a -nt b", "missing native spelling");
    ok(py.contains("(os.path.exists(\"b\") and (not os.path.exists(\"a\") or os.path.getmtime(\"a\") < os.path.getmtime(\"b\")))"),
        "test a -ot b", "missing native spelling");
    ok(py.contains("(os.path.exists(\"a\") and os.path.exists(\"b\") and os.path.samefile(\"a\", \"b\"))"),
        "test a -ef b", "missing native spelling");
    ok(!py.contains("__sh_bash("), "test a -nt/ot/ef b", "unexpected __sh_bash");
    ok(!py.contains("__sh_exec([\"test\""), "test a -nt/ot/ef b", "unexpected /usr/bin/test exec");
    ok(!py.contains("[\"test\", \"a\", \"-nt\", \"b\"]"), "test a -nt/ot/ef b", "unexpected test argv fork");
}

#[test]
fn m6b_bracket_six_predicates_render_natively() {
    let py = render("[ a -nt b ]\n[ a -ot b ]\n[ a -ef b ]\n[ -O a ]\n[ -G a ]\n[ -N a ]\n");
    ok(py.contains("(os.path.exists(\"a\") and (not os.path.exists(\"b\") or os.path.getmtime(\"a\") > os.path.getmtime(\"b\")))"),
        "[ a -nt b ]", "missing native spelling");
    ok(py.contains("(os.path.exists(\"b\") and (not os.path.exists(\"a\") or os.path.getmtime(\"a\") < os.path.getmtime(\"b\")))"),
        "[ a -ot b ]", "missing native spelling");
    ok(py.contains("(os.path.exists(\"a\") and os.path.exists(\"b\") and os.path.samefile(\"a\", \"b\"))"),
        "[ a -ef b ]", "missing native spelling");
    ok(py.contains("(os.path.exists(\"a\") and os.stat(\"a\").st_uid == os.geteuid())"),
        "[ -O a ]", "missing native spelling");
    ok(py.contains("(os.path.exists(\"a\") and os.stat(\"a\").st_gid == os.getegid())"),
        "[ -G a ]", "missing native spelling");
    ok(py.contains("(os.path.exists(\"a\") and (s := os.stat(\"a\")).st_mtime > s.st_atime)"),
        "[ -N a ]", "missing native spelling");
    ok(!py.contains("__sh_bash("), "bracket six", "unexpected __sh_bash");
    ok(!py.contains("[ a -nt b ]"), "bracket six", "bracket text survived");
    ok(!py.contains("[ -O a ]"), "bracket six", "bracket text survived");
    ok(!py.contains("[ -N a ]"), "bracket six", "bracket text survived");
    // every getmtime/stat read is behind an existence guard (bash's missing-file rule)
    for line in py.lines().filter(|l| l.contains("os.path.getmtime(")) {
        assert!(line.contains("os.path.exists("), "unguarded getmtime: {line}");
    }
    for line in py.lines().filter(|l| l.contains("os.stat(")) {
        assert!(line.contains("os.path.exists("), "unguarded stat: {line}");
    }
}
