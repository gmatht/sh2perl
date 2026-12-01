#!/usr/bin/env bash
# `%*` / `.*` whose WIDTH WORD is a run-time value (`80_printf_star_fields` is
# the same thing with literal words). The conversion, the flags and the rest of
# the field spec are still render-time constants, so the call site settles the
# word with the interpreter's own rule (trim, parse, a negative width means
# `-` on its absolute value, a negative precision means "no precision") and
# never scans a format string: this program must emit NO `__sh_printf`
# definition or call (see PRINTF_INTERPRETER_FIXTURES).
#
# `export` is deliberate: it poisons promotion, so each word really is a
# store read at run time instead of a `let` the renderer could fold.
export w=6
export neg=-5
export p=2
export pneg=-2

printf '[%*d]\n' "$w" 7
printf '[%*s]\n' "$w" ab
printf '[%-*s]\n' "$w" ab
printf '[%*d]\n' "$neg" 7
printf '[%0*d]\n' "$w" 42
printf '[%+*d]\n' "$w" 42
printf '[%*x|%*X|%*o|%*u|%*i]\n' "$w" 255 "$w" 255 "$w" 8 "$w" 42 "$w" -7
printf '[%*c]\n' "$w" z
printf '[%*b]\n' "$w" 'a\tb'
printf '[%.*s]\n' "$p" abcdef
printf '[%.*d]\n' "$p" 7
printf '[%.*s]\n' "$pneg" abcdef
printf '[%*.*s]\n' "$w" "$p" abcdef
# REPEATS: bash re-reads the width word on every pass, so a two-pass call reads
# the second word for the second value
printf '[%*d]' "$w" 1 3 2
printf '\n'
# a short last pass pads the value slot with the empty word (bash prints 0)
printf '<%*d>' "$w"
printf '\n'
# format escapes and %b escapes resolve exactly as the interpreted path does
printf 'x\t%*s|\x41\101\n' "$w" y
printf '%*b|\n' "$w" 'c\nd'
