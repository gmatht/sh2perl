#!/usr/bin/env bash
# The promotion split, in ONE program.
#
#   plain     one scope, a single write, and that write is a literal
#             -> `let plain = "alpha";`   (a borrow: nothing to own)
#   greeting  one scope, written from an expansion
#             -> `let mut greeting = …`   (owned: the value is computed)
#   target    `printf -v` NAMES the variable in its arguments, so the
#             renderer cannot prove who writes it
#             -> stays in the __SH_VARS store (`__sh_v_set_s`/`__sh_v_s`)
#
# Every name here is decided by SHAPE, not by a list: the same program holds
# both halves of the boundary, and all three round-trip through bash unchanged.
plain="alpha"
greeting="hi"
greeting="$greeting there"
printf -v target '%s' "beta"
echo "plain=$plain greeting=$greeting target=$target"
