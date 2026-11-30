# `(( expr ))` is bash's arithmetic command: it evaluates the expression for
# its STATUS (0 when the value is non-zero). The renderer lowers it to the same
# `let __v = <expr>` shape as the `let` builtin, so the initializer must not be
# wrapped in an extra pair of parentheses: `let __v = (__sh_add(1, 1));` is
# `clippy::unused_parens`, which the gate's `-D warnings` turns into a build
# failure — and the corpus had no fixture with an arithmetic command whose
# value is a single helper call.
(( 1 + 1 ))
echo "rc=$?"
# a value of ZERO is status 1, still with no diagnostic
(( 2 - 2 ))
echo "rc0=$?"
x=0
(( x = 5 + 5 ))
echo "x=$x rc2=$?"
(( x ))
echo "rc3=$?"
# the comparison form already renders as a bool and keeps its own shape
(( x > 3 )) && echo "gt"
