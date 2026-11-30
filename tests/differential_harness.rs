//! In-repo differential harness: bash vs emitted Perl (Tier 2 item 6).
//!
//! Wraps `tests/bash-parity.sh` so the gate is reachable from `cargo test`
//! instead of only from a shell invocation. The test is `#[ignore]`d: it
//! shells out to bash/perl over every `examples/*.sh` and takes ~2 minutes,
//! so it is not part of the default `cargo test` run, but
//! `cargo test --test differential_harness -- --ignored` (or CI) exercises
//! it.
//!
//! The script itself is the implementation; this file is only the cargo
//! entry point. See `tests/bash-parity.sh` for the full contract. Run with a
//! single test thread (`--test-threads=1`) if combined with other ignored
//! tests that also build `perl_backend`.

use std::process::Command;

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[ignore = "shells out to bash/perl over every examples/*.sh; ~2 min"]
#[test]
fn bash_parity_full_sweep() {
    let status = Command::new("bash")
        .arg("tests/bash-parity.sh")
        .arg("--all")
        .current_dir(root())
        .status()
        .expect("spawn bash-parity.sh --all");
    assert!(status.success(), "bash-parity.sh --all failed: {status}");
}