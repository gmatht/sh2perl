#!/usr/bin/env bash
# stderr-exact: the mid-chain missing-command diagnostic is bash's
# A signal-killed stage is 128+signal in PIPESTATUS; a missing command in
# the MIDDLE of a chain still runs the later stages and leaves the chain's
# status to the last stage.
sh -c 'kill -TERM $$' | cat
echo "sig rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
true | sh -c 'kill -TERM $$' | cat
echo "mid-sig rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
true | nosuch_xyz | cat
echo "mid-missing rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
