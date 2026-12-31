#!/bin/bash
# ESTree backend: arithmetic with an empty/unset positional.
# `$1 * 2` with no arg is unparseable (bash expands $1 to empty -> " * 2").
# Expected estree output: nothing for the printf, then rc=1.
printf "[%s]\n" "$(( $1 * 2 ))"
echo "rc=$?"
# A parseable empty-positional case still yields 0.
printf "[%s]\n" "$(( $1 + 3 ))"
echo "rc=$?"