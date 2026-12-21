//! W7 — file predicates as a shared verdict (M6b).
//!
//! `[ a -nt b ]`, `-ot`, `-ef`, `-O`, `-G` and `-N` are the six `test` flags
//! the python renderer has no arm for, so each one used to become a
//! `__sh_bash("[ a -nt b ]")` seam. The *semantics* are bash's and belong in
//! one place; the spelling is the renderer's.
//!
//! Bash's rules, which are not all "stat and compare":
//!
//! - `a -nt b` is true when `a` exists and (`b` does not or `mtime(a)` is
//!   newer). A missing operand is *not* an error, and `stat` would raise.
//! - `a -ot b` is the mirror: true when `b` exists and (`a` does not or
//!   `mtime(a)` is older).
//! - `a -ef b` is true when both name the same device+inode (`samefile`).
//! - `-O` / `-G` are the *effective* uid/gid (`geteuid`/`getegid`), and a
//!   missing file is false, not an exception.
//! - `-N` is `mtime > atime` (the file was modified since it was last read).
//!
//! Every variant takes the existing rendered operand strings; this module
//! decides only which flag means which test.

/// The six file predicates python can spell natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsPredicate {
    /// `-nt` — the left operand is newer (or the right one is missing).
    Newer,
    /// `-ot` — the left operand is older (or the right one is missing).
    Older,
    /// `-ef` — both operands are the same inode.
    SameFile,
    /// `-O` — owned by the effective uid.
    OwnedByUid,
    /// `-G` — group is the effective gid.
    OwnedByGid,
    /// `-N` — modified since it was last read.
    ModifiedSinceRead,
}

/// Map a `test` flag to its predicate. `None` means "not one of these six"
/// (the caller keeps whatever fallback it had).
pub fn parse(flag: &str) -> Option<FsPredicate> {
    Some(match flag {
        "-nt" => FsPredicate::Newer,
        "-ot" => FsPredicate::Older,
        "-ef" => FsPredicate::SameFile,
        "-O" => FsPredicate::OwnedByUid,
        "-G" => FsPredicate::OwnedByGid,
        "-N" => FsPredicate::ModifiedSinceRead,
        _ => return None,
    })
}

/// Does this predicate consume two operands (`a OP b`) rather than one?
pub fn is_binary(p: FsPredicate) -> bool {
    matches!(p, FsPredicate::Newer | FsPredicate::Older | FsPredicate::SameFile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_maps() {
        assert_eq!(parse("-nt"), Some(FsPredicate::Newer));
        assert_eq!(parse("-ot"), Some(FsPredicate::Older));
        assert_eq!(parse("-ef"), Some(FsPredicate::SameFile));
        assert_eq!(parse("-O"), Some(FsPredicate::OwnedByUid));
        assert_eq!(parse("-G"), Some(FsPredicate::OwnedByGid));
        assert_eq!(parse("-N"), Some(FsPredicate::ModifiedSinceRead));
    }

    #[test]
    fn neighbouring_tests_are_not_predicates() {
        for f in ["-f", "-d", "-e", "-s", "-r", "-w", "-x", "-L", "-ntx", "nt", ""] {
            assert_eq!(parse(f), None, "{f} is not a predicate");
        }
    }

    #[test]
    fn arity_splits_three_and_one() {
        assert!(is_binary(FsPredicate::Newer));
        assert!(is_binary(FsPredicate::Older));
        assert!(is_binary(FsPredicate::SameFile));
        assert!(!is_binary(FsPredicate::OwnedByUid));
        assert!(!is_binary(FsPredicate::OwnedByGid));
        assert!(!is_binary(FsPredicate::ModifiedSinceRead));
    }
}
