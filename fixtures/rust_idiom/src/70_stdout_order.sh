#!/usr/bin/env bash
# stdout ORDER when a child inherits fd 1. Rust's `print!` is line buffered, so
# an unterminated `printf 'X:'` sits in the writer; a child spawned afterwards
# writes to fd 1 immediately. Bash writes its own output before the fork, so
# the emitted program must flush at every spawn site to keep that order:
#
#   a) unterminated print, then a BACKGROUND child, then wait, then the rest
#   b) the child first, then an unterminated print (the mirror image)
#   c) a pipeline whose last stage inherits fd 1, between two prints
#   d) a command substitution between two prints (the child's fd 1 is a pipe)
#   e) a child that writes to stderr while the program holds stdout bytes
printf 'bgline\n' > f.txt
printf 'A1:'
cat f.txt &
wait
printf 'A2\n'
cat f.txt
printf 'B1:'
printf 'B2\n'
printf 'C1:'
printf 'pipe\n' | cat
printf 'C2\n'
printf 'D1:'
v=$(printf 'sub\n')
printf 'D2:%s\n' "$v"
printf 'E1:'
cat no_such_file 2>&1
printf 'E2\n'
# f) the sh2 rule in one line: an EXTERNAL command directly after an
#    unterminated print, then the shell printing BETWEEN two children — the
#    child's bytes must never overtake the bytes the program already wrote
printf 'F1:'
cat f.txt
printf 'F2:'
cat f.txt
printf 'F3\n'
rm -f f.txt
# g) an explicit exit directly after an unterminated print: those are the
#    program's last bytes, and the exit path must not drop them (bash writes
#    them before it exits, with no flush of its own to make)
printf 'G1:'
exit 3
