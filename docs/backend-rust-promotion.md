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

## Fixtures

| fixture | proves |
|---|---|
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

## Checks

```
cargo run --bin rust_fixtures -- --check   # behaviour + promotion pins + drift
cargo run --bin rust_fixtures -- --score   # idiomatic counts, per family
cargo test --lib promotion_poison_tests    # one case per poison category
cargo test --lib rust_backend::            # emitter tests
```
