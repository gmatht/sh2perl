//! glob-match — when may a literal shell pattern be `fnmatch.fnmatchcase`?
//!
//! The python backend carries one anchored matcher for `[[ s == pat ]]` and
//! `case`. It is a *dispatcher*, not a translator: it decodes `$'…'` quoting,
//! drops NUL, rewrites bash's `[^…]` negation to fnmatch's `[!…]`, rewrites a
//! backslash-quoted character to a one-element bracket expression, folds case
//! under `nocasematch`, and uses the backtracking extglob matcher only when
//! `extglob` is on — otherwise it ends in `fnmatch.fnmatchcase(s, p)`.
//!
//! So for a LITERAL pattern that needs none of those normalisations, and in a
//! program whose `extglob`/`nocasematch` are provably at the preamble's
//! defaults, the dispatcher can only ever reach its last line. Those two
//! facts are what this module decides, so a renderer can emit
//! `fnmatch.fnmatchcase` directly and drop the whole matcher (5 helper
//! definitions, ~122 emitted lines) from programs that do not need it.
//!
//! # Why the shopt verdict is program-wide
//!
//! `extglob` and `nocasematch` take effect at the MATCH SITE, and the pattern
//! is a plain string by then, so a per-site decision is not available from the
//! source. A program that never runs `shopt` cannot turn either option on: the
//! preamble initialises both to `False` and nothing else writes the state.
//! Anything else (including a `shopt` this scan cannot parse) declines the
//! lowering — the fallback is exactly today's behaviour, so the only possible
//! error is a missed optimisation.
//!
//! # What the pattern test rejects, and why
//!
//! * `\` — a shell pattern QUOTES the next character (`*\(*` is a literal
//!   paren); fnmatch has no escape and would look for a backslash.
//! * `$'` — bash decodes ANSI-C quoting inside a pattern (`*$'\x00'*` is
//!   `**`); fnmatch would match the six literal characters.
//! * NUL — the dispatcher strips it (a shell value cannot hold one) and
//!   the escape truncates the pattern there.
//! * `[^` — bash negates a bracket expression with `^`; fnmatch reads it as
//!   "a `^` or …", so the dispatcher rewrites it to `[!`.
//! * `[:` — a POSIX character class (`[[:space:]]`). fnmatch does not know
//!   the spelling either, but keeping such a site on the dispatcher is the
//!   status quo, so the lowering must not claim it.
//!
//! Everything else is the same expression on both paths: `*` and `?` match
//! any run / one character (including `/`), a bracket expression is a
//! character set, and an unmatched `[` is a literal.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::IrProgram;

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_contains_char(s@, ch),
))]
fn contains_char(s: &str, ch: char) -> bool {
    s.contains(ch)
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_contains_str(s@, needle@),
))]
fn contains_str(s: &str, needle: &str) -> bool {
    s.contains(needle)
}

/// Does `pat` mean the same thing to `fnmatch.fnmatchcase` as it does to a
/// shell, given that `extglob` and `nocasematch` are off?
///
/// Conservative: every construct the runtime matcher would rewrite is
/// rejected, so `false` only means "keep the dispatcher".
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_fnmatch_equivalent(pat@),
))]
pub fn fnmatch_equivalent(pat: &str) -> bool {
    !(contains_char(pat, '\\')
        || contains_str(pat, "$'")
        || contains_char(pat, '\0')
        || contains_str(pat, "[^")
        || contains_str(pat, "[:"))
}

/// Can `pat` be handed to `fnmatch.fnmatchcase` in a program where
/// [`program_changes_shopt`] is false?
///
/// This is the one predicate a consumer calls at a pattern site.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (!program_changes_shopt && crate::spec_fnmatch_equivalent(pat@)),
))]
pub fn can_lower(pat: &str, program_changes_shopt: bool) -> bool {
    !program_changes_shopt && fnmatch_equivalent(pat)
}

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r@ == crate::spec_program_debug(*prog),
))]
fn program_debug(prog: &IrProgram) -> String {
    format!("{prog:?}")
}

/// Does anything in `prog` change a `shopt` option?
///
/// A whole-program question by construction (see the module docs): the flags
/// are read at the match site, so a single later `shopt -s extglob` in a
/// branch the site cannot see is enough to change the meaning of an earlier
/// pattern. The scan is over the IR's debug form, the same conservative
/// device `loop_range::sole_loop_counters` uses: every call spells its callee
/// name in the text, and the only possible error is a *false positive* (a
/// string literal containing `shopt`), which merely declines the lowering.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_changes_shopt_in(crate::spec_program_debug(*prog)),
))]
pub fn program_changes_shopt(prog: &IrProgram) -> bool {
    changes_shopt_in(&program_debug(prog))
}

/// The text half of [`program_changes_shopt`], so the rule is testable
/// without building a program.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_changes_shopt_in(debug@),
))]
pub fn changes_shopt_in(debug: &str) -> bool {
    contains_str(debug, "\"shopt\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_globs_are_equivalent() {
        for pat in [
            "*.txt", "*.sh", "*", "?", "*[0-9]*", "[a-z]*", "[A-Z]", "[0-9][0-9]",
            "*llo", "i*86", "--*", "-*", "!(*.min).js", "@(a|b)", "", "file.tar.gz",
        ] {
            assert!(fnmatch_equivalent(pat), "rejected: {pat}");
        }
    }

    #[test]
    fn the_constructs_the_runtime_matcher_rewrites_are_rejected() {
        // a shell backslash QUOTES the next char; fnmatch would look for `\`
        assert!(!fnmatch_equivalent("*\\$\\(*\\)*"));
        // bash decodes ANSI-C quoting inside a pattern
        assert!(!fnmatch_equivalent("*$'\\x00'*"));
        assert!(!fnmatch_equivalent("a\0b"));
        // bash's negation spelling, which the dispatcher rewrites to `[!`
        assert!(!fnmatch_equivalent("*\\${[^}]*\\}*"));
        // POSIX classes are not fnmatch's spelling either — keep the status quo
        assert!(!fnmatch_equivalent("[[:space:]]*"));
    }

    #[test]
    fn a_program_that_never_runs_shopt_is_clean() {
        assert!(!changes_shopt_in(
            "Expr(Call { func: \"echo\", args: [Str(\"hi\", Double)] })"
        ));
        assert!(changes_shopt_in(
            "Expr(Call { func: \"shopt\", args: [Str(\"extglob\", Double), Bool(true)] })"
        ));
    }

    #[test]
    fn lowering_needs_both_facts() {
        assert!(can_lower("*.txt", false));
        // a shopt anywhere in the program vetoes even a plain pattern
        assert!(!can_lower("*.txt", true));
        // and an unnormalisable pattern is never lowered
        assert!(!can_lower("*\\$\\(*\\)*", false));
    }
}
