#!/usr/bin/env bash
# WORD VECTORS, both halves of the representation decision (a mechanical
# property of the words, not of this program):
#
# BORROWED — every word is known at render time, so the group is a static
# slice of `&'static str` with no Vec and no per-word String:
#     echo done                    -> __sh_print_words(&[&["done"]], ...)
#     printf '%s\n' ls -1 | wc -l  -> a child process whose argv is a static
#                                     slice (both stages literal)
#     for w in alpha beta          -> a static loop list
#     printf '%s\n' one two three  -> three literal words
#
# OWNED (Cow) — a word only known at run time keeps its owning element even
# though the GROUP is still a borrowed slice: the read comes from a file, so
# no render-time text exists to borrow. This is the half a wrong "borrow
# everything" rewrite would break.
echo done
printf '%s\n' ls -1 | wc -l
for w in alpha beta; do echo "w=$w"; done
printf '%s\n' one two three
read -r line < alpha.txt
echo "$line" tail
