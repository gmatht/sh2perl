#!/usr/bin/env bash
# POISON: `eval` can write any name at run time, so the analysis refuses the
# WHOLE program (`dynamic_var_names` returns None at the `.`/`source`/`eval`
# arm) rather than guessing which names it touches. Nothing in this program is
# promoted: both `q` and `p` keep the __SH_VARS store, and the program still
# renders and behaves exactly like bash.
q=lit
eval 'p=1'
echo "p=$p q=$q"
