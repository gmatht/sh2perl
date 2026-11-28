#!/usr/bin/env bash
# `$( … )` is a subshell: its writes must not reach the parent, exported or
# not, plain or arithmetic. A backtick form obeys the same rule. (Process
# substitution is not modelled by the core yet — it falls back to a `bash -c`
# debug dump — so it has no fixture here; see docs/backend-rust-promotion.md.)
c=1
export c
d=1
o=$( c=5; d=5; echo hi )
echo "cap=$c/$d out=$o"
p=$( c=$(( c + 10 )); echo deep )
echo "cap2=$c out=$p"
b=1
q=`b=99`
echo "bt=[$q] b=$b"
