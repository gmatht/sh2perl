#!/bin/bash
# A capture whose body nests `$()` and whose arguments carry backslashes.
# Two escaping layers meet: the WORD quoter writes the shell text bash must
# receive, and the `q<delim>` literal re-quotes it for Perl. One extra level in
# either direction changes the argument bash sees — `tr -d '/\\'` warns
# "unescaped backslash at end of string" (examples/062_05) and `eval \${…}`
# becomes `\\${…}: bad substitution` (examples/backslash-dollar-brace). Both
# must be right at the same time, which is why the two shapes are pinned
# together here and in that example.
x=`basename $(echo /a/b/sh2perl)`
echo "x=$x"
w=`echo "$(basename /a/b/c)"`
echo "w=$w"
y=$(printf '%s\n' '/srv/app/name' | basename "$(cat)")
echo "y=$y"
# backslash-bearing argument that must reach sed byte-exactly: the source pair
# `\\` is sed's escaped backslash, so the substitution only fires when the
# render keeps both levels through the q<delim> layer.
z=`printf '%s\n' '/p\\q' | sed 's/\\\\/X/'`
echo "z=$z"
n=`echo "$(basename /one/two/three)"`
echo "n=$n"

# expected (bash):
# x=sh2perl
# w=c
# y=name
# z=/pXq
# n=three
