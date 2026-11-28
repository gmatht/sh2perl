#!/usr/bin/env bash
# POISON: a nameref (`declare -n ref=target`) aliases storage by RUNTIME name
# and can be retargeted, so no name in such a program is provably local.
# `program_binds_nameref` refuses the WHOLE program and every variable keeps
# the __SH_VARS store. What this fixture proves is that the refusal still
# RENDERS and still matches bash byte for byte — including a write THROUGH the
# alias, which must be visible under the target's own name.
#
# The read below is the honest shape: no extra write to `target` that the
# constant fold could see. The fold must treat `ref=two` as a write to
# `target` (nameref taint in copy_propagation), so `$target` renders a real
# store read and prints `two` like bash.
target=one
declare -n ref=target
ref=two
echo "$target"
