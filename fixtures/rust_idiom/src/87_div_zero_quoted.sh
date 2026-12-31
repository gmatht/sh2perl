# §13: division by zero inside a quoted expansion aborts the command
# stderr-exact: bash's zero-divisor diagnostic and discarded rest of line
echo "div=$((1 / 0))"
echo after
x=$((1 / 0))
echo "x=${x-unset} rc=$?"
printf '%s\n' "$((4 / 0))"
echo "rc=$?"
y=5
y=$((1 / 0)); echo after-y
echo "y=$y"
echo "a=$((1 / 0))b"; echo same-line
echo end
# A rewritten statement has no line markup (line 0): it must still run.
w=0
echo "line0=$w ok"
