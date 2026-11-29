#!/usr/bin/env bash
# Process substitution on the WRITE side: the consumer reads the FIFO while
# the printf builtin writes it. The producer's status is the statement's —
# `>(grep zzz)` gets the bytes but cannot change `$?` — and the consumer's output
# is not lost. The `cat` case is LAST so bash and the emitted program agree on
# the order even though bash starts the consumer asynchronously.
printf 'two\n' > >(grep zzz)
echo "write-rc=$?"
printf 'one\n' > >(cat)
