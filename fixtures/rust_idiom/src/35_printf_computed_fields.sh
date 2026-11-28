#!/usr/bin/env bash
# A COMPUTED format: every conversion below is chosen at run time by pasting
# pieces into `fmt`, so the renderer cannot decompose it and must ship (and
# call) the `__sh_printf` interpreter. That makes this fixture the one that
# exercises the interpreter's own bash semantics:
#
#   %s %d %c %b %%      the bare conversions
#   `%.3d` of 7         integer precision is a MINIMUM DIGIT COUNT -> 007
#   `%05d` of 42        zero padding -> 00042
#   `%05d` of -42       the sign comes FIRST -> -0042
#   `%.3d` of -7        -> -007
#   `%+d`, `% d`        explicit sign flags
#   `%-5d`              left justification
#   `%.2s`              precision on %s is a MAXIMUM width
#   `%5.2s`             truncate, then pad
#   `%5c`               width on a character
#   `%b` with and without escapes in the value
base='%s|%d|%c|%b|%%'
prec_i='%.3d'
zero_i='%05d'
plus_i='%+d'
space_i='% d'
left_i='%-5d'
prec_s='%.2s'
pad_s='%5.2s'
width_c='%5c'
neg_zero='%05d'
neg_prec='%.3d'
fmt="$base|$prec_i|$zero_i|$plus_i|$space_i|$left_i|$prec_s|$pad_s|$width_c|$neg_zero|$neg_prec\n"
printf "$fmt" txt 7 xy 'a\tb' 7 42 5 5 3 abcdef abcdef xy -42 -7
# %b WITHOUT escapes in the value: the bytes pass through unchanged
esc='plain'
bare='%b\n'
printf "$bare" "$esc"
printf "$bare" 'x\ty\n'
