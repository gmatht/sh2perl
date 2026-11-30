//! In-repo differential harness: bash vs emitted Perl (Tier 2 item 6).
//!
//! Wraps `tests/bash-parity.sh` so the gate is reachable from `cargo test`.
//! `#[ignore]`d: shells out over every `examples/*.sh` (~2 min), so it is
//! excluded from the default run but exercised by CI via
//! `cargo test --test differential_harness -- --ignored`.
//! See `tests/bash-parity.sh` for the full contract.

use std::process::Command;

#[ignore = "shells out to bash/perl over every examples/*.sh; ~2 min"]
#[test]
fn bash_parity_full_sweep() {
    let status = Command::new("bash")
        .args(["tests/bash-parity.sh", "--all"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("spawn bash-parity.sh --all");
    assert!(status.success(), "bash-parity.sh --all failed: {status}");
}