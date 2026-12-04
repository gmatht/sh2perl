//! W6 container/loop-form renderer witnesses.
//!
//! Each test renders a small program through the real `--target py` path,
//! runs it under `python3` AND `bash`, and requires identical stdout and exit
//! status — the shapes below are idiom changes, not new semantics, so the
//! only admissible failure mode is a rendering that still executes like bash.

use super::shir_to_python;

/// Render `src`, run bash and python3 on it, require identical stdout and
/// exit status, and hand back the emitted text for the shape asserts.
fn render_and_compare(tag: &str, src: &str) -> String {
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = shir_to_python(&prog);
    let dir = std::env::temp_dir().join(format!("pyb_w6_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let sh_path = dir.join("t.sh");
    let py_path = dir.join("t.py");
    std::fs::write(&sh_path, src).expect("write sh");
    std::fs::write(&py_path, &py).expect("write py");
    let sh = std::process::Command::new("bash")
        .arg(&sh_path)
        .output()
        .expect("run bash");
    let got = std::process::Command::new("python3")
        .arg(&py_path)
        .output()
        .expect("run python3");
    assert_eq!(
        String::from_utf8_lossy(&got.stdout),
        String::from_utf8_lossy(&sh.stdout),
        "stdout differs; python stderr:\n{}\n--- py ---\n{py}",
        String::from_utf8_lossy(&got.stderr)
    );
    assert_eq!(
        got.status.code(),
        sh.status.code(),
        "exit status differs; python stderr:\n{}",
        String::from_utf8_lossy(&got.stderr)
    );
    py
}

/// `a=(x y)` is a list literal, `a+=(v)` on a name the shared
/// `list_only_names` verdict covers is `.append`/`.extend`, and a name the
/// shell ALSO assigns as a string keeps the `__sh_arr_add` helper.
#[test]
fn array_build_uses_list_idioms() {
    let py = render_and_compare(
        "arr",
        r#"a=(one two)
a+=(three)
a+=(four five)
echo "${#a[@]} ${a[1]} ${a[3]} ${a[4]}"
z+=(p q)
z="plain"
echo "$z"
"#,
    );
    assert!(
        py.contains(r#"a = ["one", "two"]"#),
        "a bulk define is a list literal:\n{py}"
    );
    assert!(
        py.contains(r#"a.append("three")"#),
        "a one-item grow is append:\n{py}"
    );
    assert!(
        py.contains(r#"a.extend(["four", "five"])"#),
        "a multi-item grow is extend:\n{py}"
    );
    assert!(
        py.contains("__sh_arr_add(z, "),
        "z is also written as a string, so it keeps the helper:\n{py}"
    );
    assert!(
        !py.contains("z.append"),
        "a scalar write vetoes the native grow:\n{py}"
    );
}

/// `while read … done < F` is a python `for` over the lines source; the
/// iterator/`next()`/`StopIteration` scaffold is gone.
#[test]
fn read_loop_is_a_for_over_lines() {
    let py = render_and_compare(
        "read",
        r#"f=/tmp/py_w6_read_$$
printf 'one\ntwo\n' > "$f"
while read -r line; do echo "[$line]"; done < "$f"
rm -f "$f"
"#,
    );
    assert!(
        py.contains("for __sh_line in __sh_read_lines("),
        "a line loop is a for over its source:\n{py}"
    );
    assert!(
        !py.contains("__sh_stdin_iter"),
        "no manual iterator scaffold:\n{py}"
    );
}

/// `cat FILE` lowers to the shared `ForEachLine` node; the python renderer
/// streams it natively instead of dropping the statement as a TODO.
#[test]
fn cat_file_streams_as_a_for() {
    let py = render_and_compare(
        "cat",
        "printf 'x\\ny\\n' > /tmp/py_w6_cat_test.txt\ncat /tmp/py_w6_cat_test.txt\nrm -f /tmp/py_w6_cat_test.txt\n",
    );
    assert!(
        py.contains(r#"for __cat_line1 in __sh_read_lines("/tmp/py_w6_cat_test.txt"):"#),
        "cat is a for over the file's lines:\n{py}"
    );
    assert!(
        !py.contains("TODO(unsupported): stmt Ext"),
        "the statement is rendered, not dropped:\n{py}"
    );
}
