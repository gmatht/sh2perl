//! W7 process-seam witnesses — same shape as `w6_tests.rs`.
//!
//! Each witness: parse the source, render it to Python, run it under bash AND
//! python3, require identical stdout AND exit status, then assert the rendered
//! Python contains the expected native helper and rejects the bash -c seam.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn render_and_compare(name: &str, src: &str) -> String {
    let cmds = crate::Parser::new(src).parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = crate::python_backend::shir_to_python(&prog);
    let base = std::env::temp_dir().join(format!("w7_probe_{name}"));
    let _ = std::fs::create_dir(&base);
    let sh = base.join("t.sh");
    let pyf = base.join("t.py");
    std::fs::write(&sh, src).unwrap();
    std::fs::write(&pyf, &py).unwrap();
    let sh_r = run_cmd(&["bash", "--norc", sh.to_str().unwrap()], &base, true, true);
    let py_r = run_cmd(&["python3", pyf.to_str().unwrap()], &base, true, true);
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(
        sh_r.stdout,
        py_r.stdout,
        "{name}: stdout mismatch\nbash: {:?}\npython: {:?}\nrender:\n{}",
        sh_r.stdout,
        py_r.stdout,
        py
    );
    assert_eq!(
        sh_r.code,
        py_r.code,
        "{name}: exit mismatch\nbash: {:?}\npython: {:?}\nrender:\n{}",
        sh_r.code,
        py_r.code,
        py
    );
    py
}

struct RunOut {
    code: Option<i32>,
    stdout: String,
}

fn run_cmd(argv: &[&str], cwd: &Path, capture_stdout: bool, _capture_stderr: bool) -> RunOut {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    cmd.current_dir(cwd);
    cmd.stdout(if capture_stdout { Stdio::piped() } else { Stdio::inherit() });
    cmd.stderr(Stdio::inherit());
    let child = cmd.spawn().unwrap();
    let out = child.wait_with_output().unwrap();
    RunOut {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
    }
}

/// `063_18_complex_here_string`: a herestring with a nested command substitution
/// as its payload. The literal-argv herestring should render as a `__sh_here`
/// statement, not a `bash -c` seam.
#[test]
fn complex_here_string_runs_and_keeps_rc() {
    let src =
        std::fs::read_to_string(std::path::Path::new("examples/063_18_complex_here_string.sh"))
            .expect("read example");
    let py = render_and_compare("063_18_complex_here_string", &src);
    assert!(py.contains("__sh_here(["), "{py} missing __sh_here([...])");
    assert!(!py.contains("__sh_bash_in("), "{py} contains __sh_bash_in(");
    assert!(!py.contains("\"bash\", \"-c\""), "{py} contains bash -c");
}

/// `parse-herestring`: a grep with a herestring payload. The literal-argv
/// herestring should render as a `__sh_here` statement with rc preserved.
#[test]
fn parse_herestring_runs_and_keeps_rc() {
    let src =
        std::fs::read_to_string(std::path::Path::new("examples/parse-herestring.sh"))
            .expect("read example");
    let py = render_and_compare("parse-herestring", &src);
    assert!(py.contains("__sh_here(["), "{py} missing __sh_here([...])");
    assert!(!py.contains("__sh_bash_in("), "{py} contains __sh_bash_in(");
    assert!(!py.contains("\"bash\", \"-c\""), "{py} contains bash -c");
}

/// A herestring with a stdout redirect to /dev/null: `cmd >/dev/null <<< data`.
/// The literal-argv herestring with an output target should render as a
/// `__sh_here(..., __out=open(p, "w"))` statement.
#[test]
fn herestring_to_devnull_runs_and_keeps_rc() {
    let src = "cat >/dev/null <<< \"hello world\"\n";
    let py = render_and_compare("herestring_to_devnull", src);
    assert!(py.contains("__sh_here(["), "{py} missing __sh_here([...])");
    assert!(!py.contains("__sh_bash_in("), "{py} contains __sh_bash_in(");
    assert!(!py.contains("\"bash\", \"-c\""), "{py} contains bash -c");
}

/// Live bash-vs-python witness for the M6b file predicates (`-O`, `-G`,
/// `-N`, `-nt`, `-ot`, `-ef`) with literal paths.
///
/// All six predicates render natively via `test_render`'s native arms:
/// single-operand (`-O`/`-G`/`-N`) via `unary_fs_test`, binary (`-nt`/`-ot`/`-ef`)
/// via the `[a, op, b]` match arm that calls `fs_predicate::parse`. The witness
/// uses well-formed syntax (`[ a -nt b ]`, not `[ -nt a b ]`) so the stored
/// expression arrives in the shape `test_render` expects.
///
/// Coverage:
/// - the three single-operand predicates (`-O`/`-G`/`-N`) assert native and
///   assert the rendered Python contains the native helpers;
/// - the three binary predicates (`-nt`/`-ot`/`-ef`) assert native (no
///   `__sh_bash` fallback) and assert the bash and python3 stdout/exit match.
#[test]
fn fs_predicate_live_witness() {
    let base = std::env::temp_dir().join(format!("w7_fs_{}", std::process::id()));
    let _ = std::fs::create_dir(&base);
    let old_f = base.join("old");
    let new_f = base.join("new");
    let missing = base.join("missing");
    std::fs::write(&old_f, "x").ok();
    std::fs::write(&new_f, "x").ok();
    if let Ok(f) = std::fs::File::open(&old_f) {
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
        ));
    }
    if let Ok(f) = std::fs::File::open(&new_f) {
        let _ =
            f.set_times(std::fs::FileTimes::new().set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(2),
            ));
    }
    #[cfg(unix)]
    {
        std::fs::remove_file(&new_f).ok();
        std::fs::hard_link(&old_f, &new_f).ok();
    }
    let old_s = old_f.display().to_string();
    let new_s = new_f.display().to_string();
    let miss_s = missing.display().to_string();
    // All six predicates with literal paths render natively.
    let src = format!(
        "[ -O {old} ] && echo owned || echo not_owned\n\
         [ -G {old} ] && echo group || echo not_group\n\
         [ -N {new} ] && echo modified || echo not_modified\n\
         [ -O {miss} ] && echo miss_owned || echo miss_not_owned\n\
         [ -G {miss} ] && echo miss_group || echo miss_not_group\n\
         [ -N {miss} ] && echo miss_modified || echo miss_not_modified\n\
         [ {old} -nt {new} ] && echo bin_newer || echo bin_not_newer\n\
         [ {old} -ot {new} ] && echo bin_older || echo bin_not_older\n\
         [ {old} -ef {new} ] && echo bin_same || echo bin_diff\n",
        old = old_s,
        new = new_s,
        miss = miss_s,
    );
    let sh_path = base.join("t.sh");
    let pyf_path = base.join("t.py");
    std::fs::write(&sh_path, &src).unwrap();
    let cmds = crate::Parser::new(&src).parse().expect("parse");
    let prog = crate::shir::ast_to_ir(&cmds);
    let py = crate::python_backend::shir_to_python(&prog);
    std::fs::write(&pyf_path, &py).unwrap();
    let sh_r = run_cmd(&["bash", "--norc", sh_path.to_str().unwrap()], &base, true, true);
    let py_r = run_cmd(&["python3", pyf_path.to_str().unwrap()], &base, true, true);
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(
        sh_r.stdout.trim(),
        py_r.stdout.trim(),
        "fs predicate stdout mismatch\nbash: {:?}\npython: {:?}\nrender:\n{}",
        sh_r.stdout.trim(),
        py_r.stdout.trim(),
        py
    );
    assert_eq!(
        sh_r.code,
        py_r.code,
        "fs predicate exit mismatch\nbash: {:?}\npython: {:?}\nrender:\n{}",
        sh_r.code,
        py_r.code,
        py
    );
    // All six predicates must be native (no __sh_bash fallback).
    // Single-operand: -O/-G/-N
    assert!(
        py.contains("os.geteuid"),
        "{py} missing -O native (os.geteuid)"
    );
    assert!(
        py.contains("os.getegid"),
        "{py} missing -G native (os.getegid)"
    );
    assert!(py.contains("st_mtime"), "{py} missing -N native (st_mtime)");
    assert!(
        py.contains("s := os.stat"),
        "{py} missing -N walrus form"
    );
    // Binary: -nt/-ot/-ef — these must NOT fall back to __sh_bash
    assert!(
        py.contains("os.path.getmtime"),
        "{py} missing -nt/-ot native (os.path.getmtime)"
    );
    assert!(
        py.contains("os.path.samefile"),
        "{py} missing -ef native (os.path.samefile)"
    );
    // None of the predicate lines may use __sh_bash
    for line in py.lines() {
        if line.contains("os.geteuid")
            || line.contains("os.getegid")
            || line.contains("st_mtime")
            || line.contains("os.path.getmtime")
            || line.contains("os.path.samefile")
        {
            assert!(
                !line.contains("__sh_bash"),
                "{line} is a predicate but falls back to bash"
            );
        }
    }
    // The raw bash text forms must not appear
    assert!(!py.contains("[ -O "), "{py} contains raw [ -O text");
    assert!(!py.contains("[ -G "), "{py} contains raw [ -G text");
    assert!(!py.contains("[ -N "), "{py} contains raw [ -N text");
    assert!(!py.contains("[ "), "{py} contains raw [ text");
}

/// Bash-vs-python3 witness for the `-N` walrus form (`s := os.stat`).
/// The `-N` predicate renders as `(os.path.exists(p) and (s := os.stat(p)).st_mtime > s.st_atime)`.
/// This test confirms that form matches bash on a file whose mtime and atime differ
/// (the walrus form calls `os.stat` once, not twice).
#[test]
fn n_walrus_matches_bash() {
    let base = std::env::temp_dir().join(format!("w7_n_{}", std::process::id()));
    let _ = std::fs::create_dir(&base);
    let f = base.join("f");
    std::fs::write(&f, "x").ok();
    if let Ok(f) = std::fs::File::open(&f) {
        let _ = f.set_times(std::fs::FileTimes::new()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(2))
            .set_accessed(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1)));
    }
    let src = format!("[ -N {f} ] && echo modified || echo not_modified\n", f = f.display().to_string());
    let py = render_and_compare("n_walrus", &src);
    assert!(py.contains("s := os.stat"), "{py} missing walrus form");
    assert!(!py.contains("__sh_bash"), "{py} falls back to bash");
}

/// Diagnostic probe for the M6b fs-predicate seam.
///
/// Asserts the stored test expression renders natively (Some) for
/// well-formed binary and single-operand predicates, and returns None
/// for malformed operator-first forms.
#[test]
fn w7_fs_predicate_probe() {
    // Well-formed binary predicates: should render natively (Some)
    assert!(probe("[ /a -nt /b ]", false).is_some(), "[ /a -nt /b ] should render natively");
    assert!(probe("[ /a -ot /b ]", false).is_some(), "[ /a -ot /b ] should render natively");
    assert!(probe("[ /a -ef /b ]", false).is_some(), "[ /a -ef /b ] should render natively");
    // Well-formed single-operand predicates: should render natively (Some)
    assert!(probe("[ -O /dev/null ]", false).is_some(), "[ -O /dev/null ] should render natively");
    assert!(probe("[ -G /dev/null ]", false).is_some(), "[ -G /dev/null ] should render natively");
    assert!(probe("[ -N /dev/null ]", false).is_some(), "[ -N /dev/null ] should render natively");
    // Double-bracket forms: should render natively (Some)
    assert!(probe("[[ /a -nt /b ]]", true).is_some(), "[[ /a -nt /b ]] should render natively");
    assert!(probe("[[ /a -ot /b ]]", true).is_some(), "[[ /a -ot /b ]] should render natively");
    assert!(probe("[[ /a -ef /b ]]", true).is_some(), "[[ /a -ef /b ]] should render natively");
    // Malformed forms (operator first): should NOT render natively (None)
    assert!(probe("[ -nt /a/b ]", false).is_none(), "[ -nt /a/b ] should NOT render natively");
    assert!(probe("[ -ot /a/b ]", false).is_none(), "[ -ot /a/b ] should NOT render natively");
    assert!(probe("[ -ef /a/b ]", false).is_none(), "[ -ef /a/b ] should NOT render natively");
}

fn probe(src: &str, dbl: bool) -> Option<String> {
    let cmds = crate::Parser::new(src).parse().expect("parse");
    let _prog = crate::shir::ast_to_ir(&cmds);
    let _py = crate::python_backend::shir_to_python(&_prog);

    let te = cmds
        .iter()
        .find_map(|c| match c {
            crate::ast::Command::TestExpression(t) => Some(t.expression.clone()),
            _ => None,
        });
    let _te_str = te.as_deref().unwrap_or("(no TestExpression found)");

    let _toks = crate::python_backend::Render::test_tokens(_te_str);

    let mut r = crate::python_backend::Render::default();
    r.test_render(_te_str, dbl)
}

