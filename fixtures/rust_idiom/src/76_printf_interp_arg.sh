# A `%s` slot whose argument is an INTERPOLATED word — the argument is a
# `format!` of its own, and nesting it inside the template's `format!` is
# `clippy::format_in_format_args` (`-D warnings` in the gate). The slot is
# spliced instead: `format!("{}\n", format!("p={}", x))` becomes
# `format!("p={}\n", x)`, one format parse instead of two.
b=hi
printf '%s\n' "p=$((2 + 2))"
printf '%s\n' "q=$b"
printf '%s\n' "r=${b}x"
printf '%s\n' "$((3 * 4))"
printf '%s\n' "s=$((2 + 2))-done"
# a word that is nothing but the expansion keeps the plain slot
printf '%s\n' "$b"
# the field-spec'd form goes through __sh_printf_conv, never a nested format
printf '[%5s]\n' "$b"
# and a mixed call: one literal slot, one interpolated one
printf '%d-%s\n' 7 "t=$b"
