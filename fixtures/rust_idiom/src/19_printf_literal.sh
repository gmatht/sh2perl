# Every printf here has a literal format the renderer can decompose at
# render time, so the emitted program must NOT call the __sh_printf
# interpreter — the census pins pfx>0 / pfi=0 / pfl=0 for this fixture.
#
# What the decomposition covers: text, %s, %d/%i and %% ; a format
# SHORTER than the argument list is re-applied once per argument group
# (`<%s>' x y z` is three passes), a format LONGER than it pads the last
# pass (bash's `%d` with no argument is 0), and literal arguments fold the
# whole call to one string constant. A %d over a run-time argument reads
# through the same __sh_atoi the interpreter uses — still no call site.
printf 'name=%s\n' alice
printf '%s-%s\t%s\n' a b c
printf '100%%\n'
printf 'braces {a} and {b} stay literal\n'
printf 'n=%d\n' 42
printf '<%s>' x y z
printf '%d/%d\n' 7
# a %d over a value that is only known at run time (a loop-carried
# counter) reads through __sh_atoi on the rendered expression
i=0
while [ "$i" -lt 2 ]; do i=$((i+1)); done
printf 'n=%d\n' "$i"
