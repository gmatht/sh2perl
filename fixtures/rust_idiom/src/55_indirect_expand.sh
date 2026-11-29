#!/usr/bin/env bash
# `${!name}` is indirection: the name is computed at run time, so the whole
# program keeps its store (see the poison list in backend-rust-promotion.md).
# Before the fuzz net drew it, the front end's `!`-prefixed name fell through
# the renderer's catch-all and became an ENVIRONMENT lookup of the literal key
# `!ref` — bash printed `1`, the generated program printed nothing.
a=1
b=two
ref=a
echo "indirect=${!ref}"
ref=b
echo "indirect=${!ref}"
echo "len=${#b}"
