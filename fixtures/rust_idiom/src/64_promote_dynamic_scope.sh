#!/usr/bin/env bash
# The DYNAMIC-SCOPING boundary. Each name below is the kind of name the safe
# slice promotes — one literal/arithmetic write, read afterwards — except that
# a SECOND scope can see it, and bash resolves such a name in the caller's
# frame. So every one stays in the __SH_VARS store:
#
#   n     written in main AND in a function body: the function's write must
#         land on the SAME storage main reads (`bump` is called twice, so a
#         per-frame `let` would print 0)
#   inner a `local` in one function, READ in another: the callee sees the
#         caller's value, which no `let` in either frame can express
#   u     a write that need not run: bash reads a never-assigned name as "",
#         and the assignment is not at the top of the scope (so it is not
#         where the binding would sit)
#
# The harness pins all three in PROMOTION_EXPECT: promotion of any of them
# fails the run, and so does losing their store access.
n=0
bump() { n=$((n + 1)); }
bump
bump
echo "n=$n"
show() { echo "inner=$inner"; }
outer() { local inner=caller; show; }
outer
if [ "$n" -gt 5 ]; then u=1; fi
echo "u=[$u]"
