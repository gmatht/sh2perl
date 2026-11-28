//! The differential fuzz net, under the NORMAL `cargo test` path.
//!
//! `cargo test --test fuzz_net` runs the DOCUMENTED small corpus through the
//! very CLI a human runs (`--seed N --cases M`), asserts that every generated
//! program was actually executed and matched bash, and replays every committed
//! regression fixture. There is no skip path: a missing bash/rustc/clippy makes
//! the binary exit 3 and this test fail loudly, because a net that cannot
//! compare anything must not report success.
//!
//! The wide gate is the same binary with no arguments: 8 seeds x 12 = 96
//! programs (`cargo run --release --bin rust_fuzz`). This corpus is deliberately
//! small so `cargo test` stays usable; raising it costs only time.

use std::process::Command;

/// The documented DEFAULT CORPUS under `cargo test`: 2 seeds x 4 programs.
const SEEDS: [u64; 2] = [1, 2];
const CASES: u64 = 4;

fn run_fuzz(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rust_fuzz"))
        .args(args)
        .output()
        .expect("spawn rust_fuzz");
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn differential_net_matches_bash_on_the_default_corpus() {
    for seed in SEEDS {
        let (cases, seed_s) = (CASES.to_string(), seed.to_string());
        let (rc, text) = run_fuzz(&["--seed", &seed_s, "--cases", &cases]);
        assert_eq!(rc, 0, "seed {seed}: the net is red\n{text}");
        assert!(
            text.contains(&format!("programs={CASES} executed={CASES}")),
            "seed {seed}: a generated program was not executed\n{text}"
        );
        assert!(
            text.contains(&format!("matched={CASES} diverged=0")),
            "seed {seed}: not every program matched bash\n{text}"
        );
    }
}

#[test]
fn committed_regressions_still_match_bash() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/rust_fuzz_regressions");
    let fixtures = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "sh"))
                .count()
        })
        .unwrap_or(0);
    assert!(
        fixtures > 0,
        "{} must keep the reproducer(s) this net landed; an empty directory means a \
         regression that was proved once has been deleted",
        dir.display()
    );
    let (rc, text) = run_fuzz(&["--regress"]);
    assert_eq!(rc, 0, "a committed regression no longer matches bash\n{text}");
    assert!(
        text.contains(&format!("replayed={fixtures} failed=0")),
        "expected all {fixtures} committed regression(s) to replay\n{text}"
    );
}
