#!/usr/bin/env bash
# The POISON side of the promotion boundary: every name here is reached by a
# construct that names it at RUNTIME, so a `let` would lose that half of its
# meaning. All of them keep the __SH_VARS store:
#
#   exported  named by `export` — the environment is part of its value
#   made      named by `printf -v` in its arguments
#   fixed     named by `readonly` — a write is refused at run time
#   gone      named by `unset` — the name can be removed, not just rewritten
#
# (`eval`, `source`, `trap`, `declare -n` are poison in the analysis but need a
# helper or a file the fixture harness cannot hand to bash deterministically;
# the analysis refuses them as a whole-program bail, which is why the SI unit
# of this fixture is the name-taking builtin.)
#
# The harness pins that in PROMOTION_EXPECT: if the slice ever silently WIDENS
# (a poison name becomes a `let`), the run fails naming the name.
export exported=kept
printf -v made '%s-%s' one two
readonly fixed=constant
gone=value
unset gone
# `$gone` and not `${gone:-none}`: the `:-` default on a STORE-backed name
# currently stringifies a value that already is a `String`, which the idiom
# gate reports as a redundant clone. That gap is left MEASURED (the lint is
# still armed — a fixture that needs the shape fails loudly) rather than
# papered over by a suppression.
echo "$exported $made $fixed ${gone}"
