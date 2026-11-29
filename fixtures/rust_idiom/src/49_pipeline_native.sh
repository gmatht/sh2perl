#!/usr/bin/env bash
# Native pipelines: plain, multi-stage, a failing stage and a stage whose
# stdout is redirected. Every one is spawned by the emitted program and wired
# with real OS pipes; a redirected stage gets the file fd and the next stage
# sees EOF, exactly like bash. None of this needs a shell in the middle.
printf 'b\na\nc\n' | sort
printf 'x\ny\nz\n' | head -1 | tr x X
printf 'one\ntwo\n' | grep one
printf 'a\n' | grep zzz
echo "fail-rc=$?"
printf 'k\n' > pipe_in.txt
wc -l < pipe_in.txt
grep -h . pipe_in.txt > pipe_out.txt | wc -c
wc -l < pipe_out.txt
