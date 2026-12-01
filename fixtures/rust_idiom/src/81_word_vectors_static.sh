#!/usr/bin/env bash
# ALL-LITERAL WORD VECTORS: every word is known at render time, so each list is
# a static borrowed slice of `&'static str` and the program allocates nothing
# per word — no `Word`, no `Vec`, no `.into()`, no `.to_string()`:
#   echo done                    -> __sh_print_words(&[&["done"]], ...)
#   printf '%s\n' one two three   -> a literal printf cohort
#   printf 'a\nb\n' | sort        -> a native stage whose argv is &["sort"]
#   for w in alpha beta           -> a static loop list
# `WORD_VEC_EXPECT` pins those texts, and `STORE_FREE_FIXTURES` pins that the
# program addresses no store key at all.
echo done
printf '%s\n' one two three
printf 'a\nb\n' | sort
for w in alpha beta; do echo "w=$w"; done
