#!/usr/bin/env bash
# The stage shapes around the store fork: a stage fed by `printf`, a loop fed
# by an input REDIRECTION (NOT a subshell — its writes reach the parent), and
# a subshell, which stays isolated.
w=1
printf 'a\nb\n' | while read -r line; do w=$(( w + 1 )); done
echo "printf=$w"
n=1
while read -r line; do n=$(( n + 1 )); done <<IN
x
y
IN
echo "heredoc=$n"
s=1
( s=5; echo "in=$s" )
echo "sub=$s"
