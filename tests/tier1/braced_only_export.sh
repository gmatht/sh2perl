#!/bin/bash
# A variable that appears ONLY inside a braced expansion in rebuilt shell
# text must still reach the bash -c child (the export prelude scans `$name`
# AND `${name…}`), and `eval` must join ALL of its words before parsing:
# reading only the first static word (`test`) dropped the operand, so the
# eval'd `test` ran with no arguments and was false.
#
# `\${v+set}` also used to split inside the WORD: the escaped `$` makes the
# whole `${…}` literal text, but the payload still lexed as its own tokens
# (`set` is a keyword token) and ended the word after the `+`.
v=set
eval test \${v+set} && echo eval-joined
# `w` has no static value, so the eval cannot be lowered inline: it runs
# through `bash -c` with the word quoted as `'${w+set}'`. Eval re-parses that
# text in the child, so the export prelude (>`$ENV{w}`) must scan the
# single-quoted word too — otherwise the child sees `w` unset.
w=$1
eval test \${w+set} && echo eval-exported || echo eval-not-exported
# rebuilt shell text (a shell-out): `v` is referenced here only as `${v+set}`
printf '%s\n' ok | sed "s/ok/${v+set}/"
echo "value=${v+set}"

# expected (bash):
# eval-joined
# eval-exported
# set
# value=set
