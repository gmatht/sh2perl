#!/usr/bin/env bash
# Every fallible helper falls back the way BASH behaves — a generated program
# must never abort with a Rust panic where the oracle produces a value. This
# fixture drives the recoverable arms:
#
#   x=abc; $((x + 1))     a non-number coerces to 0 (`.parse().unwrap_or(0)`),
#                         not a panic and not a shell-level error
#   printf '%d' 0x10      `__sh_atoi`'s radix arm: hex text is a number
#   read < /dev/null      EOF is an empty value and status 1, not an abort
#   printf 'a b' | read   a pipe delivers both fields
#
# A POISONED mutex is the fifth arm and cannot be driven from a shell script:
# the emitted program is single-threaded, so no thread can panic while holding
# `__SH_STATE` and the poison is unreachable by construction. That is why the
# generated lock accessor is `unwrap_or_else(PoisonError::into_inner)` — the
# harness pins `.lock()` count == tolerant-accessor count in every program, so
# a future `lock().unwrap()` fails the gate even though no fixture can reach it.
x=abc
echo "nonnum=$((x + 1))"
printf '0x10\n7\n' | { read -r h; read -r n; printf '[%d] [%d]\n' "$h" "$n"; }
read -r line < /dev/null
echo "line=[$line] rc=$?"
printf 'a b\n' | { read -r p q; echo "p=[$p] q=[$q]"; }
