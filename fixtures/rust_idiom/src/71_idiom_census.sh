#!/usr/bin/env bash
# Not an idiom fixture: the point is that the clippy count over the emitted
# Rust stays at its pinned number for a program that exercises several
# lowerings at once — a case glob, a printf with a width and two conversions,
# an array with a length and an element, a command substitution, and an
# arithmetic expression built from a length.
#
# A FUNCTION taking a String argument is deliberately NOT here: it emits
# `f(out.clone().into())` plus `fn f(p0: String)`, which clippy rejects
# (useless_conversion, needless_pass_by_value) — recorded with a reproducer in
# docs/backend-rust-core-needs.md §17 rather than fixed in this item.
name=alpha
case $name in
  al*) printf '[%5s]\n' "$name" ;;
  *)   printf 'other\n' ;;
esac
arr=(one two three)
printf 'n=%d first=%s\n' "${#arr[@]}" "${arr[0]}"
printf 'sum=%d last=%s\n' "$(( ${#arr[@]} + 1 ))" "${arr[2]}"
