#!/usr/bin/env bash
# A COMPUTED format again — the pieces are pasted together at run time, so the
# renderer cannot fold it and must ship the `__sh_printf` interpreter. This one
# covers the field rules that the earlier fixtures never reached, each verified
# against the local bash:
#
#   `%#o` of 8        -> 010       (one leading 0)
#   `%#08o` of 8      -> 00000010  (the `0` of `#o` is a DIGIT: the zero fill
#                                   goes before it, and it is not doubled)
#   `%08.3o` of 8     -> `     010` (the `0` FLAG is ignored once a precision
#                                   is given — C/baseline rule)
#   `%#.4x` of 16     -> 0x0010    (precision pads the digits, prefix first)
#   `%#08x` of 255    -> 0x0000ff  (the 0x prefix stays BEFORE the zero fill)
#   `%+.3d` of 7      -> +007
#   `% 08d` of 5      -> ` 0000005` (space sign, then zeros)
#   `%05s` of ab      -> `   ab`   (`0` is ignored for strings)
#   `%05c` of xy      -> `    x`   (and for characters)
#   `%10b` / `%-10b`  -> width on an escape-expanded value
#   `%010b` of ab     -> `        ab` (`0` ignored for `%b` too)
#   `%.3b` of abcdef  -> abc       (precision truncates the EXPANDED text)
#   `%10.2b`          -> `        ab` (truncate, then pad)
#
# The float conversions (`%f %F %g %G %e %E`) and `%q` are REFUSED by the
# interpreter rather than approximated, so a fixture cannot exercise them: it
# would have to disagree with bash on purpose. Those refusals are pinned by
# unit tests over the emitted helper text instead.
eq='%#o'
oct_zero='%#08o'
oct_prec='%08.3o'
hex_prec='%#.4x'
hex_zero='%#08x'
plus_prec='%+.3d'
space_zero='% 08d'
zero_str='%05s'
zero_char='%05c'
fmt="$eq|$oct_zero|$oct_prec|$hex_prec|$hex_zero|$plus_prec|$space_zero|$zero_str|$zero_char\n"
printf "$fmt" 8 8 8 16 255 7 5 ab xy
bw='%10b'
bl='%-10b'
bz='%010b'
bp='%.3b'
bwp='%10.2b'
bfmt="$bw|$bl|$bz|$bp|$bwp\n"
printf "$bfmt" 'a\tb' 'a\tb' 'ab' 'abcdef' 'abcdef'
