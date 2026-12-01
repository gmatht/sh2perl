#!/usr/bin/env bash
# MIXED WORD VECTOR: a literal word and a run-time word in the SAME list. The
# list keeps ONE canonical element type — `Cow` — so the literal stays borrowed
# (`"lit".into()` is `Cow::Borrowed`, never a `String`) and only the dynamic
# word owns its text. The print helper takes the same borrowed GROUP shape as
# the all-literal case (`&[&[..]]`), and an array literal is a `Vec<Word>` of
# the same Cow elements because the store owns that vector.
v=world
printf '[%s]\n' hello "$v"
echo "$v" tail
arr=(first second)
echo "${arr[1]} $v"
printf '%s\n' "$v" | sort

# A child argv with a literal word AND a run-time word: the list stays in the
# one canonical Cow form (`"lit".into()` borrows, the variable owns). The name
# comes from a substitution, so nothing can fold it to a literal.
printf 'needle here\n' > mixed.txt
name=$(printf '%s' mixed.txt)
grep needle "$name"
