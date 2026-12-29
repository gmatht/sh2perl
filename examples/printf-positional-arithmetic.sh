#!/bin/bash
# Positional arithmetic inside a printed/output statement (IrStmt::Output).
printf "[%s]\n" "$(( $1 + 0 ))"
echo "rc=$?"
printf "[%s]\n" "$(( $1 * 2 ))"
echo "rc=$?"
f() { printf "<%s>\n" "$(( $1 + 3 ))"; }
f 4
f
