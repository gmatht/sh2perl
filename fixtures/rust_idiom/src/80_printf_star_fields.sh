#!/usr/bin/env bash
# `%*d` / `%-*s` / `%.*s`: the width (or precision) is an ARGUMENT, not part of
# the format. When that argument is a literal it is a render-time constant, so
# the spec is completed at render time and the call site specializes like any
# other literal field — the harness fails this fixture if a `__sh_printf`
# definition or call is emitted (see PRINTF_INTERPRETER_FIXTURES). A NEGATIVE
# width means left-justify; a negative precision means "no precision"; both are
# bash's rules and both are settled here rather than at run time.
printf '[%*d]\n' 6 7
printf '[%-*s]\n' 4 ab
printf '[%.*s]\n' 2 abcdef
printf '[%.*d]\n' 3 7
printf '[%*d]\n' -6 7
printf '[%.*s]\n' -2 abcdef
printf '[%0*d]\n' 5 42
printf '[%+*d]\n' 5 42
printf '[%*s|%*s]\n' 3 a 5 b
printf '[%*d] %s\n' 4 1 two
# a PROMOTED local is a render-time constant too: `w=6` is a `let`, so the star
# argument folds exactly as a literal does
w=6
printf '[%*d]\n' "$w" 7
