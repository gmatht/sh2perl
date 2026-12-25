#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop

# Focus only on M6-related worktree changes.
json=$(./sh2perl/harness/py-idiom-census.sh --json 2>/dev/null || true)
bashReentry_full=$(printf '%s' "$json" | command grep -oE '"bashReentry": *[0-9]+' | head -n1 | sed -E 's/.*: *//')
bashReentry_body=$(printf '%s' "$json" | command grep -oE '"body": *[0-9]+' | head -n1 | sed -E 's/.*: *//')
helperDefs=$(printf '%s' "$json" | command grep -oE '"helperDefs": *[0-9]+' | head -n1 | sed -E 's/.*: *//')
helperSites=$(printf '%s' "$json" | command grep -oE '"helperSites": *[0-9]+' | head -n1 | sed -E 's/.*: *//')
todo_count=$(printf '%s' "$json" | command grep -oE '"todo": *[0-9]+' | head -n1 | sed -E 's/.*: *//')
id_debt=$(printf '%s' "$json" | command grep -oE '"idiomDebt": *[0-9]+' | head -n1 | sed -E 's/.*: *//')

# M6-specific seam counts over the WORKSPACE corpus (workspace-side render).
here_bash=$(command grep -rc '__sh_bash_in(' sh2perl/examples sh2perl/harness 2>/dev/null | awk -F: '{s+=$NF} END {print s+0}')
here_native=$(command grep -rc '__sh_here(' sh2perl/examples sh2perl/harness 2>/dev/null | awk -F: '{s+=$NF} END {print s+0}')

printf 'bashReentry(full)=%s bashReentry(body)=%s helperDefs=%s helperSites=%s idiomDebt=%s todo=%s\n' \
  "${bashReentry_full:-?}" "${bashReentry_body:-?}" "${helperDefs:-?}" "${helperSites:-?}" "${id_debt:-?}" "${todo_count:-?}"
printf 'M6-seams: __sh_bash_in=%s __sh_here=%s\n' "$here_bash" "$here_native"
