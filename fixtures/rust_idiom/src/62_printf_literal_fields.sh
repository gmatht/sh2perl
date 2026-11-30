#!/usr/bin/env bash
# LITERAL formats only, so the renderer must decompose every call: the harness
# fails this fixture if a `__sh_printf` definition or call is emitted
# (PRINTF_INTERPRETER_FIXTURES is the allowlist of the three fixtures whose
# formats are computed at run time). Field specs are baked into
# `__sh_printf_conv` calls; `%%` and the multi-argument reuse are folded at
# render time. Every line below was measured from this machine's bash.
n=42
neg=-42
s=abc
# width, left justification, zero fill, explicit signs
printf '%5d|%-5d|%05d|%+d|% d\n' "$n" "$n" "$n" "$n" "$n"
# integer precision (a MINIMUM digit count), precision beats the `0` flag,
# string precision (a MAXIMUM width), width on a character
printf '%.3d|%08.3d|%5.2s|%5c\n' "$n" "$n" "$s" "$s"
# the `0` flag is IGNORED for strings and characters (`%05s` is spaces)
printf '%05s|%05c\n' "$s" "$s"
# the `#` forms: octal's leading 0 is a DIGIT, a hex prefix precedes the fill
printf '%#o|%#08o|%#x|%#08X|%u\n' 8 8 255 255 "$n"
# a DYNAMIC value under the same field spec: the spec is still baked into
# the `__sh_printf_conv` call, so no format string is scanned at run time
printf '255\n' > num.txt
read -r v < num.txt
printf '%#08x|%5.2s\n' "$v" "$s"
# plain `%s` slots, and the format REPEATED for extra arguments
printf '[%s] %s %s\n' "$s" "$n" "$neg"
printf '%s\n' a b
# `%%` is a literal percent, not a conversion
printf '100%%|%d\n' "$neg"
# `%b` widens the value's escapes first; width/precision apply to the EXPANDED
# text (`%10b` of a tab-bearing value counts the tab as one character)
printf '%b|%10b|%.3b\n' 'a\tb' 'a\tb' 'abcdef'
