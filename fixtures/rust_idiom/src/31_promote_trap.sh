#!/usr/bin/env bash
# POISON: `trap` takes the code to run LATER as a word, and that code names
# variables — the analysis cannot see through it, so every name word of `trap`
# is poisoned and `n` keeps the __SH_VARS store.
n=0
trap 'n=$n' EXIT
n=1
echo "n=$n"
