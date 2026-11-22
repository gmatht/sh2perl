//! Regression: a shell function defined TWICE did not compile.
//!
//! ## The failure
//!
//! ```bash
//! sq() { echo 3; }
//! sq() { echo 4; }
//! v=$(sq); echo "v=$v"
//! ```
//!
//! bash prints `v=4` — the later definition replaces the earlier one.
//! The C renderer emitted one `static void sq(void)` PER definition, so
//! `gcc` refused the program outright:
//!
//! ```text
//! t.c:9: error: redefinition of 'sq'
//! ```
//!
//! A program bash runs fine became unbuildable, with no diagnostic from
//! the compiler proper. This was found by modelling `direct_calls` in
//! Verus (`proofs/verus/direct_calls.rs`): the transform has since refused
//! a *capture* of a redefined name, but a plain call still reached the
//! renderer and still failed to build (BUGS_FOUND.md entry 12).
//!
//! ## The fix
//!
//! bash's live definition at any point is the most recent one, so the
//! renderer now emits the LAST definition under the plain name and the
//! superseded bodies `#if 0`-inert (their codegen effects — site and
//! capture helpers, runtime flags — still happen exactly as before, so no
//! other program's output can change). A call BETWEEN two definitions
//! still reaches the final body where bash reaches the earlier one; that
//! residual is recorded in BUGS_FOUND.md entry 12 and needs
//! definition-scoped dispatch (unique symbols plus a per-statement
//! binding), not a text-level tweak.
//!
//! Vehicle matches `c_growable_value.rs` (parse → `ast_to_ir` →
//! `shir_to_c` → gcc → run), and every case compares stdout byte-for-byte
//! against `bash`; needs gcc and bash.

use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch() -> std::path::PathBuf {
    let id = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "c_fn_redef_{}_{id}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn assert_matches_bash_named(script: &str, name: &str) {
    let cmds = debashl::Parser::new(script).parse().expect("parse shell");
    let prog = debashl::shir::ast_to_ir(&cmds);
    let c = debashl::c_backend::shir_to_c(&prog);
    assert!(
        !c.contains("#error"),
        "{name}: renderer refused:\n{}",
        c.lines()
            .filter(|l| l.contains("#error"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let dir = scratch();
    let src = dir.join("t.c");
    let bin = dir.join("t");
    std::fs::File::create(&src)
        .expect("write C")
        .write_all(c.as_bytes())
        .expect("write C");
    // `-lgmp` for the same reason as `c_fn_multi_call`: a rendered slurp of
    // bigint-touching code links the C runtime's gmp helpers.
    let cc = Command::new("gcc")
        .arg(&src)
        .args(["-lgmp", "-lm"])
        .arg("-o")
        .arg(&bin)
        .output()
        .expect("run gcc");
    assert!(
        cc.status.success(),
        "gcc failed on {name} (a program bash runs):\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(&bin).output().expect("run C binary");
    let _ = std::fs::remove_dir_all(&dir);

    let bash = Command::new("bash")
        .arg("-c")
        .arg(script)
        .output()
        .expect("run bash");
    assert!(bash.status.success(), "bash failed on {name}: {bash:?}");

    assert_eq!(
        run.stdout, bash.stdout,
        "\n  case:   {name}\n  script: {script}\n  bash: {:?}\n  C:     {:?}",
        String::from_utf8_lossy(&bash.stdout),
        String::from_utf8_lossy(&run.stdout),
    );
}

fn assert_matches_bash(script: &str) {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    assert_matches_bash_named(script, &format!("anon{id}"));
}

// ── The defect ──────────────────────────────────────────────────────

/// The measured probe from BUGS_FOUND entry 12: the capture of a
/// redefined function. bash prints `v=4`.
#[test]
fn capture_of_a_redefined_function_builds_and_matches_bash() {
    assert_matches_bash("sq() { echo 3; }\nsq() { echo 4; }\nv=$(sq)\necho \"v=$v\"\n");
}

/// The plain call path — the one the transform's refusal did NOT cover.
#[test]
fn plain_call_to_a_redefined_function_builds_and_matches_bash() {
    assert_matches_bash("sq() { echo 3; }\nsq() { echo 4; }\nsq\n");
}

/// Three definitions, the last one carrying a parameter: the live
/// definition is the last, and its arguments flow like any other.
#[test]
fn three_definitions_take_the_last_body() {
    assert_matches_bash(
        "f() { echo one; }\nf() { echo two; }\nf() { echo \"three $1\"; }\nf x\nv=$(f y)\necho \"[$v]\"\n",
    );
}

/// A single definition must be untouched by the supersession rule (this
/// is the control: it exercises the same emission loop with count == 1).
#[test]
fn single_definition_is_unchanged() {
    assert_matches_bash("sq() { echo 3; }\nq=$(sq)\necho \"v=$q\"\nsq\n");
}
