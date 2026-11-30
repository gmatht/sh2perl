//! The differential fuzz net's CLI — see `debashl::fuzz_net` for the machinery,
//! the grammar, the documented default corpus and what a failure means.
//!
//! ```text
//! cargo run --release --bin rust_fuzz                       # the gate, 8x36=288
//! cargo run --release --bin rust_fuzz -- --cases 120 --seed 7
//! cargo run --release --bin rust_fuzz -- --regress          # committed fixtures
//! cargo run --release --bin rust_fuzz -- --script case.sh   # replay one program
//! ```

fn main() {
    debashl::fuzz_net::cli();
}
