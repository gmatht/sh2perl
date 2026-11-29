# plain `echo`, `echo -n` and an `echo` fed by a capture in ONE program: every
# emission path must agree on the argument list of `__sh_print_words`.
name=world
echo "hello $name"
echo -n "no newline"
echo ""
echo "captured $(echo inner)"
echo -n "x=$(echo y)"
echo ""
text=$(echo -n "abc")
echo "[$text]"
echo -n "$(echo -n p)q"
echo ""
