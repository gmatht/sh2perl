#!/usr/bin/env bash
# bash runs EVERY pipeline element in a SUBSHELL: a variable a stage writes is
# gone when the stage exits. The emitter inlines a builtin stage instead of
# forking a process, so it must fork the STORE at the boundary (snapshot, run
# against the copy, put the parent's store back) — otherwise `$i` below is 2
# where bash reports 1. Exported and unexported names, arithmetic and plain
# writes, and the `while read` and bare `read` loop forms.
i=1
export i
j=1
echo x | while read -r v; do i=$(( i + 1 )); j=9; done
echo "while=$i/$j"
k=1
echo y | read -r k
echo "read=$k"
