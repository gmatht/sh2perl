#!/bin/sh
# Process substitution whose consumer is COMPOUND. `>(while …; done)` is not
# one spawnable argv, so this is the documented fallback: the core transform's
# temp-file materialization, not the FIFO wiring that 50/51 exercise. The
# consumer is asynchronous in bash and prints nothing, so stdout is only the
# producer's status; the fixture's point is that this program still matches
# bash AND that its shell-fallback site is counted and named.
printf 'one\n' > >(while read -r line; do :; done)
echo "rc=$?"
