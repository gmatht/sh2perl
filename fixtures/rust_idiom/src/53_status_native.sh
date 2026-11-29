#!/usr/bin/env bash
# stderr-exact: bash's command-not-found / permission-denied diagnostics
# A lone command and a pipeline stage must report the same statuses bash
# does: 127 for a missing command, 126 for a non-executable file, and the
# pipeline's own last-stage status (0) while PIPESTATUS keeps the failure.
# A plain `>` write creates the file 0644, i.e. present but not executable —
# exactly the 126 case (a missing path is the 127 one above it).
printf '#!/bin/sh\necho hi\n' > noexec.sh
nosuch_xyz
echo "lone-missing rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
nosuch_xyz | cat
echo "pipe-missing rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
./noexec.sh
echo "lone-noexec rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
./noexec.sh | cat
echo "pipe-noexec rc=$? ps=${PIPESTATUS[*]} ps0=${PIPESTATUS[0]}"
