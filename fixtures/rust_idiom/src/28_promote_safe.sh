#!/usr/bin/env bash
# The SAFE SLICE of variable promotion, with nothing to poison it.
#
# No function call, no name-taking builtin, no array, no indirection: every
# variable below is written in ONE scope, its first mention is that write, and
# it is read afterwards. Each therefore renders as a plain Rust binding and
# NONE of them touches the __SH_VARS store.
#
#   name  written twice, the second write interpolates the first
#         -> let mut name = "hello".to_string();  name = format!("{name} …");
#   n     written from an arithmetic result, then again
#         -> let mut n: i64 = 2;  n = n * 3;
#
# Both values are runtime values (an interpolation and an arithmetic result),
# not literals the front end could fold away, so the bindings — and therefore
# the assertion that they ARE bindings — are observable in the emitted text.
#
# The harness pins this in PROMOTION_EXPECT: if the safe slice ever silently
# NARROWS (a name falls back to the store), the run fails naming the name.
name=hello
name="$name there"
n=2
n=$((n * 3))
echo "$name n=$n"
