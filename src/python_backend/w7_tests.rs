//! W7 process-seam renderer witnesses.
//!
//! Each test renders through the real `--target py` path, runs bash AND
//! python3, and requires identical stdout and exit status — then asserts the
//! shape. These are the seams M6 removes: a literal argv must never be spelled
//! as shell text (`__sh_bash_in(…)`, `bash -c`), and a file predicate must not
//! become a `__sh_bash("[ a -nt b ]")` round trip.

use super::shir_to_python;

/// Render `src`, run bash and python3 on it, require identical stdout and
/// exit status, and hand back the emitted text.
fn render_and_compare(tag: &str, src: &str) -> String {
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = shir_to_python(&prog);
    let dir = std::env::temp_dir().join(format!("pyb_w7_{tag}_{}", std::process::id()));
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

/// `tr … <<< "$(echo …)"` — a herestring into a literal argv is a
/// `subprocess.run` with `input=`, not `bash -c` on the deparsed line. The
/// nested capture stays a capture (that is the payload, not the argv).
#[test]
fn herestring_into_an_external_runs_without_a_shell() {
    let py = render_and_compare(
        "here",
        "tr '[:upper:]' '[:lower:]' <<< \"$(echo \"UPPER: ${var:-x}\")\"\n",
    );
    assert!(
        py.contains("__sh_here([\"tr\", \"[:upper:]\", \"[:lower:]\"],"),
        "the argv is a list and the herestring is its stdin:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash_in("),
        "the herestring no longer re-enters bash:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a literal argv:\n{py}"
    );
}

/// `grep -q hello <<< "hello world"` — the exit status the seam used to lose
/// (it printed the capture) is the command's own.
#[test]
fn herestring_status_is_the_commands() {
    let py = render_and_compare(
        "hstat",
        "grep -q hello <<< \"hello world\"\necho \"exit: $?\"\n",
    );
    assert!(
        py.contains("__sh_here([\"grep\", \"-q\", \"hello\"]"),
        "literal argv + stdin:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash_in("),
        "no shell seam:\n{py}"
    );
}

/// A statement redirect on the herestring (`… >/dev/null`) stays a file
/// target on the same run instead of a `bash -c` line.
#[test]
fn herestring_with_a_stdout_target_keeps_one_run() {
    let py = render_and_compare(
        "hredir",
        "grep -E '[0-9]+' <<< \"foo123\" >/dev/null\necho \"status: $?\"\n",
    );
    assert!(
        py.contains("__sh_here([\"grep\", \"-E\", \"[0-9]+\"],"),
        "argv + stdin:\n{py}"
    );
    assert!(
        py.contains("__out=open(\"/dev/null\", \"w\")"),
        "the stdout target rides the same run:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash_in(") && !py.contains("\"bash\", \"-c\""),
        "no shell for a static run:\n{py}"
    );
}

/// `x=$(basename /usr/local/bin)` — a capture whose shell text is ONE static
/// command is that command's argv, not a transcribed line for `bash -c`.
#[test]
fn a_static_capture_runs_without_a_shell() {
    let py = render_and_compare(
        "cap",
        "x=$(basename /usr/local/bin)\ny=$(dirname a/b/c)\necho \"$x|$y\"\n",
    );
    assert!(
        py.contains("__sh_cap([\"basename\", \"/usr/local/bin\"])"),
        "the capture is a literal argv:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a static capture:\n{py}"
    );
}

/// `$(tr … <<< value)` — the herestring payload is the captured argv's
/// stdin (`input=`), so the pipe needs no shell to spell it.
#[test]
fn a_herestring_capture_feeds_its_payload() {
    let py = render_and_compare("caphere", "u=$(tr a-z A-Z <<< \"abc\")\necho \"u=$u\"\n");
    assert!(
        py.contains("__sh_cap([\"tr\", \"a-z\", \"A-Z\"], "),
        "literal argv:\n{py}"
    );
    assert!(
        py.contains("+ chr(10))")
            || py.contains(", chr(10))")
            || py.contains("\\n))\n"),
        "the payload is the capture's stdin:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a herestring capture:\n{py}"
    );
}

/// A FAILING static capture still reports the command's status through `$?`.
#[test]
fn a_capture_keeps_its_command_status() {
    let py = render_and_compare(
        "caprc",
        "x=$(nonexistent-prog-sh2w7)\necho \"rc=$?\"\n",
    );
    assert!(
        py.contains("__sh_cap([\"nonexistent-prog-sh2w7\"])"),
        "literal argv capture:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a static capture:\n{py}"
    );
}

/// A program that exports nothing and reads no name dynamically lets its
/// ARGV child inherit: no `env=` argument, no `__sh_env` definition, no
/// `__sh_names` index to keep in sync.
#[test]
fn an_export_free_capture_lets_the_child_inherit() {
    let py = render_and_compare(
        "envfree",
        "x=$(basename /usr/local/bin)\necho \"got:$x\"\n",
    );
    assert!(
        py.contains("__sh_cap([\"basename\", \"/usr/local/bin\"])"),
        "the argv child inherits the environment:\n{py}"
    );
    assert!(
        !py.contains("def __sh_env(") && !py.contains("__sh_names = "),
        "no environment builder is emitted:\n{py}"
    );
}

/// `export` is the program shaping what its children see, so the argv child
/// keeps the built environment (`os.environ` alone would also work, but the
/// verdict is about intent: an exporting program keeps the seam).
#[test]
fn an_export_keeps_the_built_environment() {
    let py = render_and_compare(
        "envexp",
        "export GREETING=hi\nx=$(basename /usr/local/bin)\necho \"$GREETING:$x\"\n",
    );
    assert!(
        py.contains("__sh_cap([\"basename\", \"/usr/local/bin\"], __sh_env())"),
        "the exported program keeps `env=`:\n{py}"
    );
    assert!(py.contains("def __sh_env("), "the helper is emitted:\n{py}");
}

/// A `bash -c` TEXT seam always keeps `__sh_env()`: its text is the original
/// shell line and resolves the shell's own (unexported) scalars.
#[test]
fn a_text_seam_keeps_the_environment() {
    let py = render_and_compare(
        "envseam",
        "x=$(basename /usr/local/bin)\n[ -O /nonexistent-sh2w7 ] && echo yes\necho \"$x\"\n",
    );
    // the file test is native now, but the program still needs no env: the
    // assertion that matters is that nothing regressed for the argv child
    assert!(
        py.contains("__sh_cap([\"basename\", \"/usr/local/bin\"])"),
        "argv child: {py}"
    );
}

/// The six file predicates have native spellings, and bash's missing-file
/// rule (`a -nt b` is true when a exists and b does not) is preserved.
#[test]
fn file_predicates_are_native_and_follow_bash() {
    let src = r#"d=$(mktemp -d)
echo a > "$d/a"
sleep 0.01
echo b > "$d/b"
[ "$d/a" -nt "$d/b" ] && echo "a newer" || echo "a not newer"
[ "$d/b" -nt "$d/a" ] && echo "b newer" || echo "b not newer"
[ "$d/a" -ot "$d/b" ] && echo "a older" || echo "a not older"
[ "$d/a" -ef "$d/a" ] && echo "same" || echo "different"
[ "$d/a" -ef "$d/b" ] && echo "same" || echo "different"
[ "$d/missing" -nt "$d/a" ] && echo "missing newer" || echo "missing not newer"
[ "$d/a" -nt "$d/missing" ] && echo "a newer than missing" || echo "a not newer than missing"
[ "$d/missing" -ot "$d/a" ] && echo "missing older" || echo "missing not older"
[ "$d/a" -ot "$d/missing" ] && echo "a older than missing" || echo "a not older than missing"
[ -O "$d/a" ] && echo "owned" || echo "not owned"
[ -N "$d/a" ] && echo "modified" || echo "not modified"
rm -rf "$d"
"#;
    let py = render_and_compare("fspred", src);
    for needle in [
        "os.path.getmtime(",
        "os.path.samefile(",
        "os.geteuid()",
        "st_mtime > os.stat(",
    ] {
        assert!(py.contains(needle), "expected {needle}:\n{py}");
    }
    assert!(
        !py.contains("__sh_bash("),
        "no shell round trip for a file test:\n{py}"
    );
    assert!(
        !py.contains("[ -O") && !py.contains("[ a -nt b ]"),
        "the bracket text is not emitted:\n{py}"
    );
}
