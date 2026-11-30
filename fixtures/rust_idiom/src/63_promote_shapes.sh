#!/usr/bin/env bash
# the PROMOTED shapes a `let` has to serve, all in one program. Every name
# here is written in ONE scope, its first mention is that write, and nothing
# names it at run time, so every one renders as a Rust binding and none reads
# the __SH_VARS store.
#
#   w     arithmetic mutation that OVERFLOWS: bash wraps, so the promoted i64
#         ops must reach __sh_shl/__sh_sub/__sh_add (a bare `+` would panic a
#         debug build, where the harness runs this too). Built with shifts so
#         the Rust side carries no long literal for clippy to flag.
#   c/s   a numeric value accumulated in a loop, then COERCED to a string
#         inside an expansion
#   t     accumulated in a `for` body of a FUNCTION and read after the loop —
#         the binding lives in that function's frame, not in main
#   q     a promoted binding read AFTER a pipeline in the same function: the
#         stage is a subshell, but `q` is not written inside it. (A pipeline
#         whose stage has an output REDIRECT is a program-scope refusal in the
#         analysis — `echo hi | cat > /dev/null` demotes every name — so the
#         stage here prints, and both sides print the same line.)
w=1
w=$((w << 63))
w=$((w - 1))
w=$((w + 1))
echo "w=$w"
c=0
for k in 1 2 3; do c=$((c + k)); done
s="n=$c"
echo "$s"
fn_loop() {
  t=0
  for j in 1 2 3 4 5; do t=$((t + j)); done
  echo "t=$t"
}
fn_loop
fn_pipe() {
  q=0
  echo hi | cat
  echo "q=$q"
}
fn_pipe
