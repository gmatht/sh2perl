# Why division by zero is different

Everything in this backend is built so that the emitted Rust program reproduces
bash **byte for byte**, in a debug build and in a `-O` build. Division and
modulo by zero are the one arithmetic case that does not, and the reason is not
the operator — it is that bash models an arithmetic *error* as CONTROL FLOW,
while the emitted runtime models it as a VALUE plus a single global flag.

`x=$((1 / 0))` under bash abandons the whole command, sets `$?` to 1 and prints
a diagnostic naming the expression; under Rust the same line produces an `i64`
of 0, `$?` stays 0 and nothing is printed. No amount of `wrapping_*` fixes that:
wrapping is about the arithmetic result, this is about who gets to run next.

## 1. What bash actually does (measured, bash 5.3.9)

The contract is one sentence — *report, discard the entire top-level command,
set `$?` = 1, continue* — but it shows up in five places, so here they are as
transcripts (stdout, stderr, exit status):

| program | stdout | stderr | rc |
|---|---|---|---|
| `echo "div=$((1 / 0))"`<br>`echo after` | `after` | `p: line 1: 1 / 0: division by 0 (error token is "0")` | 0 |
| `x=$((1 / 0))`<br>`echo "x=${x-unset}"` | `x=unset` | `p: line 1: 1 / 0: division by 0 (error token is "0")` | 0 |
| `printf '%s\n' "$((4 / 0))"`<br>`echo "rc=$?"` | `rc=1` | `p: line 1: 4 / 0: division by 0 (error token is "0")` | 0 |
| `(( 1 / 0 ))`<br>`echo "rc=$?"` | `rc=1` | `p: line 1: ((: 1 / 0 : division by 0 (error token is "0 ")` | 0 |
| `let x=1/0`<br>`echo "rc=$?"` | `rc=1` | `p: line 1: let: x=1/0: division by 0 (error token is "0")` | 0 |
| `declare -i y=1/0`<br>`echo "y=${y-unset}"` | `y=unset` | `p: line 1: declare: 1/0: division by 0 (error token is "0")` | 0 |

Four details matter for anyone trying to reproduce this:

1. **The diagnostic carries source text.** `PROGRAM: line N: EXPR: division by
   0 (error token is "TOK")`, where `EXPR` is the expression *as written*
   (`1 / 0`, `x=1/0`, `1/0`) and `TOK` is the rest of the text from the offending
   operand on. `let`/`declare`/`((` add their own prefix, and `((` keeps the
   trailing space in the token (`"0 "`).
2. **Abandonment is at the top-level command, not the failing word.** With
   `echo "a$((1/0))b"; echo "same-line-after"` on one line, *neither* `echo`
   runs; the next line does. Inside a function the whole call is discarded:
   `f() { echo "in=$((1/0))"; echo "after-in-f"; }` never prints
   `after-in-f`, and `$?` after `f` is 1. This is bash's `exp_jump_to_top_level
   (DISCARD)`, not an ordinary command failure.
3. **The assignment target stays unset.** `${x-unset}` prints `unset`, not
   empty — the assignment never happened.
4. **`set -e` does not exit.** `set -e; x=$((1/0)); echo after` prints `after`
   and the script exits 0, while `$?` on the line after the assignment is 1.

## 2. What the emitted program does today

Same shapes, rendered and built by `rust_fixtures` (identical stdout in debug and
in `-O`; stderr empty; rc 0 in every case):

| source | emitted | printed |
|---|---|---|
| `echo "div=$((1 / 0))"` | `println!("div={}", __sh_div(1, 0));` | `div=0` |
| `printf '%s\n' "$((4 / 0))"` | `format!("%s\n", { let __v = (__sh_div(4, 0)).to_string(); if __SH_ARITH_ERR.swap(false, …) { String::new() } else { __v } })` | a blank line |
| `x=$((5 / 0))` | `let x: i64 = __sh_div(5, 0);` | `x=0` |

So the two profiles agree — this is **not** a debug/release divergence, and the
`wrap`/`ari` counters are not meant to catch it. It is a bash divergence that
both profiles share.

## 3. Why the runtime cannot currently match it

**a. The helper can only return a value.** `__sh_div`/`__sh_mod` are
`fn(i64, i64) -> i64`; the zero-divisor arm stores `true` into the global
`__SH_ARITH_ERR: AtomicBool` and returns 0. There is no way for a value to
abandon the statement that evaluates it.

The promotion slice does not change any of this. `x=$((1 / 0))` now renders as
a plain `let x: i64 = __sh_div(1, 0);` instead of a store write, and the same
three consumers of the flag and the missing `$?` remain: a promoted binding
still has to hold SOMETHING when the divisor is zero, and that something is 0
rather than "unassigned". Promotion removed the store round-trip; it did not
touch the error model.

**b. Three different consumers of one flag, and none of them aborts.**
- the number-formatting path (`echo "div={}"`) never looks at the flag, so the
  raw 0 is printed;
- the string boundary (`arith_string`) swaps the flag and substitutes
  `String::new()` — an empty argument, where bash prints nothing at all;
- the assignment path maps the flag to `0` (`let x = if __SH_ARITH_ERR
  .swap(false, …) { 0 } else { v };`), which is why `x` becomes 0 instead of
  staying unset.
None of them writes `__SH_RC`, so `$?` is untouched.

**c. One flag is not one error, so errors migrate.** The flag is global and is
consumed by whichever string boundary runs *next*. Measured:

```sh
x=$((1 / 0))
echo "x=$x"
printf '%s\n' "$((2 + 2))"
printf '%s\n' "$((3 + 3))"
```

bash: `x=` / `4` / `6`. Emitted: `x=0` / (blank) / `6` — the division's leftover
flag blanked an unrelated later expansion, and only the following one printed
correctly. A single bit cannot express "this command failed" and stay local to
that command.

**d. The diagnostic is not reconstructible at the helper.** The message needs
the line, the expression text and the error token. `__sh_div(a, b)` receives two
operands; by the time it runs, `1 / 0 + 1` has become `__sh_add(__sh_div(1, 0),
1)` and the token (`0 + 1`) is a property of the parser's position, not of any
call. The renderer does have line markup (`cur_line`, see the pipeline/line
sections of `docs/backend-rust-core-needs.md`), but not the folded source text.

**e. Abandonment needs statement-level control flow.** Emitting "if the flag is
set, set `$?` = 1 and skip to the end of the current top-level command" means a
labelled block (or an early-returning per-command function) around every
statement that contains a checked helper, and it has to skip a whole function
call when the error happened inside the callee. That is a shape the renderer's
straight-line statement emission does not have yet.

## 4. Where this is already recorded (and what keeps it honest)

- `docs/backend-rust-core-needs.md` §13 — the bug entry, corrected to the
  behaviour measured above.
- `src/fuzz_net.rs` — `KNOWN_GAPS` contains a `division by zero` entry, and the
  test `recorded_gaps_still_diverge_exactly_as_recorded` asserts both sides
  exactly: it fails if the gap closes (delete the entry) or if either side
  drifts (re-record it). The generator deliberately does not emit `$((1 / 0))`
  and says so in its doc comment.
- `fixtures/rust_idiom/src/67_arith_overflow.sh` — the overflow fixture says in
  place why division by zero is not among its asserts: the whole fixture is
  held to byte identity, and this shape is not.
- The census (`wrap`, `ari`) counts the *lowering* of the operators; neither
  counter can see a zero divisor, and no counter measures diagnostics or `$?`.

The gap is therefore recorded in three places with an executable assertion in
one of them. It is a known, bounded divergence, not an unnoticed one.

## 5. What closing it would take

1. **One error shape instead of three.** Delete the `{ 0 }` / `String::new()`
   substitutions: the flag must be consumed at statement granularity, before any
   consumer formats or stores the value.
2. **A statement-level abandon.** After each top-level command that may raise
   the flag, emit `if __SH_ARITH_ERR.swap(false, Ordering::SeqCst) {
   __SH_RC.store(1, Ordering::SeqCst); <skip to end of this command> }`, with
   the entire command (including a whole function call) inside a scope that can
   be left early. A function that raises must abandon its caller's command, so
   the flag has to be re-raised on return, not cleared.
3. **A diagnostic.** Carry `(line, expr_text, token)` into the raise:
   `__sh_arith_zero(line, "1 / 0", "0")` printing
   `{prog}: line {line}: {expr}: division by 0 (error token is "{token}")`, using
   the `cur_line` markup the pipeline/line work already maintains. The three
   prefixes (`let:`, `declare:`, `((:`) and the trailing space inside `((`
   belong to that call site.
4. **The gate.** A fixture comparing stderr exactly (the harness already has a
   `stderr-exact` opt-in) with the program path and line numbers normalised, plus
   a fuzz generator case that emits `/ 0` and `% 0`; then delete the
   `KNOWN_GAPS` entry, whose test will fail until it is deleted.

Until all four exist, `x=$((a / b)) || die` in a translated script reports
success where bash reports failure, which is the part of this divergence with a
real consequence for users.

## 6. Two gate holes the measurement exposed — both now closed

Both were found by the same `--only` probe that measured the transcripts
above, and both were holes because no fixture emitted the shape: the idiom
gate lints the emitted code of the fixtures, so a shape no fixture produces is
never linted.

- **`(( 1 + 1 ))` used to fail the build.** The arithmetic command lowers to the
  same `let __v = <expr>` shape as the `let` builtin, and that site wrapped the
  initializer in the extra pair `let_expr` adds for embedding:
  `let __v = (__sh_add(1, 1));` → `clippy::unused_parens`, promoted to an error
  by `-D warnings`. A `let` initializer needs no enclosing pair, so the site
  now unparens the rendered expression (the same `Self::unparen` the bool arm
  of `let_expr_bool` already used for exactly this reason).
- **`printf '%s\n' "p=$((2 + 2))"` used to fail the lint gate.** A `%s` slot
  whose argument is an INTERPOLATED word is a `format!` of its own, and nesting
  it in the template produced `format!("{}\n", format!("p={}", x))` →
  `clippy::format_in_format_args`. The slot assembly now takes the argument's
  own format APART and splices it into the template literal:
  `format!("p={}\n", x)` — one format parse instead of two, and the same text.
  The shape was general, not arithmetic-specific: `"q=$b"`, `"r=${b}x"`,
  `"r=$(cmd)"` and `"s=${b}x"` all arrived as nested formats and are all
  spliced now.

Each has a fixture (`75_arith_command`, `76_printf_interp_arg`) so the gate
builds and lints them in debug and in `-O` on every run, a unit test at the
renderer (`arithmetic_command_does_not_parenthesize_its_initializer`,
`printf_splices_an_interpolated_argument`), and byte-identical stdout against
bash in both profiles. Neither is a `KNOWN_GAPS` entry: those two gaps are the
`**` negative exponent and division by zero, and neither judgement changed.

## Reproducer

```sh
cd backends/sh
cat > fixtures/rust_idiom/src/ZZ_zero.sh <<'EOF'
echo "div=$((1 / 0))"
echo after
x=$((1 / 0))
echo "x=${x-unset}"
printf '%s\n' "$((2 + 2))"
EOF
cargo run --quiet --bin rust_fixtures -- --only ZZ_zero   # shows bash vs dbg vs rel
rm -f fixtures/rust_idiom/src/ZZ_zero.sh fixtures/rust_idiom/expected/ZZ_zero.rs
```

The harness prints `bash → …`, `dbg → …`, `rel → …` with exit codes for any
fixture that diverges, which is how every transcript in this file was measured.
