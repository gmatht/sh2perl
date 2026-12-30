//! Bash's **bad substitution**: an expansion bash refuses to evaluate at all.
//!
//! `${!p*[@]:0:3}` is not "the empty string" — bash prints
//! `<program>: line N: ${!p*[@]:0:3}: bad substitution` on stderr, prints
//! nothing for that command, gives it status 1, and continues with the script
//! (a script that ENDS on one exits 1, because its last command failed).
//!
//! The frontend hands the expansion over as `param("slice", NAME, off, len)`
//! with the subscript folded into NAME, so the renderer has to decide from
//! the name alone. Measured against bash 5.2 (every form below was run):
//!
//! | expansion        | bash                                         |
//! |------------------|----------------------------------------------|
//! | `${!p*}`         | ok — names matching the prefix                |
//! | `${!p@}`         | ok — same, split as `$@`                      |
//! | `${!a[@]}`       | ok — the indices/keys                         |
//! | `${!p*:0:2}`     | bad substitution                              |
//! | `${!p*[@]}`      | bad substitution                              |
//! | `${!ref:0:2}`    | bad substitution (an indirect read)           |
//! | `${!a[@]:0:1}`   | NOT this one — bash evaluates it and then     |
//! |                  | fails on "invalid variable name" (still       |
//! |                  | status 1 and no stdout, but a different error) |
//!
//! So the shared verdict here is narrow on purpose: *a slice applied to a
//! `!`-prefixed name* is a bad substitution. The `!a[@]` variant above is the
//! one case with a different message, and it is not this predicate's job to
//! claim it (it renders through the keys/indices arm instead).

/// Is a `param("slice", NAME, …)` a substitution bash refuses outright?
///
/// `NAME` is the expansion's name word, with any `[@]`/`[*]` subscript folded
/// into it (`!p*`, `!ref`, `!p*[@]`).
pub fn slice_is_refused(name: &str) -> bool {
    // `!x` = an indirect read, `!p*`/`!p@` = a variable-NAME listing; bash
    // cannot slice either. A bare `!` is `$!`-like and not this shape.
    name.starts_with('!') && name.len() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sliced_name_listing_or_indirect_read_is_refused() {
        for n in ["!p*", "!p@", "!ref", "!p*[@]", "!prefix*"] {
            assert!(slice_is_refused(n), "{n} cannot be sliced");
        }
    }

    #[test]
    fn plain_names_and_bare_bang_are_not_this_verdict() {
        for n in ["p", "p*", "@", "*", "!", "", "a[0]", "m[key]"] {
            assert!(!slice_is_refused(n), "{n} is not a `!`-name slice");
        }
    }
}
