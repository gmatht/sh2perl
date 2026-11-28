#!/usr/bin/env bash
# A LITERAL format whose VALUES are dynamic. The field spec — flags, width,
# precision — is known at render time, so the emitted program must bake it
# into `__sh_printf_conv` and write the result in order: no `fn __sh_printf`
# body, no call that reaches it, no format string scanned at run time.
# Before this slice every one of the dynamic sites below kept the whole
# interpreter, because "a field spec over a run-time value" was refused.
#
# The values come out of a capture on purpose: they are opaque to the
# renderer, so the spec is the only thing it can fold.
name=$(printf '%s' alice)
n=$(printf '%s' -42)
c1=$(printf '%s' x)
w=7
printf 'name=%5s|%-5s|%.2s\n' "$name" "$name" "$name"
printf '%05d|%3d|%+.3d|% 08d\n' "$n" "$n" "$w" "$n"
printf '[%3c][%-3c]\n' "$c1" y
printf '%b|%.3b|%10b\n' 'a\tb' abcdef ab
printf '%s=%s\n' k "$w"
printf '%5s\n'
# The same specs over LITERAL arguments stay folded at render time.
printf '[%3d][%.2d][%3d][%5s]\n' -42 7 -7 ab
