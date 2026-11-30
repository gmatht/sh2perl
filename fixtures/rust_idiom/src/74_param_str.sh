#!/usr/bin/env bash
# §17: a shell function taking a string argument. `local tag="$1"` copies the
# positional into a local the body only FORMATS, so the copy dies with the
# frame: the parameter is a borrow (`p0: &str`), the local consumes it
# (`let tag = p0;`), and the call site passes `&out` with no clone and no
# allocation. When the value genuinely escapes (`return "$x"`, an array store,
# an `export`) the parameter goes back to an owned `String` — the direction
# `a_param_stored_for_later_stays_owned` pins in the emitter's tests. Both
# shapes had hard `-D warnings` failures (clippy::needless_pass_by_value,
# useless_conversion) when the value was String-to-String converted at the call
# and re-stringified inside the body, which is why the call site must not add
# `.to_string()`/`.clone().into()` here.
label() { local tag="$1"; printf '<%s>\n' "$tag"; }
out=$(printf 'inner\n')
other=$(printf 'plain\n')
label "$out"
label "$other"
