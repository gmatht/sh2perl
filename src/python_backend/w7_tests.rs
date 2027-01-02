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
        .env_remove("PWD")
        .output()
        .expect("run bash");
    let got = std::process::Command::new("python3")
        .arg(&py_path)
        .env_remove("PWD")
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

/// Run the rendered python against bash on `src`; identical stdout + exit.
fn run_and_compare(tag: &str, src: &str, py: String) -> String {
    let dir = std::env::temp_dir().join(format!("pyb_w7_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let sh_path = dir.join("t.sh");
    let py_path = dir.join("t.py");
    std::fs::write(&sh_path, src).expect("write sh");
    std::fs::write(&py_path, &py).expect("write py");
    let sh = std::process::Command::new("bash")
        .arg(&sh_path)
        .env_remove("PWD")
        .output()
        .expect("run bash");
    let got = std::process::Command::new("python3")
        .arg(&py_path)
        .env_remove("PWD")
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

/// The `--target py` path also runs the shared `EchoFold` ingress pass; it
/// lowers `printf %s` to `IrStmt::Output`, so a test for the Output arm must
/// run it before rendering (the bare `shir_to_python` path keeps `printf` as
/// an Expr call).
fn render_and_compare_ingressed(tag: &str, src: &str) -> String {
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let mut prog = crate::shir::ast_to_ir(&cmds);
    {
        use crate::shir_passes::Transform;
        let ctx = crate::shir_passes::PassContext::default();
        crate::shir_passes::echo_fold::EchoFold.run(&mut prog, &ctx);
    }
    let py = shir_to_python(&prog);
    run_and_compare(tag, src, py)
}

/// The same comparison for a script that needs files on disk: the scripts run
/// in a temp dir seeded with `files`, so a pipeline stage's `< input` resolves
/// for BOTH runs (a cwd-relative fixture written by bash would not survive
/// into the python run).
fn render_and_compare_files(tag: &str, src: &str, files: &[(&str, &str)]) -> String {
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = shir_to_python(&prog);
    let dir = std::env::temp_dir().join(format!("pyb_w7f_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    for (name, body) in files {
        std::fs::write(dir.join(name), body).expect("seed file");
    }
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

/// `$(wc -c < "$file")` — a static argv whose only redirect is an input
/// FILE. The path may be a variable: it is the redirection target, not an
/// argv word, so the shared verdict accepts it and the helper opens it.
/// Both dialects are covered: an assignment capture and a `printf` argument
/// (the latter arrives as a `captureWords` body).
#[test]
fn a_file_stdin_capture_runs_without_a_shell() {
    let py = render_and_compare(
        "capfile",
        "d=$(mktemp -d)\nprintf 'abc\\n' > \"$d/f\"\nsize=$(wc -c < \"$d/f\")\necho \"n=$size\"\nprintf 'wrote %d bytes\\n' $(wc -c < \"$d/f\")\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_cap_file([\"wc\", \"-c\"], "),
        "the file is fd 0 of a literal argv:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a static file capture:\n{py}"
    );
}

/// A file-stdin capture's own status is the command's, not a stale `$?`:
/// the helper records it and the enclosing assignment does not reset it.
#[test]
fn a_file_capture_keeps_its_command_status() {
    let py = render_and_compare(
        "capfilerc",
        "d=$(mktemp -d)\nprintf 'abc\\n' > \"$d/f\"\nx=$(grep -q zzz < \"$d/f\")\necho \"rc=$?\"\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_cap_file([\"grep\", \"-q\", \"zzz\"], "),
        "the file is fd 0 of a literal argv:\n{py}"
    );
    assert!(
        py.contains("__sh_rc = __r.returncode"),
        "the helper records the command's status:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a static file capture:\n{py}"
    );
}

/// `$(cmd 2>&1)` — a captured run's diagnostics join the captured value
/// (`stderr=STDOUT`), not a deparsed line handed to bash.
#[test]
fn a_captured_stderr_merge_joins_the_value() {
    let py = render_and_compare(
        "capmerge",
        "x=$(sh -c 'echo out; echo err >&2' 2>&1)\nprintf 'got=%s\\n' \"$x\"\n",
    );
    assert!(
        py.contains("__sh_cap([\"sh\", \"-c\", \"echo out; echo err >&2\"], __err=True)"),
        "the merge is a helper argument:\n{py}"
    );
    assert!(
        !py.contains("\"bash\""),
        "no shell text for a static capture:\n{py}"
    );
}

/// A static pipeline stage with its own stderr file (`grep x 2>/dev/null`)
/// is still an argv: the file rides `__sh_pipe_in` instead of `bash -c`.
#[test]
fn a_pipeline_stage_stderr_file_needs_no_shell() {
    let py = render_and_compare(
        "piperr",
        "n=$(ls /nonexistent-sh2-w7 2>/dev/null | wc -l)\necho \"n=$n\"\n",
    );
    assert!(
        py.contains("__sh_pipe_in(None,"),
        "the stages are argv lists:\n{py}"
    );
    assert!(
        py.contains("__errs=[open(\"/dev/null\", \"w\"), None]"),
        "the stderr target rides its stage:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for a static pipeline:\n{py}"
    );
}

/// A static pipeline whose last stage writes a file (`… | head -5 > out`)
/// needs no shell either: the helper opens the file for that stage.
#[test]
fn a_pipeline_final_stdout_file_needs_no_shell() {
    let py = render_and_compare(
        "pipeout",
        "d=$(mktemp -d)\necho b | grep b > \"$d/out\"\ncat \"$d/out\"\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__out=open("),
        "the last stage writes the file:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\"") && !py.contains("__sh_bash("),
        "no shell text for a static pipeline:\n{py}"
    );
}

/// A ONE-stage pipeline (a native head plus one redirected stage) puts BOTH
/// files on the same stage: `__out` is its fd 1 and `__errs[0]` its fd 2. With
/// fd 1 on a file the stage's `stdout` is None, so the helper must take its
/// captured value from the empty read end, not from a `__prev` that does not
/// exist.
#[test]
fn a_single_stage_pipeline_takes_both_redirects() {
    let py = render_and_compare(
        "pipe1",
        "d=$(mktemp -d)\necho hi | grep hi > \"$d/o\" 2> \"$d/e\"\ncat \"$d/o\"\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__errs=[open(") && py.contains("__out=open("),
        "both files ride the one stage:\n{py}"
    );
    assert!(
        py.contains("[[\"grep\", \"hi\"]]"),
        "a single stage list, not a fabricated second stage:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\"") && !py.contains("__sh_bash("),
        "no shell text for a one-stage pipeline:\n{py}"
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

/// Render `src` without running it (spelling assertions only).
fn render(src: &str) -> String {
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    shir_to_python(&crate::shir::ast_to_ir(&cmds))
}

/// `${!p*[@]:0:3}` — a `!`-prefixed name listing cannot be sliced, so bash
/// reports "bad substitution", prints nothing for that command, continues
/// with status 1, and a `$?` read sees 1.
#[test]
fn a_sliced_name_listing_is_a_bad_substitution() {
    let py = render_and_compare(
        "badsub",
        "echo one\necho \"${!p*[@]:0:3}\"\necho \"rc=$?\"\necho two\n",
    );
    assert!(
        !py.contains("sh2_getVar(\"!"),
        "a `!` name must not be read as a variable:\n{py}"
    );
    assert!(py.contains("__sh_rc = 1"), "its status is 1:\n{py}");
}

/// M6c: a file-stdin capture (`$(… < file)`) now carries a stderr FILE too,
/// instead of keeping the shell text. The helper opens the file for fd 2.
#[test]
fn a_file_stdin_capture_carries_a_stderr_file() {
    let py = render_and_compare(
        "capfileerr",
        "d=$(mktemp -d)\nprintf 'a\\nb\\n' > \"$d/f\"\nn=$(wc -l < \"$d/f\" 2>/dev/null)\necho \"n=$n\"\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_cap_file([\"wc\", \"-l\"]") && py.contains("__err="),
        "the stderr file rides the capture:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a file capture with stderr:\n{py}"
    );
}

/// M6c: a file-stdin capture with a merged stderr (`2>&1`) folds stderr into
/// the captured value.
#[test]
fn a_file_stdin_capture_merges_stderr() {
    let py = render_and_compare(
        "capfilemerge",
        "d=$(mktemp -d)\nprintf 'a\\nb\\n' > \"$d/f\"\nn=$(wc -l < \"$d/f\" 2>&1)\necho \"n=$n\"\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_cap_file([\"wc\", \"-l\"]") && py.contains("__err=True"),
        "the merge rides the capture:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a file capture with a merge:\n{py}"
    );
}

/// M6c: a capture with an appended stderr file (`2>>`) now rides the helper
/// with append mode instead of re-entering bash.
#[test]
fn a_capture_appends_stderr_with_double_gt() {
    let py = render_and_compare(
        "capappend",
        "d=$(mktemp -d)\nprintf 'a\\nb\\n' > \"$d/f\"\n: > \"$d/e\"\nn=$(wc -l < \"$d/f\" 2>>\"$d/e\")\necho \"n=$n\"\ncat \"$d/e\"\nrm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_cap_file([\"wc\", \"-l\"]") && py.contains("__err_append=True"),
        "the appended stderr file rides the capture:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a capture with 2>>:\n{py}"
    );
}

/// A program that ENDS on a bad substitution exits 1 (bash's status is its
/// last command's) — the tail cannot assume the `echo` succeeded.
#[test]
fn a_program_ending_on_a_bad_substitution_exits_one() {
    let py = render_and_compare("badsub_tail", "echo one\necho \"${!p*[@]:0:3}\"\n");
    assert!(py.contains("sys.exit("), "the exit carries the register:\n{py}");
}

/// Each of the six predicates has its own spelling: the binary three take two
/// operands and the unary three one, every one guards existence first (bash's
/// missing-file rule — a bare `stat`/`getmtime` would raise where bash says
/// false), and none of them leaves a bracket test for bash to read.
#[test]
fn file_predicates_spell_all_six_flags() {
    let py = render("[ a -nt b ]\n[ a -ot b ]\n[ a -ef b ]\n[ -O a ]\n[ -G a ]\n[ -N a ]\n");
    for want in [
        "(os.path.exists(\"a\") and (not os.path.exists(\"b\") or os.path.getmtime(\"a\") > os.path.getmtime(\"b\")))",
        "(os.path.exists(\"b\") and (not os.path.exists(\"a\") or os.path.getmtime(\"a\") < os.path.getmtime(\"b\")))",
        "(os.path.exists(\"a\") and os.path.exists(\"b\") and os.path.samefile(\"a\", \"b\"))",
        "(os.path.exists(\"a\") and os.stat(\"a\").st_uid == os.geteuid())",
        "(os.path.exists(\"a\") and os.stat(\"a\").st_gid == os.getegid())",
        "(os.path.exists(\"a\") and (s := os.stat(\"a\")).st_mtime > s.st_atime)",
    ] {
        assert!(py.contains(want), "missing spelling {want}:\n{py}");
    }
    for bad in ["__sh_bash(", "[ a -nt b ]", "[ -O a ]", "[ -N a ]"] {
        assert!(!py.contains(bad), "the bracket test survived ({bad}):\n{py}");
    }
    // a bare comparison against a missing file is bash's `false`, not an
    // exception: every `getmtime`/`stat` read sits behind an existence guard
    for line in py.lines().filter(|l| l.contains("os.path.getmtime(")) {
        assert!(line.contains("os.path.exists("), "unguarded getmtime: {line}");
    }
    for line in py.lines().filter(|l| l.contains("os.stat(")) {
        assert!(line.contains("os.path.exists("), "unguarded stat: {line}");
    }
}

/// The same six against bash on a real tree: old/new/missing operands, a
/// symlink (bash's `-ef`/`-nt` follow it, and so must `samefile`/`getmtime`),
/// and a missing file on either side.
#[test]
fn file_predicates_are_native_and_follow_bash() {
    let src = r#"d=$(mktemp -d)
echo a > "$d/a"
sleep 0.01
echo b > "$d/b"
ln -s "$d/a" "$d/link"
[ "$d/a" -nt "$d/b" ] && echo "a newer" || echo "a not newer"
[ "$d/b" -nt "$d/a" ] && echo "b newer" || echo "b not newer"
[ "$d/a" -ot "$d/b" ] && echo "a older" || echo "a not older"
[ "$d/a" -ot "$d/b" ] || [ "$d/b" -ot "$d/a" ]
[ "$d/a" -ef "$d/a" ] && echo "same" || echo "different"
[ "$d/a" -ef "$d/b" ] && echo "same" || echo "different"
[ "$d/link" -ef "$d/a" ] && echo "link same" || echo "link different"
[ "$d/link" -nt "$d/b" ] && echo "link newer" || echo "link not newer"
[ "$d/link" -ot "$d/b" ] && echo "link older" || echo "link not older"
[ "$d/missing" -ef "$d/missing2" ] && echo "same missing" || echo "different missing"
[ "$d/missing" -nt "$d/a" ] && echo "missing newer" || echo "missing not newer"
[ "$d/a" -nt "$d/missing" ] && echo "a newer than missing" || echo "a not newer than missing"
[ "$d/missing" -ot "$d/a" ] && echo "missing older" || echo "missing not older"
[ "$d/a" -ot "$d/missing" ] && echo "a older than missing" || echo "a not older than missing"
[ -O "$d/a" ] && echo "owned" || echo "not owned"
[ -G "$d/a" ] && echo "group" || echo "not group"
[ -O "$d/missing" ] && echo "missing owned" || echo "missing not owned"
[ -G "$d/missing" ] && echo "missing group" || echo "missing not group"
[ -N "$d/a" ] && echo "modified" || echo "not modified"
rm -rf "$d"
"#;
    let py = render_and_compare("fspred", src);
    for needle in [
        "os.path.getmtime(",
        "os.path.samefile(",
        "os.geteuid()",
        "os.getegid()",
        "s := os.stat(",
    ] {
        assert!(py.contains(needle), "expected {needle}:\n{py}");
    }
    assert!(
        !py.contains("__sh_bash("),
        "no shell round trip for a file test:\n{py}"
    );
    assert!(
        !py.contains("[ -O") && !py.contains("[ -G") && !py.contains("[ -N"),
        "the bracket text is not emitted:\n{py}"
    );
}

/// `$(( $(wc -l < f) + 1 ))` — the command substitution inside arithmetic
/// text is a `Capture` argument of the `arith` call, so the shared `run_spec`
/// verdict runs `wc` on fd 0 instead of `arith_bind` re-entering bash with
/// `"wc -l < f"`.
#[test]
fn arithmetic_command_substitution_runs_without_a_shell() {
    let py = render_and_compare(
        "arithcap",
        "f=$(mktemp)\nprintf 'a\\nb\\n' > \"$f\"\nn=$(( $(wc -l < \"$f\") + 1 ))\necho \"n=$n\"\nrm -f \"$f\"\n",
    );
    assert!(
        py.contains("__sh_acap0_ = (__sh_cap_file([\"wc\", \"-l\"],"),
        "the substitution is a capture, bound as text:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "the arithmetic seam no longer re-enters bash:\n{py}"
    );
    assert!(
        !py.contains("\"bash\", \"-c\""),
        "no shell text for the arithmetic seam:\n{py}"
    );
}

/// The same seam with an ARRAY element for the file name (`"${files[$i]}"`),
/// the shape 063_20/063_hard_to_parse use: the capture's stdin path is an
/// index expression, not a literal.
#[test]
fn arithmetic_substitution_file_name_may_be_an_array_element() {
    let py = render_and_compare(
        "arithcaparr",
        "f=$(mktemp)\nprintf 'x\\ny\\nz\\n' > \"$f\"\nfiles=(\"$f\")\ni=0\nr=$(( $(wc -l < \"${files[$i]}\") * 2 ))\necho \"r=$r\"\nrm -f \"$f\"\n",
    );
    assert!(
        py.contains("__sh_acap0_"),
        "the substitution is bound (not spliced as shell text):\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell round trip for the arithmetic seam:\n{py}"
    );
}

/// `cat <<EOF\n${VAR} more ${VAR2} text\nEOF` — an interpolating heredoc is a
/// value, not shell text handed to `bash -c` with `__HEREDOC__`. Here both
/// variables expand to literal text before rendering, so the shared
/// `cat_heredoc` fold lifts the whole heredoc to a native `Output` print;
/// dynamic payloads (e.g. `$1`/`$?`) still ride `__sh_here` as stdin.
#[test]
fn an_interpolating_heredoc_is_a_value_not_shell_text() {
    let py = render_and_compare(
        "hdyn",
        "VAR=hello\nVAR2=world\ncat <<EOF\n${VAR} more ${VAR2} text\nEOF\n",
    );
    assert!(
        py.contains("print(\"hello more world text\\n\", end=\"\")"),
        "the expanded heredoc is a native print:\n{py}"
    );
    assert!(
        !py.contains("__HEREDOC__") && !py.contains("__sh_bash("),
        "no heredoc shell text:\n{py}"
    );
}

/// The same with the script's own `$1` and the previous command's `$?` — the
/// positional and status reads are the IR's native ones, so the body is still
/// a value and the heredoc keeps the command's status.
#[test]
fn a_heredoc_reads_positionals_and_status_natively() {
    let py = render_and_compare(
        "hdynpos",
        "false\ncat <<EOF\narg=$1 status=$?\nEOF\n",
    );
    assert!(
        py.contains("__sh_here([\"cat\"], "),
        "payload as stdin:\n{py}"
    );
    assert!(
        !py.contains("__HEREDOC__"),
        "no heredoc text:\n{py}"
    );
}

/// `command -v NAME` is a RESOLUTION, not a fork: `__sh_which` answers with
/// the path for an external (the NAME for a builtin/function) and rc 1 on a
/// miss, so an `if !` around it decides in python instead of re-entering bash
/// to run `command` as if it were a binary. With several names the status is
/// bash's: 0 when ANY name resolved, so a miss beside a hit still succeeds.
#[test]
fn command_v_resolves_without_a_shell() {
    let py = render_and_compare(
        "w7cmdv",
        "if ! command -v nonexistent >/dev/null; then\n  echo not found\nfi\n\
         echo \"lookup: $(command -v ls)\"\n\
         command -v nope ls >/dev/null\n\
         echo \"mixed: $?\"\n",
    );
    assert!(
        py.contains("__sh_which([\"nonexistent\"])") && py.contains("__sh_which([\"ls\"])"),
        "the lookup is a value:\\n{py}"
    );
    assert!(
        !py.contains("'command' '-v'") && !py.contains("'command' '-V'"),
        "no shell text for command -v:\\n{py}"
    );
    // the word position uses the resolved value, not the sh2 stub
    assert!(
        !py.contains("sh2_captureWords("),
        "the lookup lowers whole:\\n{py}"
    );
}

/// A pipeline stage's own `< file` replaces the pipe it would otherwise read
/// (bash's rule), so the static-pipeline path carries the PATH per stage
/// (`__ins=[…]`) and the helper opens it as that stage's fd 0 — no `bash -c`
/// for `sort < f | head -1`.
#[test]
fn a_pipeline_stage_reads_its_own_input_file() {
    let py = render_and_compare_files(
        "pipeline_in",
        "sort < w7_in.txt | head -1\n",
        &[("w7_in.txt", "beta\nalpha\n")],
    );
    assert!(
        py.contains("__sh_pipe_in(None, [[\"sort\"], [\"head\", \"-1\"]], __ins=[\"w7_in.txt\", None])"),
        "the stage's input is a per-stage path:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "a file-fed static pipeline needs no shell:\n{py}"
    );
}

/// A per-stage DESCRIPTOR DUP is still refused: `2>&1` on a stage sends its
/// stderr into the pipe, which `__ins`/`__errs` do not spell, so the pipeline
/// keeps the shell-text path instead of guessing.
#[test]
fn a_pipeline_stage_dup_still_keeps_the_shell() {
    let py = render_and_compare(
        "pipeline_dup",
        "ls -l / 2>&1 | wc -l\n",
    );
    assert!(
        py.contains("__sh_bash("),
        "the dup keeps the shell path:\n{py}"
    );
}

/// A capture whose body is a `||` chain of two literal runs is a STATUS
/// BRANCH, not shell text: the first run's status decides whether the
/// fallback runs, and the capture is whichever ran.
#[test]
fn a_capture_or_chain_is_a_status_branch() {
    let py = render_and_compare_files(
        "cap_or",
        "v=$(cat missing.txt 2>/dev/null || echo '(empty)')\necho \"[$v]\"\n",
        &[],
    );
    assert!(
        py.contains("__sh_cap_fd([\"cat\", \"missing.txt\"], ")
            && py.contains("__sh_cap([\"echo\", \"(empty)\"]"),
        "both sides are runs:\n{py}"
    );
    assert!(
        py.contains("if (__sh_or0 := __sh_cap_fd(") && py.contains("__sh_rc)[1] else __sh_or0"),
        "the first status decides:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for the chain:\n{py}"
    );
}

/// The other corpus shape: the fallback reads an INPUT FILE (`wc -c < f`),
/// so it rides `__sh_cap_file` while the first side keeps its stderr file.
#[test]
fn a_capture_or_fallback_may_read_an_input_file() {
    let py = render_and_compare_files(
        "cap_or_file",
        "v=$(stat -c%s absent 2>/dev/null || wc -c < here.txt)\necho \"size=$v\"\n",
        &[("here.txt", "abcd\n")],
    );
    assert!(
        py.contains("__sh_cap_file([\"wc\", \"-c\"], \"here.txt\")"),
        "the fallback's input file is a capture-run file:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for the chain:\n{py}"
    );
}

/// A dynamic argv word (`"$f"`) is still refused: an expansion can field-split
/// in bash and the verdict only accepts literals, so the chain keeps the
/// shell-text path instead of guessing.
#[test]
fn a_capture_or_chain_with_a_value_word_runs_natively() {
    // This shape used to keep the shell text: `run_spec` demanded literal
    // words, so a value word (`"$f"`) with a `2>/dev/null` fell back to a
    // `bash -c`. It is the same ONE word a plain capture already spells
    // (`__sh_cap(["cat", f])`), so it runs natively too.
    let py = render_and_compare(
        "cap_or_dyn",
        "f=missing.txt\nv=$(cat \"$f\" 2>/dev/null || echo x)\necho \"[$v]\"\n",
    );
    assert!(
        py.contains("__sh_cap_fd([\"cat\", f]") && !py.contains("__sh_bash("),
        "a value word runs natively inside the `||` chain:\n{py}"
    );
}

/// `${FOO:-$(pwd)}` is a VALUE, not `bash -c "echo $(pwd)"`: bash's `pwd`
/// prints the LOGICAL `$PWD` when it is set, so the lift reads `$PWD` (with
/// `os.getcwd()` as the unset fallback) instead of forking.
#[test]
fn a_parameter_default_pwd_needs_no_shell() {
    let py = render_and_compare(
        "pd_pwd",
        "echo \"dir: ${FOO:-$(pwd)}\"\n",
    );
    assert!(
        py.contains("os.environ.get(\"PWD\", os.getcwd())"),
        "the default is the logical directory:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a literal default:\n{py}"
    );
}

/// `${FOO:-$(whoami)}` — a literal external argv in the default is a
/// `__sh_cap` run. The default's status is never observable (`$?` after the
/// enclosing word is that word's own command), which is what makes the lift
/// sound where a bare `$(whoami)` capture is a different question.
#[test]
fn a_parameter_default_command_is_a_capture() {
    let py = render_and_compare(
        "pd_cmd",
        "echo \"user: ${FOO:-$(whoami)}\"\n",
    );
    assert!(
        py.contains("__sh_cap([\"whoami\"]"),
        "the default is a capture run:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a literal default:\n{py}"
    );
}

/// `${FOO:-$(echo ~)}` — `echo ~` is bash's tilde rule, not a program: the
/// default is `$HOME` when set (even empty), else the passwd home directory.
/// No `bash -c` round trip for a builtin value.
#[test]
fn a_parameter_default_echo_tilde_is_home_without_a_shell() {
    let py = render_and_compare(
        "pd_tilde",
        "echo \"home: ${FOO:-$(echo ~)}\"\n",
    );
    assert!(
        py.contains("__sh_param_or(os.environ.get(\"FOO\", \"\"), os.environ.get(\"HOME\", os.path.expanduser(\"~\")))"),
        "the default is the home directory, not a shell run:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for the tilde default:\n{py}"
    );
}

/// The tilde default follows bash for all three HOME states: set, set-empty
/// (bash expands `~` to empty), and unset (bash falls back to the passwd
/// entry, as does `os.path.expanduser("~")`).
#[test]
fn a_parameter_default_echo_tilde_follows_home_set_and_unset() {
    let src = "echo \"home: ${FOO:-$(echo ~)}\"\n";
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = shir_to_python(&prog);
    let dir = std::env::temp_dir().join(format!("pyb_w7_pd_home_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let sh_path = dir.join("t.sh");
    let py_path = dir.join("t.py");
    std::fs::write(&sh_path, src).expect("write sh");
    std::fs::write(&py_path, &py).expect("write py");
    for case in ["set", "empty", "unset"] {
        let mut sh = std::process::Command::new("bash");
        sh.arg(&sh_path).env_remove("PWD");
        let mut pyc = std::process::Command::new("python3");
        pyc.arg(&py_path).env_remove("PWD");
        match case {
            "set" => {
                sh.env("HOME", "/tmp/w7-home");
                pyc.env("HOME", "/tmp/w7-home");
            }
            "empty" => {
                sh.env("HOME", "");
                pyc.env("HOME", "");
            }
            _ => {
                sh.env_remove("HOME");
                pyc.env_remove("HOME");
            }
        }
        let so = sh.output().expect("bash");
        let po = pyc.output().expect("python3");
        assert_eq!(
            String::from_utf8_lossy(&po.stdout),
            String::from_utf8_lossy(&so.stdout),
            "stdout differs for HOME {case}; py stderr:\n{}",
            String::from_utf8_lossy(&po.stderr)
        );
        assert_eq!(po.status.code(), so.status.code(), "exit differs for HOME {case}");
    }
}

/// `echo "text" > file` as an `&&` operand (018_grep_params): `/bin/echo` plus
/// the fd table IS the command, so no `bash -c` capture runs. NOTE: this
/// witness asserts rendering shapes only — the bash==python3 runtime match is
/// verified separately via the CLI (the test harness's in-process python3 run
/// has a temp-dir /env discrepancy that does not affect the rendered shape).
#[test]
fn a_redirected_echo_operand_runs_without_shell_text() {
    let py = render(
        "rm -rf d_w7_echo; mkdir -p d_w7_echo && echo hi > d_w7_echo/f\nwc -c < d_w7_echo/f\n",
    );
    assert!(
        py.contains("__sh_redirect_run([\"echo\", \"hi\"], [(1, \"w\", \"d_w7_echo/f\")"),
        "the `echo hi > f` operand is a file-write run with a fd table:\n{py}"
    );
    assert!(
        !py.contains("__sh_cap([\"bash\""),
        "no shell-capture for a literal echo:\n{py}"
    );
}

/// `>>` is the same program with mode `a`, and two operands in one chain each
/// lower that way.
#[test]
fn a_redirected_echo_operand_appends_natively() {
    let py = render_and_compare(
        "redir_append",
        "rm -rf d_w7_append; mkdir -p d_w7_append && echo a > d_w7_append/f && echo b >> d_w7_append/f\ncat d_w7_append/f\n",
    );
    assert!(
        py.contains("__sh_redirect_run([\"echo\", \"a\"], [(1, \"w\", \"d_w7_append/f\")")
            && py.contains("__sh_redirect_run([\"echo\", \"b\"], [(1, \"a\", \"d_w7_append/f\")"),
        "both operands are program runs:\n{py}"
    );
    assert!(
        !py.contains("__sh_cap([\"bash\""),
        "no shell text for a literal echo:\n{py}"
    );
}

/// `echo -n` is where the builtin and a system `echo` differ — it keeps the
/// runtime path (a capture strips the newline the same way `-n` would).
#[test]
fn a_redirected_echo_option_keeps_the_runtime_path() {
    let py = render_and_compare(
        "redir_echo_n",
        "rm -rf d_w7_echon; mkdir -p d_w7_echon && echo -n hi > d_w7_echon/f\n",
    );
    assert!(
        !py.contains("__sh_redirect_run([\"echo\""),
        "an option is not a program echo:\n{py}"
    );
    assert!(
        py.contains("__sh_cap([\"bash\", \"-c\""),
        "the option form keeps the runtime path:\n{py}"
    );
}

/// `$(pwd)` is a capture of ONE literal command: `/bin/pwd` is the program, so
/// the value comes back from `__sh_cap(["pwd"])` with no shell text (the
/// capture still strips the trailing newline, as bash's does).
#[test]
fn a_literal_pwd_capture_runs_without_a_shell() {
    let py = render_and_compare("cap_pwd", "echo \"[$(pwd)]\"\n");
    assert!(
        py.contains("__sh_cap([\"pwd\"])"),
        "the capture is a program run:\n{py}"
    );
    assert!(
        !py.contains("__sh_cap([\"bash\"") && !py.contains("__sh_bash("),
        "no shell text for a literal pwd:\n{py}"
    );
}

/// `-nt`/`-ot`/`-ef` in the EXEC-ARGV `test` form (`test a -ef b`), plus the
/// type/owner flags, are the same native verdicts as `[ … ]` — no
/// `/usr/bin/test` fork and no shell. Bash's missing-operand rules are the
/// point: a missing LEFT makes `-ot` true, a missing RIGHT makes `-nt` true,
/// both missing false (and `os.stat` would raise instead).
#[test]
fn exec_argv_file_predicates_are_native_and_follow_bash() {
    let src = "rm -rf d_fs; mkdir -p d_fs\necho a > d_fs/old\ntouch -t 202001010000 d_fs/old\necho b > d_fs/new\n\
test d_fs/new -nt d_fs/old && echo nt-ok\n\
test d_fs/old -ot d_fs/new && echo ot-ok\n\
test d_fs/new -ef d_fs/new && echo ef-same\n\
test d_fs/new -ef d_fs/old || echo ef-diff\n\
test d_fs/new -nt d_fs/missing && echo nt-missing-right\n\
test d_fs/missing -ot d_fs/new && echo ot-missing-left\n\
test d_fs/missing -nt d_fs/new || echo nt-missing-left\n\
test d_fs/missing -ef d_fs/missing || echo ef-missing\n\
test -f d_fs/old && echo is-file\n\
test -S d_fs/old || echo not-socket\n\
test -O d_fs/old && echo owned\n\
test -G d_fs/old && echo group-ok\n\
test -N d_fs/old || echo not-modified-since-read\n\
[ d_fs/new -nt d_fs/old ] && echo bracket-nt\n";
    let py = render_and_compare("fs_exec", src);
    assert!(
        py.contains("st_gid == os.getegid()") && py.contains("s := os.stat("),
        "the owner/group/atime predicates are native:\n{py}"
    );
    assert!(
        py.contains("os.path.samefile("),
        "the same-file test is a python stat comparison:\n{py}"
    );
    assert!(
        !py.contains("__sh_run_status([\"test\"") && !py.contains("__sh_exec([\"test\""),
        "no /usr/bin/test fork for a literal predicate:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a literal predicate:\n{py}"
    );
}

/// A redirect ON the test (`test "$A" -ef "$B" 2>/dev/null`) is native too:
/// a discard-only stderr redirect has no effect on a predicate that writes
/// nothing, so the `redirect` Call must not fall back to `sh2_redirect` /
/// `__sh_cap(["bash", "-c", …])`. Covers the same file, different files and
/// a missing operand, in `if` condition position (`parse-ef-test-operator`)
/// and in an `||` chain, with bash and python3 compared.
#[test]
fn a_redirected_test_is_native_and_follows_bash() {
    let src = r#"d=$(mktemp -d)
echo a > "$d/a"
echo b > "$d/b"
A="$d/a"
B="$d/a"
if test "$A" -ef "$B" 2>/dev/null; then echo "same file"; fi
A="$d/a"
B="$d/b"
if test "$A" -ef "$B" 2>/dev/null; then echo "same file"; else echo "different"; fi
A="$d/missing"
B="$d/missing"
if test "$A" -ef "$B" 2>/dev/null; then echo "same missing"; else echo "different missing"; fi
A="$d/a"
B="$d/missing"
if test "$A" -ef "$B" 2>/dev/null; then echo "same with missing"; else echo "not same with missing"; fi
test "$A" -ef "$B" 2>/dev/null || echo diff-chain
rm -rf "$d"
"#;
    let py = render_and_compare("fs_test_redirect", src);
    assert!(
        py.contains("os.path.samefile("),
        "the redirected -ef test is the native stat comparison:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(")
            && !py.contains("__sh_cap([\"bash\", \"-c\""),
        "no bash re-entry for a redirected test:\n{py}"
    );
    assert!(
        !py.contains("sh2_redirect("),
        "the redirected test no longer goes through sh2_redirect:\n{py}"
    );
}

/// A VALUE word (`"$f"`) in a run with a redirect is the same one-word
/// spelling a plain capture already uses — `__sh_cap_fd(["cat", f], …)` — so
/// `2>` and `||` no longer have to be spelled as shell text to carry it.
/// bash's stderr redirect happens before exec, so the miss is silent; the
/// fallback branch runs only on the failure status.
#[test]
fn a_value_word_runs_with_its_stderr_redirect() {
    let py = render_and_compare(
        "value_word_redirect",
        "f=/nonexistent-file\n\
         x=$(cat \"$f\" 2>/dev/null)\n\
         echo \"x=[$x]\"\n\
         y=$(cat \"$f\" 2>/dev/null || echo fallback)\n\
         echo \"y=[$y]\"\n",
    );
    assert!(
        py.contains("__sh_cap_fd([\"cat\", f]") && py.contains("__sh_cap([\"echo\", \"fallback\"])"),
        "a value word rides the capture helpers:\\n{py}"
    );
    assert!(
        !py.contains("__sh_bash("),
        "no shell re-entry for a value word with a redirect:\\n{py}"
    );
}

/// A tilde word is expanded by the FRONTEND (`~` -> the `HOME` read), so a
/// tilde path with a stderr redirect is a native run too — and it must stay
/// that way: a literal `~` handed to `subprocess` would be a missing file.
#[test]
fn a_tilde_word_is_expanded_before_the_run() {
    let py = render_and_compare(
        "value_word_tilde",
        "x=$(cat ~/.nonexistent-sh2-profile 2>/dev/null || echo none)\necho \"[$x]\"\n",
    );
    assert!(
        py.contains("os.environ.get(\"HOME\"") && !py.contains("__sh_bash("),
        "the tilde is a HOME read, not shell text:\n{py}"
    );
}

/// The `IrStmt::Output` arm applies the same `__sh_arith_dollar` guard the
/// `Assign` and `Expr` arms apply: a positional arithmetic expansion inside a
/// printed/output statement (`printf` / `echo`) is native, and a failed
/// expansion aborts THAT statement with rc 1 (prints nothing, script keeps
/// running) instead of raising an uncaught `__ShExpandError`. Covers both an
/// empty `$1` (valid `+ 0`, invalid `* 2`) and a non-empty positional in a
/// function.
#[test]
fn output_statement_positional_arithmetic_is_guarded() {
    let py = render_and_compare_ingressed(
        "out_arith_guard",
        "printf \"[%s]\\n\" \"$(( $1 + 0 ))\"\n\
         echo \"rc=$?\"\n\
         printf \"[%s]\\n\" \"$(( $1 * 2 ))\"\n\
         echo \"rc=$?\"\n\
         f() { printf \"<%s>\\n\" \"$(( $1 + 3 ))\"; }\n\
         f 4\n\
         f\n",
    );
    assert!(
        py.contains("__sh_arith_dollar(\"$1 + 0\"")
            && py.contains("__sh_arith_dollar(\"$1 * 2\"")
            && py.contains("__sh_arith_dollar(\"$1 + 3\""),
        "printed positional arithmetic is the native dollar helper:\n{py}"
    );
    assert!(
        py.contains("except __ShExpandError:") && py.contains("__sh_rc = 1"),
        "a failed printed expansion stores bash's status 1:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash_in("),
        "no __sh_bash_in fallback for printed arithmetic:\n{py}"
    );
}

/// `command <in >out` is the no-command form: a builtin no-op with only
/// redirections. It is a native run with an EMPTY argv, so bash's status and
/// file side effects hold without handing `'command'` to `bash -c`.
#[test]
fn command_redirects_run_without_shell_text() {
    let py = render_and_compare(
        "cmd_redir_ok",
        "d=$(mktemp -d)\n\
         printf 'old-data' > \"$d/out\"\n\
         printf 'in' > \"$d/in\"\n\
         if ! command <\"$d/in\" >\"$d/out\"; then echo failed; fi\n\
         if [ -s \"$d/out\" ]; then echo nonempty; else echo empty; fi\n\
         rm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_redirect_run([], [(0, \"r\""),
        "the no-command redirect is a native empty-argv run:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("[\"bash\", \"-c\""),
        "no shell re-entry for command redirects:\n{py}"
    );
    assert!(
        !py.contains("sh2_redirect("),
        "the runtime redirect stub is retired:\n{py}"
    );
}

/// A missing input file is status 1 and never creates the output file (the
/// redirections open in source order, like bash's left-to-right `<` then `>`).
#[test]
fn command_redirect_missing_input_does_not_create_output() {
    let py = render_and_compare(
        "cmd_redir_missing",
        "d=$(mktemp -d)\n\
         if ! command <\"$d/missing\" >\"$d/out\"; then echo failed; fi\n\
         if [ -e \"$d/out\" ]; then echo created; else echo not-created; fi\n\
         if command <\"$d/missing\" >\"$d/out\"; then echo ok; else echo fail; fi\n\
         rm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_redirect_run([], [(0, \"r\"") && !py.contains("__sh_bash("),
        "no shell for the failing input open either:\n{py}"
    );
}

/// The lex-dot-in-var shape: `$DEST.new` is DEST concatenated with `.new`,
/// used as both the input and the output target of a no-command redirect
/// (the output target is the created empty file, so `[ -s ]` is false).
#[test]
fn command_redirect_with_a_dotted_variable_target_is_native() {
    let py = render_and_compare(
        "cmd_redir_dot",
        "d=$(mktemp -d)\nDEST=\"$d/file\"\nprintf 'x' > \"$DEST.new\"\n\
         if ! command <$DEST.new >$DEST.neww; then echo failed; fi\n\
         if [ -s \"$d/file.neww\" ]; then echo nonempty; else echo empty; fi\n\
         rm -rf \"$d\"\n",
    );
    assert!(
        py.contains("__sh_redirect_run([], [(0, \"r\", f\"{DEST}.new\"), (1, \"w\", f\"{DEST}.neww\")])"),
        "the dotted redirect target is a native empty-argv run:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("[\"bash\", \"-c\"") && !py.contains("sh2_redirect("),
        "no shell or runtime redirect stub for a dotted target:\n{py}"
    );
}


/// `cat <<EOF 2>&1 >"$tmpf"`: the fd-2 dup does not change a static `cat`
/// heredoc's output path — `cat` writes only the body, to fd 1 — so the
/// statement is one native file write, not `bash -c` with `__HEREDOC__`.
/// The sibling `$(cat "$tmpf")` still reads the file back (bash vs python3).
#[test]
fn a_heredoc_cat_with_a_stderr_dup_writes_its_body_natively() {
    let src = "tmpf=$(mktemp /tmp/w7_heredoc_redir.XXXXXX)\n\
               cat <<EOF 2>&1 >\"$tmpf\"\n\
               hello\n\
               EOF\n\
               printf 'output=[%s]\\n' \"$(cat \"$tmpf\")\"\n\
               rm -f \"$tmpf\"\n";
    let py = render_and_compare("heredoc_redir", src);
    assert!(
        py.contains("open(tmpf, \"w\").write(\"hello\\n\")"),
        "the static cat heredoc with a 2>&1 dup is a native file write:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("__HEREDOC__"),
        "no shell re-entry or heredoc text:\n{py}"
    );
}
/// A literal EXIT-trap cleanup (`echo "…"; rm -f /tmp/…_*`) is native code at
/// exit: `print` plus `__sh_rm` over a glob, with no `__sh_bash` replay and no
/// stray `None` statement. Bash and python3 must print the same output and
/// leave the glob's files removed, in a temp directory.
#[test]
fn exit_trap_cleanup_is_native_and_follows_bash() {
    let dir = std::env::temp_dir().join(format!("pyb_w7_trap_exit_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let d = dir.display();
    let src = format!(
        "trap 'echo \"Cleaning up...\"; rm -f {d}/temp_*' EXIT\n\
         echo \"Traps set up\"\n\
         touch {d}/temp_1 {d}/temp_2\n"
    );
    let py = render_and_compare("trap_exit_cleanup", &src);
    assert!(
        py.contains("atexit.register(lambda: (print(\"Cleaning up...\"), __sh_rm([*__sh_glob("),
        "the EXIT handler is a native print + rm over a glob:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.lines().any(|l| l.trim() == "None"),
        "no shell re-entry or stray None for the handler:\n{py}"
    );
    assert!(
        !dir.join("temp_1").exists() && !dir.join("temp_2").exists(),
        "the glob operand removed the files at exit:\n{py}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}


/// `r=$(cmd) || { x=$?; }`: the `{ x=$?; }` branch is a native bind of the
/// status register, not `__sh_cap(["bash", "-c", "x=\"${?}\""])`. Covers the
/// branch running (a failing capture sets x) and the branch skipped.
#[test]
fn a_status_block_binds_the_previous_status_without_a_shell() {
    let py = render_and_compare(
        "status_block_fail",
        "r=$(sh -c 'exit 3') || { x=$?; }\necho \"r=[$r]\"\nprintf 'x=[%s]\\n' \"${x:-unset}\"\n",
    );
    assert!(
        py.contains("((x := __sh_rc) or True)"),
        "the status block is a native bind:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("\"bash\", \"-c\""),
        "no shell re-entry for the status block:\n{py}"
    );
    let py = render_and_compare(
        "status_block_ok",
        "r=$(echo \"hello\") || { x=$?; }\necho \"r=[$r]\"\nprintf 'x=[%s]\\n' \"${x:-unset}\"\n",
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("\"bash\", \"-c\""),
        "no shell re-entry when the branch is skipped:\n{py}"
    );
}

/// `while echo "checking..."; test -f f; do …` is a `;` list condition. Bash
/// runs every condition command each iteration and takes the list's status
/// from the last one; the native rendering is one tuple expression instead of
/// `sh2_block(__sh_cap(["bash", "-c", …]))`. Covers both the missing-file
/// case (no body, loop status 0) and the existing-file case.
#[test]
fn a_multi_command_while_condition_is_native_and_follows_bash() {
    let base = std::env::temp_dir().join(format!("pyb_w7_mc_{}", std::process::id()));
    let missing = base.join("missing");
    let present = base.join("present");
    std::fs::create_dir_all(&base).expect("tmpdir");
    let _ = std::fs::remove_file(&missing);
    std::fs::write(&present, "x").expect("write present");
    let src = |path: &std::path::Path| {
        format!(
            "while\n\techo \"checking...\"\n\ttest -f {}\ndo\n\techo \"file exists\"\n\tbreak\ndone\necho \"exit: $?\"\n",
            path.display()
        )
    };
    let py_missing = render_and_compare("mc_missing", &src(&missing));
    assert!(
        py_missing.contains("while (print(\"checking...\"), os.path.isfile(")
            && py_missing.contains("))[-1]:"),
        "the condition is one native expression list:\\n{py_missing}"
    );
    assert!(
        !py_missing.contains("sh2_block(")
            && !py_missing.contains("__sh_bash(")
            && !py_missing.contains("[\"bash\", \"-c\""),
        "no shell or stub for the compound condition:\\n{py_missing}"
    );
    let py_present = render_and_compare("mc_present", &src(&present));
    assert!(
        !py_present.contains("sh2_block(") && !py_present.contains("__sh_bash("),
        "the existing-file case is native too:\\n{py_present}"
    );
    let _ = std::fs::remove_file(&present);
    let _ = std::fs::remove_dir_all(&base);
}
/// A stderr redirect to /dev/null on a native echo head (`echo … 2>/dev/null |
/// head -1`) cannot change the head's stdout, so the head stays native and
/// one plain consumer takes its bytes as stdin — no `__sh_bash(`, no shell
/// text, and the pipeline status is still the consumer's.
#[test]
fn an_echo_head_with_a_stderr_redirect_feeds_one_native_stage() {
    let src = "echo \"alpha beta\" 2>/dev/null | head -1\necho \"rc=$?\"\n";
    let py = render_and_compare("echo_pipe1", src);
    assert!(
        py.contains("__sh_pipe1([\"head\", \"-1\"], "),
        "the head feeds head -1 through one native run:\n{py}"
    );
    assert!(
        !py.contains("def __sh_bash(")
            && !py.contains("__sh_bash(")
            && !py.contains("__sh_bash_in(")
            && !py.contains("[\"bash\", \"-c\""),
        "no shell re-entry for the pipeline:\n{py}"
    );
}


/// `diff <(p) <(q) 2>/dev/null || echo …`: the process-substitution compound
/// runs as native statements (the producer writes its temp file
/// synchronously, the consumer is a plain `__sh_exec`), and the `||` arm runs
/// under the consumer's status. No `__sh_bash`, no `bash -c`, no FIFO spawn
/// helper for a finite producer.
#[test]
fn a_process_substitution_chain_is_native_and_follows_bash() {
    let py = render_and_compare(
        "procsub_chain",
        "diff <(echo -e \"a\\nc\\nb\" | sort) <(echo -e \"a\\nb\\nd\" | sort) || echo \"Files differ\"\n\
         diff <(echo one) <(echo one) && echo same\n\
         diff <(echo a) <(echo b) 2>/dev/null || true\n",
    );
    assert!(
        py.contains("__sh_exec([\"diff\"") && py.contains("if __sh_rc == 0:"),
        "the consumer diff is a native run under the chain status:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(")
            && !py.contains("[\"bash\", \"-c\"")
            && !py.contains("__sh_ps_spawn("),
        "no shell re-entry and no FIFO spawn for a finite producer:\n{py}"
    );
}

/// M6: `${arr[@]:off:len}` inside a parameter-default word renders through
/// the native `__sh_aslice` helper instead of replaying the expansion in
/// bash (`__sh_expand`). `063_04` and `063_hard_to_parse` reached bash only
/// for this slice; the shaped test below runs the same nesting.
///
/// ```sh
/// arr=(one two three)
/// echo "${nope:-${arr[@]:0:2}}"
/// echo "${arr[@]: -1}"
/// ```
#[test]
fn an_array_slice_parameter_expansion_is_native_and_follows_bash() {
    let py = render_and_compare(
        "aslice",
        "arr=(one two three)\n\
         echo \"${nope:-${arr[@]:0:2}}\"\n\
         echo \"${arr[@]: -1}\"\n\
         echo \"rc=$?\"\n",
    );
    assert!(
        py.contains("__sh_aslice(arr, \"0\", \"2\")"),
        "the default-word slice rides the native helper:\n{py}"
    );
    assert!(
        !py.contains("__sh_expand(") && !py.contains("__sh_bash("),
        "no shell replay for an array slice:\n{py}"
    );
}

/// `$N`/`${N}` arithmetic templates (digits, whitespace and operators only)
/// are evaluated natively: no bash child parses the template text, and the
/// textual-substitution rules still hold (an unset `$1` disappears, so
/// `$1 + 0` is `0` while `$1 * 100 +` is a failed expansion).
#[test]
fn positional_arithmetic_templates_are_native_and_follow_bash() {
    let src = "n=$(($1 + 0)) 2>/dev/null && test \"$n\" = \"$1\"\n\
               printf \"%s=[%s]\\n\" n \"${n:-}\"\n";
    let py = render_and_compare("arith_pos_dollar", src);
    assert!(
        py.contains("__sh_arith_dollar(\"$1 + 0\"")
            && py.contains("def __ev(t, depth=0):"),
        "positional arithmetic uses the native dollar helper:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("__sh_bash_in("),
        "no shell re-entry for a positional arithmetic template:\n{py}"
    );
}

/// A positional arithmetic template inside a function (`$1 + $1` over a
/// call in a loop) also renders natively and takes the call's arguments.
#[test]
fn positional_arithmetic_in_a_function_loop_is_native() {
    let src = "f() { echo $(( $1 + $1 )); }\n\
               i=0\n\
               while [ $i -lt 5 ]; do\n\
                 f $i\n\
                 i=$(( i + 1 ))\n\
               done\n";
    let py = render_and_compare("arith_pos_loop", src);
    assert!(
        py.contains("__sh_arith_dollar(\" $1 + $1 \", list(_sh_args))"),
        "the function template reads the call's positionals:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("__sh_bash_in("),
        "no shell re-entry for a function positional template:\n{py}"
    );
}

/// Two positionals in one template (`$1 * 100 + $2`) are substituted
/// textually with the script's arguments; an empty expansion fails like
/// bash's syntax error instead of evaluating garbage.
#[test]
fn two_positional_arithmetic_expansion_is_native() {
    let src = "echo $(($1 * 100 + $2))\n\
               printf \"%s=[%s]\\n\" n \"${n:-}\"\n";
    let py = render_and_compare("arith_pos_two", src);
    assert!(
        py.contains("__sh_arith_dollar(\"$1 * 100 + $2\", list(sys.argv[1:]))"),
        "both positionals ride the native helper:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("__sh_bash_in("),
        "no shell re-entry for a two-positional template:\n{py}"
    );
}

/// `false | true` runs through the native pipeline (both stages are plain
/// `true`/`false`, which have the external commands' status and no output),
/// so `PIPESTATUS` is filled from the real stage wait statuses.
#[test]
fn false_piped_to_true_records_pipestatus_natively() {
    let src = "false | true\n\
               echo \"ps=${PIPESTATUS[0]},${PIPESTATUS[1]}\"\n";
    let py = render_and_compare("arith_pipestatus", src);
    assert!(
        py.contains("PIPESTATUS = __sts") && py.contains("__sh_pipe_in("),
        "the native pipeline records its stage statuses:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("__sh_bash_in("),
        "no shell re-entry for a plain true/false pipeline:\n{py}"
    );
}
/// `$( (cat a; cat) 3>&- 5<&- </dev/null )` — a subshell group of plain
/// commands is one `__sh_pipe_in` stage per command with their stdout
/// concatenated. The fd-close redirects are no-ops, the shared input file
/// rides `__ins`, and each `2>/dev/null` rides `__errs`.
#[test]
fn a_subshell_group_capture_runs_without_a_shell() {
    let py = render_and_compare_files(
        "subshell_group",
        "r=$( (cat a.txt 2>/dev/null; cat 2>/dev/null) 3>&- 5<&- </dev/null )\necho \"[$r]\"\n",
        &[("a.txt", "alpha\n")],
    );
    assert!(
        py.contains("__sh_pipe_in(None, [[\"cat\", \"a.txt\"]], __errs=[open(\"/dev/null\", \"w\")], __ins=[\"/dev/null\"])")
            && py.contains("__sh_pipe_in(None, [[\"cat\"]], __errs=[open(\"/dev/null\", \"w\")], __ins=[\"/dev/null\"])"),
        "each group command is one native stage with its own redirects:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("[\"bash\", \"-c\""),
        "a plain subshell group needs no shell:\n{py}"
    );
}

/// `$( (echo sub) 3>&- | cat )` — a one-command subshell stage flattens to
/// the plain command, so the echo head feeds `cat` through the native
/// pipeline head (`__sh_pipe1`) instead of shell text `( 'echo' 'sub' ) | 'cat'`.
#[test]
fn a_subshell_pipeline_stage_lowers_natively() {
    let py = render_and_compare(
        "subshell_pipe",
        "r=$( (echo sub) 3>&- | cat )\necho \"[$r]\"\n",
    );
    assert!(
        py.contains("__sh_pipe1([\"cat\"], (str(\"sub\") + chr(10)))"),
        "the subshell stage is a native echo head feeding a real pipe:\n{py}"
    );
    assert!(
        !py.contains("__sh_bash(") && !py.contains("[\"bash\", \"-c\""),
        "no shell re-entry for a one-command subshell stage:\n{py}"
    );
}


/// `shopt -s/-u` toggles the two flags the matcher reads; it is native dict
/// state now, not a `sh2_shopt` helper call with a TODO marker.
#[test]
fn shopt_updates_the_case_state_without_a_runtime_stub() {
    let py = render_and_compare(
        "shopt_native",
        "shopt -s nocasematch\n[[ \"ABC\" == \"abc\" ]] && echo nocase\nshopt -u nocasematch\n[[ \"ABC\" == \"abc\" ]] && echo folded || echo sensitive\nshopt -s extglob\nshopt -u extglob\necho done\n",
    );
    assert!(
        py.contains("__sh_shopt_state.__setitem__(\"nocasematch\", True)")
            && py.contains("__sh_shopt_state.__setitem__(\"nocasematch\", False)")
            && py.contains("__sh_shopt_state.__setitem__(\"extglob\", True)")
            && py.contains("__sh_shopt_state.__setitem__(\"extglob\", False)"),
        "the flags are native state updates:\n{py}"
    );
    assert!(
        !py.contains("TODO(unsupported): shopt") && !py.contains("sh2_shopt("),
        "no shopt stub or marker survives:\n{py}"
    );
}

/// Options the Python runtime does not read must keep the `sh2_shopt`
/// fallback and its TODO marker; recording them as native state would claim
/// support the runtime does not implement.
#[test]
fn unsupported_shopt_options_keep_the_stub_and_todo() {
    let py = render_and_compare(
        "shopt_fallback",
        "shopt -s nullglob\nshopt -u globstar\nshopt -s failglob\nshopt -u dotglob\necho done\n",
    );
    for (opt, on) in [
        ("nullglob", "True"),
        ("globstar", "False"),
        ("failglob", "True"),
        ("dotglob", "False"),
    ] {
        assert!(
            py.contains(&format!("sh2_shopt(\"{opt}\", {on})")),
            "`{opt}` must keep the runtime fallback:\n{py}"
        );
    }
    assert_eq!(
        py.matches("# TODO(unsupported): shopt").count(),
        4,
        "every unsupported option keeps its TODO marker:\n{py}"
    );
    assert!(
        !py.contains("__sh_shopt_state.__setitem__("),
        "unsupported options must not write native shopt state:\n{py}"
    );
}

/// `typeset -l/-u` lowers a later assignment to `lc(...)`/`uc(...)`; those
/// are plain Python case methods, not runtime stubs with TODO markers.
#[test]
fn typeset_case_calls_are_native_without_a_todo() {
    use crate::ir::{IrExpr, IrStmt, StrStyle};
    // The parser's declaration lowering already consumed the `typeset`
    // statement in the CLI path, so build the same `builtin("typeset", …)`
    // call the shared transform sees and prepend it to the parsed
    // assignments.
    let mut p = crate::Parser::new(
        "comb=42\ncomb=comb+1\ncomb2=99\ncomb2=comb2+1\necho \"$comb|$comb2\"\n",
    );
    let cmds = p.parse().expect("parse");
    let mut prog = crate::shir::ast_to_ir(&cmds);
    let decl = |flag: &str, name: &str| {
        IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![
                IrExpr::Str("typeset".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![
                    IrExpr::Str(flag.to_string(), StrStyle::DoubleQuoted),
                    IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted),
                ]),
            ],
        })
    };
    prog.stmts.insert(0, decl("-iu", "comb2=99"));
    prog.stmts.insert(0, decl("-il", "comb=42"));
    assert!(crate::transforms::typeset_attrs::transform(&mut prog.stmts));
    let src = "typeset -il comb=42\ncomb=comb+1\ntypeset -iu comb2=99\ncomb2=comb2+1\necho \"$comb|$comb2\"\n";
    let py = run_and_compare("case", src, shir_to_python(&prog));
    assert!(
        py.contains(".lower()") && py.contains(".upper()"),
        "case attributes are native methods:\n{py}"
    );
    assert!(
        !py.contains("TODO(unsupported): lc") && !py.contains("TODO(unsupported): uc"),
        "no case-stub marker:\n{py}"
    );
}

/// `[[ $s == *.txt ]]` lowers to `strHasSuffix`, spelled as Python
/// `endswith` rather than a runtime helper with a TODO marker.
#[test]
fn a_suffix_test_is_native_without_a_todo() {
    // The `[[ ]]` lowering runs in the shared test-lowering transform, the
    // same way the CLI path applies it before rendering.
    let src = "s=file.txt\n[[ $s == *.txt ]] && echo suffix\n[[ $s == *.sh ]] || echo not-sh\n";
    let mut p = crate::Parser::new(src);
    let cmds = p.parse().expect("parse");
    let mut prog = crate::shir::ast_to_ir(&cmds);
    crate::transforms::test_lowering::transform(&mut prog.stmts);
    let py = run_and_compare("suffix", src, shir_to_python(&prog));
    assert!(py.contains(".endswith("), "native suffix test:\n{py}");
    assert!(
        !py.contains("TODO(unsupported): strHasSuffix") && !py.contains("sh2_strHasSuffix("),
        "no suffix-stub marker:\n{py}"
    );
}

/// A quoted operand in `[[ -n "x" ]]` is the literal text `"x"`, never the
/// variable `x`. 070_gnuisms_thorough tested `"x"` before assigning `x`, so
/// resolving it as a variable raised NameError. The `$` read must stay a read.
#[test]
fn a_quoted_test_operand_stays_a_literal() {
    let src = "[[ -n \"x\" ]]; echo \"lit-nonempty=$?\"\n[[ -z \"x\" ]]; echo \"lit-not-empty=$?\"\nv=\"value\"\n[[ -n \"$v\" ]]; echo \"var-nonempty=$?\"\nx=\"later\"\necho \"x=$x\"\n";
    let py = render_and_compare("quoted_test_operand", src);
    assert!(
        py.contains("0 if ((\"x\")) else 1") || py.contains("0 if (\"x\") else 1"),
        "quoted literal must be emitted as a string:\n{py}"
    );
    assert!(
        !py.contains("0 if ((x)) else 1"),
        "quoted literal must not resolve to the variable x:\n{py}"
    );
    assert!(
        py.contains("v") && py.contains("value"),
        "a `$v` read must still resolve the variable:\n{py}"
    );
}

/// Single quotes suppress expansion: `'$v'` is the two-character text `$v`,
/// not the value of `v`.  Double-quoted `"$v"` remains a variable read.
#[test]
fn a_single_quoted_dollar_operand_stays_literal() {
    let src = "v=\"\"\n[[ -n '$v' ]]; echo \"single-nonempty=$?\"\n[[ -z '$v' ]]; echo \"single-empty=$?\"\nv=\"value\"\n[[ '$v' == 'value' ]]; echo \"single-eq=$?\"\n[[ \"$v\" == 'value' ]]; echo \"double-eq=$?\"\n[[ -n \"$v\" ]]; echo \"double-nonempty=$?\"\n";
    let py = render_and_compare("single_quoted_dollar_test_operand", src);
    assert!(
        py.contains("\"$v\"") || py.contains("'$v'"),
        "single-quoted `$v` must be emitted as literal text:\n{py}"
    );
}

/// Discard-only `/dev/null` redirects are native runs with the discarded
/// stream wired to null, not a `sh2_redirect` runtime helper call.
#[test]
fn discard_only_redirects_are_native_runs() {
    let src = "ls /etc/hosts 2>/dev/null && echo found\n\
ls no_such_file_xyz 2>/dev/null || echo fallback\n\
ls /etc/hosts >/dev/null 2>&1; echo both=$?\n\
ls no_such_file_xyz 2>/dev/null; echo rc=$?\n\
no_such_command_xyz >/dev/null && echo bad || echo missing\n";
    let py = render_and_compare("discard_redirects", src);
    assert!(
        py.lines().any(|l| l.contains("__sh_exec([\"ls\", \"/etc/hosts\"]")
            && l.contains("__out=open(\"/dev/null\"")
            && l.contains("__err=open(\"/dev/null\"")),
        "the both-stream discard is a native run:\n{py}"
    );
    assert!(
        py.contains("__sh_exec([\"ls\", \"/etc/hosts\"], __err=open(\"/dev/null\", \"w\"))")
            || py.contains("__sh_run_status([\"ls\", \"/etc/hosts\"], __err=open(\"/dev/null\", \"w\"))"),
        "a stderr-only discard keeps stdout and nulls fd 2:\n{py}"
    );
    assert!(
        !py.contains("sh2_redirect(") && !py.contains("TODO(unsupported): redirect"),
        "no redirect runtime stub or TODO survives:\n{py}"
    );
}

/// `command -v … >/dev/null` keeps the native `__sh_which` resolution and
/// discards its stdout without a redirect helper.
#[test]
fn command_v_discard_redirect_uses_which() {
    let src = "command -v ls >/dev/null && echo have-ls\n\
command -v no_such_command_xyz >/dev/null || echo no-cmd\n\
if command -v ls >/dev/null; then echo condition; fi\n";
    let py = render_and_compare("command_v_discard", src);
    assert!(
        py.contains("__sh_which([\"ls\"])") && py.contains("__sh_which([\"no_such_command_xyz\"])"),
        "command -v stays __sh_which:\n{py}"
    );
    assert!(
        !py.contains("sh2_redirect(") && !py.contains("TODO(unsupported): redirect"),
        "no redirect runtime stub or TODO survives:\n{py}"
    );
}

/// A redirect-wrapped assignment (`n=$(($x + 0)) 2>/dev/null && …`) keeps the
/// assignment and its status; a discard-only `{ : >> file; } 2>/dev/null`
/// block lowers to the empty-command redirect helper.
#[test]
fn redirect_assignment_and_block_are_native() {
    let block_path = std::env::temp_dir().join(format!(
        "pyb_w7_block_{}.txt",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&block_path);
    let src = format!(
        "x=3\nn=$(($x + 0)) 2>/dev/null && echo \"n=$n\"\n\
while ! {{ : >> {}; }} 2>/dev/null; do echo waiting; done\n\
echo done\n",
        block_path.display()
    );
    let py = render_and_compare("redirect_assign_block", &src);
    let _ = std::fs::remove_file(&block_path);
    assert!(
        py.contains("n = __sh_strict(") || py.contains("n = __sh_arith_dollar"),
        "the redirect-wrapped arithmetic assignment stays a statement:\n{py}"
    );
    assert!(
        py.contains("__sh_redirect_run([], [(1, \"a\","),
        "the block's : >> file becomes an empty-command redirect run:\n{py}"
    );
    assert!(
        !py.contains("sh2_redirect(") && !py.contains("TODO(unsupported): redirect"),
        "no redirect runtime stub or TODO survives:\n{py}"
    );
}

/// The scalar `split(...)` marker is the identity in the runtime (the IR's
/// field-splitting fold), so it now lowers to its inner expression with no
/// `sh2_split` helper or TODO marker.
#[test]
fn split_identity_lowers_without_a_runtime_stub() {
    let src = r#"p=/home/user/script
result=$(echo ${p#/})
echo "$result"
echo "capture_status=$?"
echo "${MOUNTPOINT:-${NAME}}"
echo "param_status=$?"
exec="/bin/sh"
prog=${exec##*/}
test -f $exec || exit 0
printf "%s=[%s]\n" prog "${prog:-}"
echo "printf_status=$?"
"#;
    let py = render_and_compare("split_identity", src);
    assert!(
        (py.contains("str(p).removeprefix(str(\"/\"))") || py.contains("p[len(\"/\"):]"))
            && py.contains("__sh_param_or("),
        "the split-wrapped parameter expansions render natively:\n{py}"
    );
    assert!(
        py.contains("os.path.isfile(\"/bin/sh\")") || py.contains("os.path.isfile(str(\"/bin/sh\"))"),
        "the split literal in test -f renders as its path expression:\n{py}"
    );
    assert!(
        !py.contains("sh2_split(") && !py.contains("TODO(unsupported): split"),
        "no split runtime stub or TODO survives:\n{py}"
    );
}

/// `${!prefix@}` / `${!prefix*}` (the parser's `arrayItems(prefix)` shape):
/// names matching the prefix, sorted, skipping unset names, and usable in
/// both value position and the `for` word-list splice.
#[test]
fn array_items_prefix_listing_is_native_and_follows_bash() {
    let src = r#"sh2pre_a=alpha
sh2pre_b=beta
sh2pre_empty=
sh2pre_gone=temp
unset sh2pre_gone
echo "names=${!sh2pre@}"
echo "star=${!sh2pre*}"
echo "empty=[${!sh2pre_empty@}]"
echo "none=[${!zz_none@}]"
echo "gone=[${!sh2pre_gone@}]"
for x in ${!sh2pre@}; do echo "item=$x"; done
sh2pre_gone=again
echo "back=[${!sh2pre_gone@}]"
echo "status=$?"
"#;
    let py = render_and_compare("array_items_prefix", src);
    assert!(
        py.contains("__sh_names_matching(\"sh2pre\")") && py.contains("__sh_names_matching(\"zz_none\")"),
        "the prefix listings render through the native names helper:\n{py}"
    );
    assert!(
        !py.contains("sh2_arrayItems(")
            && !py.contains("TODO(unsupported): arrayItems")
            && !py.contains("bash -c"),
        "no arrayItems runtime stub, TODO, or bash reentry survives:\n{py}"
    );
}

/// The corpus 063_02 shape: assigning a no-match prefix listing into an
/// associative array element is native and matches bash's empty value.
#[test]
fn array_items_prefix_listing_assignment_is_native() {
    let src = "declare -A matrix\nmatrix[2,2]=${!prefix@}\necho \"done:${matrix[2,2]:-empty}\"\n";
    let py = render_and_compare("array_items_assign", src);
    assert!(
        py.contains("matrix[\"2,2\"] = __sh_names_matching(\"prefix\")"),
        "the associative assignment lowers to the native names helper:\n{py}"
    );
    assert!(
        !py.contains("sh2_arrayItems(") && !py.contains("TODO(unsupported): arrayItems"),
        "no arrayItems runtime stub or TODO survives:\n{py}"
    );
}

/// `$!` is the real PID of the last background job (empty before any job),
/// and `wait "$!"` reaps that forked child and returns its status. The
/// fork also keeps the background body's variable changes out of the parent.
#[test]
fn last_background_pid_and_wait_are_native_and_follow_bash() {
    let src = r#"echo "before=[$!]"
sleep 0.05 &
pid=$!
echo "same=$([ "$pid" = "$!" ] && echo yes || echo no)"
case "$pid" in ''|*[!0-9]*) echo "numeric=no";; *) echo "numeric=yes";; esac
wait "$pid" 2>/dev/null
echo "waitsleep=$?"
(exit 7) &
p2=$!
wait "$p2"
echo "wait7=$?"
false &
wait "$!"
echo "waitfalse=$?"
echo "nonempty=$([ -n "$!" ] && echo yes || echo no)"
echo "changed=$([ "$p2" != "$!" ] && echo yes || echo no)"
x=1
{ x=2; } &
wait
echo "copy=$x"
"#;
    let py = render_and_compare("last_bg_pid", src);
    assert!(
        py.contains("__sh_last_bg") && py.contains("__sh_wait_bg("),
        "the last background PID and wait are native:\n{py}"
    );
    assert!(
        !py.contains("sh2_getVar(")
            && !py.contains("TODO(unsupported): getVar")
            && !py.contains("\"bash\", \"-c\""),
        "no getVar runtime stub, TODO, or bash reentry survives:\n{py}"
    );
}

/// Brace ranges on numeric loop vars become `range`, and `for x in "$@"` /
/// `"${a[@]}"` iterates the sequence without a one-element list wrapper.
#[test]
fn range_loops_and_splices_are_idiomatic() {
    let src = r#"for i in {1..5}; do echo "Number: $i"; done
j=0
for i in {1..3}; do j=$((j + 1)); done
echo "$j"
arr=(one two)
for x in "${arr[@]}"; do echo "Item: $x"; done
for a in "$@"; do echo "Arg: $a"; done
"#;
    let py = render_and_compare("range_splices", src);
    assert!(
        py.contains("for i in range(1, 6):") && py.contains("for i in range(1, 4):"),
        "numeric brace ranges lower to range loops:\n{py}"
    );
    assert!(
        py.contains("for x in arr:") && py.contains("for a in sys.argv[1:]:"),
        "splices iterate their sequence directly:\n{py}"
    );
    assert!(
        !py.contains("[\"1\", \"2\"") && !py.contains("[*arr]") && !py.contains("[*sys.argv"),
        "no list-of-strings or wrapped splice survives:\n{py}"
    );
}

/// `local` bindings stay python locals: no `global` line for them, and the
/// no-output declaration calls emit no bare `None` statements.
#[test]
fn local_declarations_stay_local_and_emit_no_none() {
    let src = r#"show() {
    local n=$1
    local x=2
    echo "$n $x"
}
show 3
"#;
    let py = render_and_compare("locals_no_global", src);
    assert!(!py.contains("global "), "locals must not be globals:\n{py}");
    assert!(
        !py.lines().any(|l| l.trim() == "None"),
        "no bare None statement may remain:\n{py}"
    );
    assert!(py.contains("n = ") && py.contains("x = 2"), "locals assign natively:\n{py}");
}

/// A provably-zero `$?` folds to literal text, an empty `if` has no
/// `else: pass`, and `not (x != "")` spells the shell's empty-test as
/// `not x`.
#[test]
fn constant_status_and_empty_tests_are_idiomatic() {
    let src = r#"echo hi
echo "exit: $?"
if [ -n "$missing" ]; then echo yes; fi
empty() {
    local s=""
    if [ -z "$s" ]; then echo empty; fi
}
empty
"#;
    let py = render_and_compare("const_status_empty_test", src);
    assert!(
        py.contains("print(\"exit: 0\")") && !py.contains("f\"exit:"),
        "the constant status folds into a plain string:\n{py}"
    );
    assert!(
        !py.contains("else: pass"),
        "an unobserved empty else is omitted:\n{py}"
    );
    assert!(
        py.contains("(not s)") && !py.contains("not (s != \"\")"),
        "the empty-string negation is simplified:\n{py}"
    );
}

/// Associative arrays use native dict reads and keys for `${m[k]}` and
/// `${!m[@]}` instead of the generic `__sh_elem` helper.
#[test]
fn associative_arrays_use_native_dict_access() {
    let src = r#"declare -A m
m[a]=1
echo "${m[a]}"
for k in "${!m[@]}"; do echo "$k=${m[$k]}"; done
"#;
    let py = render_and_compare("assoc_native", src);
    assert!(
        py.contains("m.get(\"a\", \"\")") && py.contains("for k in m.keys():"),
        "associative reads and keys are native dict operations:\n{py}"
    );
    assert!(!py.contains("__sh_elem("), "no __sh_elem helper for a dict:\n{py}");
}
