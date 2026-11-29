# Rust backend — variable promotion slice and poison list

Shell variables are only real Rust `let` bindings inside a slice the emitter can
prove. Everything outside it keeps the `__SH_VARS` store (`__sh_v_s`,
`__sh_v_set_s`, …). This document is the written rule; `Poison` /
`poison_report` in `src/rust_backend.rs` are the executable form, and
`promotion_poison_tests` is the table that fails if either rots.

## The slice

A name is promoted when **all** of these hold (decided from the IR, never from a
fixture name):

1. it is *declared* — some statement in the program writes it (an undeclared
   name reads the process environment, and a `let` would shadow that with "");
2. its **first** mention is a write at the top level of the scope the binding
   lands in (that is where the `let` sits), and it is read at least once;
3. every mention sits in **one** scope (`use_scopes`): `Main`, or one function
   whose body the analysis owns — so bash's dynamic scoping cannot apply;
4. it is not special (`$?`, `$#`, …), not an array/assoc element, and no
   construct in the program reaches it dynamically (the poison list below);
5. no mention is *pinned* (a closure body, a separate process, asm).

Written more than once ⇒ `let mut`. Written once from a single escape-free
string literal ⇒ a `&'static str` borrow rather than an owned `String`.

## The poison list

Program-scoped entries refuse **every** name in the program; name-scoped ones
refuse only the names they reach.

| category | construct | scope | why a `let` cannot serve it |
|---|---|---|---|
| `eval` | `eval` | program | can write any name at run time |
| `source` | `.` / `source` | program | sourced text can write any name |
| `nameref` | `declare -n` / `local -n` / `-g` | program | aliases storage by a run-time name |
| `indirect-name` | `${!name}`, non-literal `getVar`/`setVar` key | program | the name is computed at run time |
| `subshell` | `( … )`, `cmd &` | program | the copy's writes are discarded |
| `trap` | `trap '…'` | names | the name is spelled inside code that runs later |
| `export` | `export NAME` | names | the environment copy is part of the value |
| `readonly` | `readonly NAME` | names | a later write must be refused at run time |
| `printf-v` | `printf -v NAME` | names | writes the name as an argument word |
| `unset` | `unset NAME` | names | removes the name, not just its value |
| `read-into` | `read`, `mapfile`, `readarray`, `getopts` | names | same: names arrive as words |
| `function-local` | `local` inside a function | — | detected; the *safe* shape when the uses are provable |
| `bash-c` | `bash -c …` | — | detected; an unexported name is invisible to the child, so promotion is faithful |
| `nounset` | `set -u` | — | detected; a promoted name is bound before any read |

The three "detected, not refusing" rows are reported so they cannot silently
disappear, but the test table pins them with that classification and the reason
above; `export` is what actually reaches a child process, and it refuses.

## Store isolation at a subshell boundary

bash runs every pipeline element and every `$( … )` / backtick body in a
**subshell**: it reads the parent's variables and its writes die with the
child. The emitter inlines a builtin stage (no process), so "die with the
child" has to be modelled explicitly — otherwise

```sh
i=1; export i
echo x | while read -r v; do i=$(( i + 1 )); done
echo "$i"          # bash: 1
```

prints `2`. The rule is one fork per boundary, and only where it can matter:

* `__sh_v_fork()` copies the variable table into a local and `__sh_v_restore`
  puts the parent's table back, so the stage reads the parent's values (a
  plain `mem::take` would empty the store under the stage's reads) and its
  writes never escape. `__ShStore: Clone` exists for this one call site.
* The wrapper is emitted only when the inlined body actually mentions a store
  access (`__sh_v_`). A read-only stage, or a program with no store at all,
  is byte-identical to before: no snapshot, no clone, no lines.
* `( … )` keeps its own isolation, which was already correct — the two paths
  do not interact (the subshell body runs against its own store from the
  start).
* An input REDIRECTION is **not** a subshell: `while read …; done <<EOF`
  writes the parent, and `43_pipeline_store_forms` asserts that so the fork
  cannot be widened to redirections.
* `21_pipeline_interleave` covers stage ORDER; the fork changes nothing there
  because its stages never write a stored name.

Declaration shapes (`declare`, `declare -i`, `typeset`, `readonly`, `local`,
`local -i`, `declare -n`) were already routed through the one store or a
`let`; what was missing was a fixture, so the `pvar` pin (per-variable
statics) was satisfied by absent coverage. `42_declare_store_routing` declares
all of them, so `pvar = 0` is now a measured zero.

## The write path is split by shape

`declare -x`, `declare -a` and `declare -A` routed their writes through
`__SH_VARS` correctly but did not COMPILE: the store carried the refusal state
(`readonly` per entry, `ro_trip`/`unwind`/`at_line` per store) and a plain
declaration never reads any of it, so `-D warnings` failed them as `dead_code`
— the one fix (`#[allow]`) the pins forbid.

The store is now emitted in pieces, each defining a disjoint set of names and
each prunable on its own:

| piece | defines | emitted when |
|---|---|---|
| `vars` | the types, `__sh_v_get`/`_s`/`_set_s`, `save`/`restore_one`/`export` | any store use |
| `vars_put` | `__sh_v_put`: the plain write | a program that cannot refuse |
| `vars_put_ro` | `__sh_v_put`: the write that refuses (keeps the value, status 1) | a program with `readonly`/`declare -r` |
| `vars_unset` / `vars_unset_ro` | `__sh_v_unset`, plain vs refusing | same split |
| `vars_ro` | `__sh_v_rc_trip`, `__sh_v_unwind_*`, `__sh_prog`, `__sh_v_at`/`_where`, `__sh_v_mark_readonly` | any refusal path |

Selection happens at emit time (`program_readonly`, from
`program_declares_readonly`), the same way `print_words` picks its variant, so
a shape only touches the state it needs. What is left over after the
per-function prune is then removed field by field: `prune_store_fields` drops
a field whose name appears nowhere outside the struct declaration and the
struct literals (comments do not count as reads — the docs above a field were
themselves keeping `ro_trip` alive), and rewrites every `__ShStore { … }`
literal to match. So `declare -x` ships a store with `vars` and `exported`
only, and `readonly` still ships the full refusal state.

Two shapes reached new emit paths and needed fixing on the way: an int-homed
`declare -a arr=(1 2 3)` writes `Vec<i64>` through the numeric setter (it used
to write `Vec<Word>` and fail E0308), and `${arr[@]}` now folds its constant
offset/length at render time instead of emitting `0 < 0` and five `as` casts
that clippy rejects.

## Fixtures

| fixture | proves |
|---|---|
| `40_pipeline_store_isolation` | a pipeline stage's arithmetic and plain writes (exported and not) never reach the parent (`while read` and bare `read`) |
| `41_capture_store_isolation` | the same for `$( … )` and a backtick body, exported and not, plain and arithmetic |
| `42_declare_store_routing` | every declaration shape binds through the store or a `let`; zero per-variable statics |
| `43_pipeline_store_forms` | a `printf`-fed stage is isolated; a heredoc loop is NOT (it writes the parent); a `( … )` stays isolated |
| `44_declare_export` | `declare -x` writes and reads through the store (no `__SHV_` static), `${ex-none}` on an unset name, `unset` |
| `45_declare_indexed` | `declare -a`: indexed read, negative index, `${#arr[@]}`, `"${arr[@]}"` iteration, element write |
| `46_declare_assoc` | `declare -A`: key/value read, `${#map[@]}`, `${!map[@]}` (order-independent — see gaps) |
| `47_readonly_refuse` | `readonly`: the write is REFUSED (status 1, value survives), both `readonly r=1` and the mark-then-assign form |
| `48_echo_mixed` | plain `echo`, `echo -n` and captures in ONE program: every `__sh_print_words` call site agrees on arity |
| `28_promote_safe` | `name`, `n` are `let mut` bindings; no store call for either |
| `23_promote_split` | `plain` (borrow) and `greeting` promote in the same program where `printf -v target` stays stored |
| `29_promote_poison` | `export`/`readonly`/`unset`/`printf -v` names keep the store |
| `30_promote_eval` | `eval` refuses the whole program (still renders and matches bash) |
| `31_promote_trap` | `trap`'s name keeps the store |
| `32_promote_nameref` | `declare -n` refuses the whole program; the write through the alias still lands on the target |
| `33_promote_read` | `read`'s name keeps the store |
| `13_dynamic_scope` | a function reading the caller's variable is not promoted |

`PROMOTION_EXPECT` in `src/bin/rust_fixtures.rs` pins the positive and negative
names per fixture, so a silent widening (a poison name becoming a `let`) or a
silent narrowing (a safe name falling back) fails `--check` by name.

## Known gaps (found by this slice, not fixed by it)

These are pre-existing and each has a minimal repro; none of them is exercised
by a committed fixture, which is why they are written down here instead.

1. **Process substitution is not modelled by the core.** `cat <( echo hi )`
   and `cat < <( echo hi )` both lower to `bash -c "… \`IR debug dump\`"`, so
   the consumer prints nothing. The backend's `__ps_tmp` / FIFO path only
   handles producers the core already lowered; nothing does today. Fixing it
   is a front-end + IR slice, not an emitter one.
2. **`${!map[@]}` / `${!arr[@]}` iterate in a different ORDER than bash.** The
   rendered map is a `BTreeMap` (sorted) and bash walks an associative array in
   hash order, so a fixture cannot assert the sequence. `46_declare_assoc`
   sums key lengths instead; giving the store an insertion-ordered map is the
   fix, and it is a store-shape change, not an emitter one.
3. **`__sh_print_words` arity** is now uniform: `drop_true_nl_arg` only fires
   when EVERY call site has the two-argument shape with a literal `true`, and
   `48_echo_mixed` exercises plain `echo`, `echo -n` and captures in the same
   program, so a disagreement fails `--check` instead of hiding behind the
   constant the old corpus happened to bake.

## Checks

```
cargo run --bin rust_fixtures -- --check   # behaviour + promotion pins + drift
cargo run --bin rust_fixtures -- --score   # idiomatic counts, per family
cargo test --lib promotion_poison_tests    # one case per poison category
cargo test --lib rust_backend::            # emitter tests
```
