#!/usr/bin/env bash
# §17: a shell function taking a string argument. `local tag="$1"` COPIES the
# positional, so the copy moves the owned `String` parameter instead of
# re-allocating it (`let tag = p0;`), and the call site passes the owned word
# without the self-conversion `out.clone().into()`. Both of those were hard
# `-D warnings` failures (clippy::needless_pass_by_value, useless_conversion)
# when the value was String-to-String converted at the call and re-stringified
# inside the body.
label() { local tag="$1"; printf '<%s>\n' "$tag"; }
out=$(printf 'inner\n')
other=$(printf 'plain\n')
label "$out"
label "$other"
