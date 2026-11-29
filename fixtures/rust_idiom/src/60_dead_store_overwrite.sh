# A store overwritten before ANY read in the same block is dead, even when the
# binding sits in the middle of the program: promotion hoists the counter's
# declaration, so `hn=3` before unrelated statements and a second `hn=3` left
# rustc's `value assigned to hn is never read` (a deny-by-default error).
hn=3
echo hoist
hn=3
while [ "$hn" -gt 0 ]; do hn=$((hn - 1)); echo "hn=$hn"; done
echo "hn=$hn"
