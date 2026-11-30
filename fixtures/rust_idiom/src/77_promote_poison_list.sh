#!/usr/bin/env bash
# THE POISON LIST, all in one program. Every name below has the shape the safe
# slice promotes (one top-level write, read afterwards, one scope) and is still
# refused, because one construct can reach it by a route a `let` cannot serve.
# `kept` is the control: untouched by any poison, promoted, so a widening that
# forgets one item on this list changes these names' storage and fails here.
export exported=$((1 + 1))
echo "exported=$exported"
readonly fixed=$((2 + 2))
echo "fixed=$fixed"
printf -v formed '%d' $((2 + 3))
echo "formed=$formed"
removed=$((3 + 4))
unset removed
removed=$((4 + 4))
echo "removed=$removed"
# `trap` poisons a name too (31_promote_trap pins that shape on its own: the
# trap body is emitted for a later run, so a `let` in this frame cannot serve
# it, and the trap itself needs the shell-spawn fallback).
# the CONTROL: arithmetic, so the value cannot be folded into the print and
# the name really has to live somewhere. It is promoted, and the five names
# above are not.
kept=$((4 + 5))
echo "kept=$kept"
