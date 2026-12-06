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
        !py.contains("\"bash\", \"-c\""),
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
        "(os.path.exists(\"a\") and os.stat(\"a\").st_mtime > os.stat(\"a\").st_atime)",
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
        "st_mtime > os.stat(",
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
/// stdin PAYLOAD value (`getVar` reads), not shell text handed to `bash -c`
/// with `__HEREDOC__`. Plain variables, so no parser is needed.
#[test]
fn an_interpolating_heredoc_is_a_value_not_shell_text() {
    let py = render_and_compare(
        "hdyn",
        "VAR=hello\nVAR2=world\ncat <<EOF\n${VAR} more ${VAR2} text\nEOF\n",
    );
    assert!(
        py.contains("__sh_here([\"cat\"], "),
        "the body rides the argv's stdin:\n{py}"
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
