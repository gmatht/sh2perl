#!/usr/bin/env bash
# Literal formats that exercise BASH's own formatting rules beyond bare
# conversions: field width, left justification, zero padding, precision,
# `%c`, `%b` (backslash escapes) and a literal backslash escape in the format
# text. Every format here is a compile-time literal, so the renderer must
# decompose each one into straight-line writes and the emitted program must
# carry NO `__sh_printf` body and NO call to it.
printf '%5s|%-5s|%05d\n' ab cd 42
printf '%.2s|%.3d\n' abcdef 7
printf '%c%c\n' x y
printf '%b\n' 'a\tb'
printf 'tab\there\n'
printf '%s%%\n' pct
printf '%s and %s\n' one
