// REAL-CODE PROOF of `src/shir_passes/fs_predicate.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `parse` and `is_binary` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts.
//
// PROVED (for every flag string and predicate):
//   * `parse(flag)` returns exactly the six mappings:
//       `-nt` -> Newer, `-ot` -> Older, `-ef` -> SameFile,
//       `-O` -> OwnedByUid, `-G` -> OwnedByGid, `-N` -> ModifiedSinceRead,
//     and `None` for every other string.
//   * `is_binary(p)` is true exactly for Newer / Older / SameFile, and false
//     for the three unary predicates.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str primitives.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/fs_predicate_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

verus! {

pub open spec fn spec_parse(flag: Seq<char>) -> Option<real::FsPredicate> {
    if flag == "-nt"@ {
        Some(real::FsPredicate::Newer)
    } else if flag == "-ot"@ {
        Some(real::FsPredicate::Older)
    } else if flag == "-ef"@ {
        Some(real::FsPredicate::SameFile)
    } else if flag == "-O"@ {
        Some(real::FsPredicate::OwnedByUid)
    } else if flag == "-G"@ {
        Some(real::FsPredicate::OwnedByGid)
    } else if flag == "-N"@ {
        Some(real::FsPredicate::ModifiedSinceRead)
    } else {
        None
    }
}

pub open spec fn spec_is_binary(p: real::FsPredicate) -> bool {
    match p {
        real::FsPredicate::Newer => true,
        real::FsPredicate::Older => true,
        real::FsPredicate::SameFile => true,
        real::FsPredicate::OwnedByUid => false,
        real::FsPredicate::OwnedByGid => false,
        real::FsPredicate::ModifiedSinceRead => false,
    }
}

#[path = "../../src/shir_passes/fs_predicate.rs"]
mod real;

} // verus!

fn main() {}
