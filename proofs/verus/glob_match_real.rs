// REAL-CODE PROOF of `src/shir_passes/glob_match.rs` — the shipped pass file
// is compiled into this proof crate with `#[path = ...]` and its real
// `fnmatch_equivalent`, `can_lower`, `changes_shopt_in` and
// `program_changes_shopt` bodies carry `#[cfg_attr(verus_only,
// verus_spec(...))]` contracts.
//
// PROVED (for every pattern string, debug string and program):
//   * `fnmatch_equivalent(pat)` is true exactly when `pat` contains none of
//     the five rejected constructs: `\`, `$'`, NUL, `[^`, `[:`.
//   * `can_lower(pat, changed)` is `!changed && fnmatch_equivalent(pat)`.
//   * `changes_shopt_in(debug)` is true exactly when `debug` contains
//     `"shopt"` (with the quotes).
//   * `program_changes_shopt(prog)` passes the debug text of `prog` to
//     `changes_shopt_in`.
//
// TRUSTED BOUNDARY (not proved here):
//   * `contains_char` and `contains_str` are `external_body` in the shipped
//     file: Verus does not model `str::contains`, so their contracts
//     (`spec_contains_char`, `spec_contains_str`) are assumed;
//   * `program_debug` is `external_body`: `format!("{prog:?}")` is not
//     modelled, so `spec_program_debug` is assumed;
//   * the stub `IrProgram` stands for the real IR program type;
//   * the vstd specs for String/str primitives.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/glob_match_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[derive(Debug)]
pub struct IrProgram;

} // verus!
}

verus! {

pub uninterp spec fn spec_contains_char(s: Seq<char>, ch: char) -> bool;
pub uninterp spec fn spec_contains_str(s: Seq<char>, needle: Seq<char>) -> bool;

pub open spec fn spec_fnmatch_equivalent(pat: Seq<char>) -> bool {
    !(spec_contains_char(pat, '\\')
        || spec_contains_str(pat, "$'"@)
        || spec_contains_char(pat, '\0')
        || spec_contains_str(pat, "[^"@)
        || spec_contains_str(pat, "[:"@))
}

pub open spec fn spec_can_lower(pat: Seq<char>, program_changes_shopt: bool) -> bool {
    !program_changes_shopt && spec_fnmatch_equivalent(pat)
}

pub open spec fn spec_changes_shopt_in(debug: Seq<char>) -> bool {
    spec_contains_str(debug, "\"shopt\""@)
}

pub uninterp spec fn spec_program_debug(prog: ir::IrProgram) -> Seq<char>;

pub open spec fn spec_program_changes_shopt(prog: ir::IrProgram) -> bool {
    spec_changes_shopt_in(spec_program_debug(prog))
}

#[path = "../../src/shir_passes/glob_match.rs"]
mod real;

} // verus!

fn main() {}
