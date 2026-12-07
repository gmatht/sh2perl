//! The word-splitting assumption, pinned with adversarial values.
//!
//! The frontend hands the renderer a variable read as ONE word: `cat $f` and
//! `cat "$f"` both render `["cat", f]` (an unquoted expansion is not split,
//! and a word that holds a glob pattern is not re-globbed). M6h made
//! `run_spec` depend on that same spelling for `2>`/`||` runs, so the
//! assumption now covers more emitted code than before. Nothing in the corpus
//! exercises it: every `"$var"` there holds a path without a space or a `*`.
//!
//! These fixtures therefore do two different jobs:
//!
//! - a QUOTED word must agree with bash exactly (that is the case the corpus
//!   already relies on, now with values that would catch a change), and
//! - an UNQUOTED word diverges from bash by design of the model (no field
//!   splitting, no pathname expansion). Those tests assert the CURRENT,
//!   WRONG output and name bash's answer beside it. They are
//!   characterization tests, not approvals: a fix flips them deliberately,
//!   and an accidental change in either direction is a red.
//!
//! The `2>` shape is checked against the plain capture it must agree with, so
//! M6h cannot quietly introduce a *second* word rule.

use super::shir_to_python;

/// Render `src`, run bash and python3 on it in a private directory, and hand
/// back (bash stdout, python stdout, python source).
fn run_case(tag: &str, src: &str) -> (String, String, String) {
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = shir_to_python(&prog);
    let dir = std::env::temp_dir().join(format!("pyb_ws_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let sh_path = dir.join("t.sh");
    let py_path = dir.join("t.py");
    std::fs::write(&sh_path, src).expect("write sh");
    std::fs::write(&py_path, &py).expect("write py");
    let sh = std::process::Command::new("bash")
        .arg(&sh_path)
        .current_dir(&dir)
        .output()
        .expect("run bash");
    let got = std::process::Command::new("python3")
        .arg(&py_path)
        .current_dir(&dir)
        .output()
        .expect("run python3");
    (
        String::from_utf8_lossy(&sh.stdout).to_string(),
        String::from_utf8_lossy(&got.stdout).to_string(),
        py,
    )
}

/// A script that makes two real files and a value that names BOTH of them with
/// a space between, plus the `[%s]` spelling that shows how many words a
/// consumer received (one `[… /a.txt /b.txt]`, or two `[…a.txt][…b.txt]`).
fn two_files(d: &str) -> String {
    format!(
        "d={d}\n\
         mkdir -p \"$d\"\n\
         printf 'A\\n' > \"$d/a.txt\"\n\
         printf 'B\\n' > \"$d/b.txt\"\n\
         f=\"$d/a.txt $d/b.txt\"\n"
    )
}

#[test]
fn a_quoted_value_is_one_word_in_both_languages() {
    // The case the corpus relies on: one word, kept whole.
    let dir = std::env::temp_dir().join(format!("pyb_ws_q_{}", std::process::id()));
    let d = dir.display().to_string();
    let (bash, py, src) = run_case(
        "quoted",
        &format!("{}printf \"[%s]\" \"$f\"; echo", two_files(&d)),
    );
    assert_eq!(bash, py, "a quoted value must agree with bash:\n{src}");
    assert_eq!(py, format!("[{d}/a.txt {d}/b.txt]\n"));
    // … and a fully quoted pattern is a path, not a set of names.
    let (bash, py, src) = run_case(
        "quoted_glob",
        &format!("{}printf \"[%s]\" \"$d/*.txt\"; echo", two_files(&d)),
    );
    assert_eq!(bash, py, "a quoted pattern must agree with bash:\n{src}");
    assert_eq!(py, format!("[{d}/*.txt]\n"));
}

#[test]
fn an_unquoted_value_is_known_NOT_to_split() {
    // bash splits on IFS: TWO words reach printf. The model passes ONE.
    // KNOWN LIMITATION (pinned, not approved): no field splitting for an
    // expansion, so every consumer of `$f` sees a single word.
    let dir = std::env::temp_dir().join(format!("pyb_ws_u_{}", std::process::id()));
    let d = dir.display().to_string();
    let (bash, py, src) = run_case(
        "unquoted",
        &format!("{}printf \"[%s]\" $f; echo", two_files(&d)),
    );
    assert_eq!(
        bash,
        format!("[{d}/a.txt][{d}/b.txt]\n"),
        "bash splits the unquoted value:\n{src}"
    );
    assert_eq!(
        py,
        format!("[{d}/a.txt {d}/b.txt]\n"),
        "the model keeps it as one word (known limitation):\n{src}"
    );
}

#[test]
fn an_unquoted_glob_is_known_NOT_to_expand() {
    // bash expands the pattern to both files; the model hands the literal
    // `*.txt` path to the program, which then finds nothing.
    let dir = std::env::temp_dir().join(format!("pyb_ws_g_{}", std::process::id()));
    let d = dir.display().to_string();
    let (bash, py, src) = run_case(
        "glob",
        &format!("{}printf \"[%s]\" $d/*.txt; echo", two_files(&d)),
    );
    assert_eq!(
        bash,
        format!("[{d}/a.txt][{d}/b.txt]\n"),
        "bash expands the unquoted pattern:\n{src}"
    );
    assert_eq!(
        py,
        format!("[{d}/*.txt]\n"),
        "the model keeps the literal pattern (known limitation):\n{src}"
    );
    // The same holds when only the TAIL is unquoted (`"$d"/*.txt`): bash
    // still globs, the model still does not.
    let (bash, py, src) = run_case(
        "glob_tail",
        &format!("{}printf \"[%s]\" \"$d\"/*.txt; echo", two_files(&d)),
    );
    assert_eq!(bash, format!("[{d}/a.txt][{d}/b.txt]\n"));
    assert_eq!(
        py,
        format!("[{d}/*.txt]\n"),
        "a partially quoted pattern is not expanded either:\n{src}"
    );
}

#[test]
fn the_redirect_shape_has_the_SAME_word_rule_as_a_plain_capture() {
    // M6h turned `$(cat $f 2>/dev/null)` into a native run; it must not have
    // introduced a second word rule. The two spellings must render the same
    // python argv and produce the same python stdout, so the only difference
    // from bash is the one already pinned above.
    let dir = std::env::temp_dir().join(format!("pyb_ws_r_{}", std::process::id()));
    let d = dir.display().to_string();
    let tail = "x=$(cat $f); printf \"plain=[%s]\" \"$x\"\n\
                y=$(cat $f 2>/dev/null); printf \"redir=[%s]\" \"$y\"\n";
    let (bash, py, src) = run_case("redir", &format!("{}{tail}", two_files(&d)));
    assert!(
        src.contains("__sh_cap_fd([\"cat\", f]"),
        "the redirected run takes the value word:\n{src}"
    );
    // bash reads BOTH files in each spelling; the model reads neither
    // (one word, no such file), so both captures are empty.
    assert_eq!(bash, "plain=[A\nB]redir=[A\nB]");
    assert_eq!(py, "plain=[]redir=[]");
}

#[test]
fn a_quoted_value_with_a_redirect_agrees_with_bash() {
    // The safe half of the same cut: quoting is what the corpus writes, and
    // it is exact — including the status a `||` sees.
    let dir = std::env::temp_dir().join(format!("pyb_ws_qr_{}", std::process::id()));
    let d = dir.display().to_string();
    let (bash, py, src) = run_case(
        "quoted_redir",
        &format!(
            "{0}\
             x=$(cat \"$d/a.txt\" 2>/dev/null || echo fallback)\n\
             y=$(cat \"$d/missing\" 2>/dev/null || echo fallback)\n\
             printf \"x=[%s] y=[%s]\" \"$x\" \"$y\"\n",
            two_files(&d)
        ),
    );
    assert_eq!(bash, py, "a quoted value with `2>`/`||` must agree:\n{src}");
    assert_eq!(py, "x=[A] y=[fallback]");
}
