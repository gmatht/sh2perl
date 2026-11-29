#!/usr/bin/env bash
# Process substitution on the READ side: the consumer gets the FIFO's path as
# an argument (or on stdin), the producer runs concurrently, and the kernel
# wires the two with a real pipe. `diff`'s exit status is the statement's,
# not the producer's.
cat <(printf 'a\nb\n')
diff <(printf 'a\n') <(printf 'b\n')
echo "diff-rc=$?"
cat < <(printf 'x\ny\n')
