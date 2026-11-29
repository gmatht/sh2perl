# The ONLY spawn is a command substitution: `__sh_capture_rc` maps the child's
# wait status through `__sh_status`, so the status mapper has to ship with it.
# A program whose capture was its only spawn emitted the capture helper alone
# and failed to compile (E0425: cannot find value `__sh_status`).
echo "out=$(printf '%s!' seed)"
echo "end"
