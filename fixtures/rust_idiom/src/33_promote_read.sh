#!/usr/bin/env bash
# POISON: `read` writes the name in its ARGUMENTS, so the assignment is not a
# statement the analysis can follow — `l` is poisoned and keeps the __SH_VARS
# store. The write is still a store write, so `l` is a defined variable and not
# an environment read.
#
# The input is a seeded file (`alpha.txt` holds "alpha\n" for the bash run and
# for the generated program alike), so both sides read the SAME bytes without
# the harness having to pipe stdin.
read -r l < alpha.txt
echo "l=$l"
