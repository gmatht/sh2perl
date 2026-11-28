#!/bin/sh
# A const-length local array — a plain `let a = [10, 20, 30]`, NOT a store
# entry — read through a VARIABLE index, and through an index whose value is
# `$(( … ))` source text in which `i` is the only read. Reading it through
# the store accessor returned an empty element and left `a` unused.
a=(10 20 30)
i=1
echo "${a[$i]}"
n=${a[$(( $i + 1 ))]}
echo "$n"
