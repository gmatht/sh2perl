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
| `set` | `set --`, `set -e`/`-x`/… | — | does NOT poison: neither form writes a name (`set --` replaces the positionals, the flags flip options), and refusing every script containing a `set` would demote them for no soundness gain. `set -u` is the `nounset` row above |

The three "detected, not refusing" rows are reported so they cannot silently
disappear, but the test table pins them with that classification and the reason
above; `export` is what actually reaches a child process, and it refuses.

## Where the `let` lands: the binding point

The slice promotes a name only when the statement that owns its `let` is
provable, and there are exactly two such statements:

* **the first mention is a top-level write** (`n=1` at the top of the scope), or
* **a `local NAME=<value>` whose declaration is the first place the owning
  function mentions the name** (`local acc=0`). `local_decl_binding` decides
  that second shape, and it is deliberately narrow:

  - the declaration must carry a VALUE. `local x` alone creates nothing for a
    `let` to bind, so the binding would land at a later write with a window in
    which bash reads `""` and Rust has no name — the store keeps it;
  - every mention must be inside the declaring function. A callee reading a
    caller's `local` is bash's dynamic scoping (`64_promote_dynamic_scope`'s
    `inner`), which no `let` can express;
  - a name a `for … in` also binds keeps the store: the loop already has a
    binding of its own, and choosing between the two is a guess.

`IrStmt::Declare` in the emitter then does the rest without a special case: the
name is filtered out of the `__sh_local_guard` list (a `let` is function-scoped,
so there is nothing to restore) and the write goes through `write_num`/
`write_str`, which emit the `let` at that statement. A promoted name is also
excluded from the `maybe_unset` store-read path in `getvar_str`: a promoted
binding is created at its declaration, so the "read before it is set" window
the store view exists for cannot happen.

`79_all_let` / `80_poison_names` are the pair that proves the BOUNDARY of the
slice, from both sides, in the gate rather than in prose:

* `79_all_let` has every name in the slice (`greeting`, `count`, `total`,
  `spaced`: one top-level write each, read afterwards, one scope, nothing on the
  poison list). It is listed in `STORE_FREE_FIXTURES`, so the harness fails if
  the program declares a store or addresses even ONE store key — and its output
  is compared against bash in debug and release, which is what pins that the
  promoted path agrees with the store path on quoting, word splitting,
  unset-vs-empty, order and status.
* `80_poison_names` holds the name-scoped half of the list, one construct per
  name — `export`, `readonly`, `printf -v`, `unset`, `read` — plus `kept`, a
  control of EXACTLY the slice's shape that is promoted. It is listed in
  `STORE_RESIDENT_FIXTURES`, so the harness fails if it stops addressing store
  keys; and because the control is promoted, forgetting a poison item makes the
  program print something bash does not, which the behaviour comparison catches
  too.

`72_promote_local_fn` / `73_promote_local_poison` are the pair that proves it:
both declare `local acc=0` and `local step=1` in a function, and in the second
one `printf -v acc` refuses `acc` alone (reason: "printf -v writes the name as
an argument word") while `step` is still promoted.

## Reads before a write, and one whole-program refusal

A name whose first mention is not a top-level write may be READ while still
unset (bash runs statements in order, so only a top-level write is guaranteed
to have happened). bash reads such a name as the empty string. The store's int
getter answers `0` for a missing entry, so the **string** read of such a name
takes the store's text view (`__sh_v_s`, "" when missing, digits when set)
while an **arithmetic** read keeps the numeric one (`__sh_v_i`, unset = 0, as
bash's `$(( ))` does). `read_before_assignment_is_empty_but_arithmetic_still_
reads_zero` pins that pair, and `64_promote_dynamic_scope` pins it end to end
(`u` is written only inside a branch that does not run).

A pipeline whose stage carries an output REDIRECT (`echo hi | cat > /dev/null`)
refuses the WHOLE program: every name is demoted, not just the stage's. That is
measured rather than assumed (`63_promote_shapes` uses an unredirected stage
for its promoted read-after-pipeline shape and says so in the script). Narrow
it only with a fixture that shows the parent's promotion surviving the sink.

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
| `vars_ro` | `__sh_v_rc_trip`, `__sh_v_unwind_*`, `__sh_prog`, `__sh_v_at`/`_where`, `__sh_v_mark_readonly` | offered with the store, kept only while a refusal path references it |

Selection happens at emit time (`program_readonly`, from
`program_declares_readonly`), the same way `print_words` picks its variant, so
a shape only touches the state it needs. What is left over after the
per-function prune is then removed field by field: `prune_store_fields` drops
the four conditional fields (`readonly`, `ro_trip`, `unwind`, `at_line`) when
no surviving code READS them — a read is a `.field` access, so comments and
the `readonly: false` in an initializer do not keep one alive. The removal
edits only the two literals the emitter writes (the `__SH_VARS` initializer
and `__ShVar::empty()`), matched by line shape rather than by parsing every
struct literal in the program. So `declare -x` ships a store with `vars` and
`exported` only, and `readonly` still ships the full refusal state.

Two shapes reached new emit paths and needed fixing on the way: an int-homed
`declare -a arr=(1 2 3)` writes `Vec<i64>` through the numeric setter (it used
to write `Vec<Word>` and fail E0308), and `${arr[@]}` now folds its constant
offset/length at render time instead of emitting `0 < 0` and five `as` casts
that clippy rejects.

## Pipelines and process substitution are spawned, not handed to a shell

Every pipeline stage whose argv the renderer can spell is spawned by the
emitted program itself and the stages are connected with REAL OS pipes
(`__sh_pipe`). A stage that redirects its stdout/stdin to a FILE is the same
story: `__sh_stage` spawns it with that fd wired, and the next stage gets EOF
from the closed pipe, which is what bash gives it. `grep … > out | wc -c` and
`wc -l < in` therefore no longer reconstruct shell text; the old
`__sh_spawn("grep … > out | wc -c")` route is gone from the corpus.

Process substitution is lowered the same way. The shared
`transforms/process_subst` pass still materializes `<(...)`/`>(...)` into
`mktemp` + producer-write + consumer + `rm` for the renderers that need the
temp-file form, and records the direction in the write redirect's otherwise
unused `interpolate` bit. The Rust renderer recognises that statement group
(`ps_block`, including the flattened form the structuring passes leave) and
replaces the whole materialization with a FIFO:

* the consumer is spawned as a real process (or gets the FIFO on stdin for
  `cmd < <( … )`), before the producer starts;
* the producer writes the FIFO with a blocking write-only open — that open is
  the rendezvous with the consumer, so the producer cannot race ahead, write
  and close before the consumer opens the read end;
* process-in runs the producer against a snapshot of the variable store (a
  subshell's writes die with it) and takes the CONSUMER's status; process-out
  runs the consumer on a thread while the producer stays in the current
  shell and keeps ITS status (`printf x > >(grep zzz); echo $?` is 0);
* `__sh_ps_spawn`/`__sh_ps_wait` do the spawn/wait with the same capture and
  output-redirect sinks as the rest of the runtime, and the FIFO is unlinked
  when both sides are done. The FIFO path is MOVED into its thread (no
  `.clone()`), and the variable store is snapshotted only when the producer
  body actually reads a variable.

The shell fallback is now counted, not described: `BASH_FALLBACK_MAX` in
`src/bin/rust_fixtures.rs` pins `Command::new("bash")` sites in emitted code
at **3** (before the native pass it was 5; 2 after it, 3 once
`52_procsub_compound` exercised the documented compound-consumer route), and
`BASH_FALLBACK_FIXTURES` allows them only in `22_vars_store` (the source
literally writes `bash -c` with an env prefix, which the argv route does not
spell yet), `31_promote_trap` (a trap body is shell text evaluated later) and
`52_procsub_compound` (a `while` consumer is not one spawnable argv). Any
other fixture that ships a shell fails the run by name.

## One status mapper for every spawn

`$?`, `${PIPESTATUS[*]}`, `${PIPESTATUS[0]}` and the diagnostic bash prints for
a command that never ran are ONE question asked in five places, so they are
answered by one helper set (`__sh_status`, `__sh_spawn_status`,
`__sh_set_pipestatus`, `__sh_ps_words`, `__sh_ps_at`/`__sh_ps_word`):

* `__sh_status(ExitStatus)` is the bash number for a finished child — its exit
  code, or `128 + signal` when a signal killed it. Every waiting path asks it
  (`__sh_pipe`, `__sh_stage`, `__sh_run`, `__sh_run_argv`, `__sh_ps_wait`,
  `__sh_capture_rc`), so a SIGTERM stage is 143 in all of them instead of the
  old `code().unwrap_or(1)` (which reported 1).
* `__sh_spawn_status(prog, err, line)` classifies a spawn that never started by
  its `io::ErrorKind`: `NotFound` → **127**, `PermissionDenied` → **126**,
  anything else → **1**, and prints bash's own line
  (`prog: line N: cmd: command not found` / `: Permission denied` — a path is
  reported with the system wording, a bare name as "command not found"). The
  line is a LITERAL argument at the call site (`__sh_pipe(…, 4)`), taken from
  the same address-keyed line map the readonly refusal markers use, so the
  program never names a line it did not come from. A statement the IR carries
  no line for passes 0 and the mapper omits the prefix rather than guessing.
* `__sh_pipe` records one status per stage whether the stage RAN or not. A
  stage that fails to spawn still occupies its PIPESTATUS slot, and the later
  stages still run — with EOF on stdin, not this process's stdin — so
  `nosuch | cat` is pipeline status 0 with `PIPESTATUS=(127 0)`, exactly bash.
* A plain external simple command (`name word…`, no per-command env, not a
  builtin) is now spawned by the emitted program (`__sh_run_argv`) instead of
  being handed to `bash -c` as reconstructed text. That is what makes the
  127/126 classification possible at all: a child shell reports its own
  `bash: line 1:`, never the script's line. Everything whose argv cannot be
  spelled still goes through `__sh_run`, and its status still comes from the
  same mapper.
* PIPESTATUS is READ from the status cell, not from the variable store:
  `${PIPESTATUS[*]}`, `${PIPESTATUS[i]}`, `PIPESTATUS[i]` and
  `${#PIPESTATUS[@]}` all lower to `__sh_ps_words()`/`__sh_ps_at(i)` at the
  renderer's accessor entry points. A program whose only variable-shaped state
  is PIPESTATUS therefore carries no store at all — it used to drag
  `__SH_VARS`, `__ShVar`, `__ShVal` and the whole read path in with it, and the
  generated program then failed to build under `-D warnings` because those
  pieces were dead code.

What still uses the temp-file form: a process substitution whose consumer is
not a single spawnable external command (a compound body, for example). That
is the transform's documented fallback, and it cannot hide — it shows up as a
`Command::new("bash")` site under a fixture outside the allowlist, and
`52_procsub_compound` exercises it deliberately (one counted site) so the
route is covered by behaviour as well as by prose. `pipefail`
is not modelled by this backend, so no fixture asserts it.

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
| `49_pipeline_native` | plain, multi-stage and failing pipelines, a redirected stage, and an input-redirected command — all spawned with real pipes/files, no shell |
| `50_procsub_read` | `cat <(…)`, two process substitutions in one `diff`, `cat < <(…)`: consumer status, not producer status |
| `51_procsub_write` | `printf > >(cat)` and `printf > >(grep zzz)`: bytes reach the consumer, `$?` stays the producer's |
| `52_procsub_compound` | `printf > >(while read …; done)`: the consumer is compound, so this is the DOCUMENTED temp-file fallback with one counted `bash -c` site; stdout/status still match bash |
| `53_status_native` | a lone missing command and a lone non-executable file are 127/126, their pipeline forms are pipeline status 0 with `PIPESTATUS=(127 0)`/`(126 0)`, and the stderr is byte-identical to bash's `f.sh: line N: cmd: command not found` / `Permission denied` (`# stderr-exact:`) |
| `55_indirect_expand` | `${!ref}` reads the name at run time: the read is a store read, and the program still matches bash |
| `56_pipestatus` | every stage's `${PIPESTATUS[i]}` is observable, so no stage may lose its status write (`false \| true` is `1-0`, not `1-1`) |
| `57_printf_v` | `printf -v NAME` writes TEXT into the store: an earlier literal is not folded and a numeric home is not assumed |
| `58_capture_only_status` | a command substitution as the ONLY spawn still ships the status mapper it calls |
| `59_nested_arg_clone` | a `.clone()` that is a FUNCTION ARGUMENT is a move: it must survive the pass that drops formatting-argument clones |
| `60_dead_store_overwrite` | a store overwritten before any read is dead even when the binding is hoisted mid-program |
| `61_fd_file_truncate` | `exec 3>f` opens (truncates) at exec time, twice over; `exec 3>&-` spawns nothing |
| `54_status_signal` | a signal-killed stage is `128+signal` in PIPESTATUS (143 for SIGTERM), mid-chain signal and mid-chain missing command both leave the chain's status to the last stage — the missing one prints ONE bash diagnostic at its own line |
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

## The differential fuzz net

Sixty-one hand-written fixtures cannot show that the text-rewriting passes are
safe: `drop_single_use_clones` decides whether to delete a `.clone()`
by COUNTING the identifier in the surrounding line, `drop_true_nl_arg` decides
an arity from the set of literals at call sites, `specialize_literal_printf`
decides a format from a string. Each of those can only be trusted on shapes
nobody thought to write down. `src/fuzz_net.rs` is the net that generates
those shapes.

```bash
cargo run --bin rust_fixtures -- --fuzz            # the GATE, same code path
cargo run --release --bin rust_fuzz                # the standalone binary
cargo run --release --bin rust_fuzz -- --seed 7 --cases 120
cargo run --release --bin rust_fuzz -- --regress   # committed regressions only
cargo run --release --bin rust_fuzz -- --script case.sh --profile both
cargo test --test fuzz_net                         # the same net, small corpus
```

`--fuzz` in the harness is thin wiring: it calls `fuzz_net::drive` with the
defaults, so the gate and the CI test are one implementation.

**What one case is.** A program is generated from a seeded LCG, rendered
through the backend, and compiled TWICE — plain `rustc` (debug assertions and
overflow checks on) and `rustc -O`. It is then executed three times: under
`bash`, and under both builds, in fresh directories. stdout, stderr, the exit
status AND the files left behind must all match; `--keep` leaves every
artifact (`<tmp>/seed<N>/case<NNNN>/main.rs`) for inspection. Generated code
that fails to compile, fails clippy (`-W clippy::pedantic -D warnings`, the
same strictness as the fixture gate), panics, or writes different bytes is a
failure — never a skip.

**Knobs.** `--seed N` (one set; default is `DEFAULT_SEEDS`, eight sets),
`--cases N` (programs per set, default 12 → 96 programs), `--profile
debug|release|both`, `--keep`, `--script F` (replay one program the report
printed), `--regress` (only the committed corpus). Every parameter is a
function of the seed, so the same seed replays the same programs, byte for
byte.

**The grammar.** A typed prelude (`a=0`, `b="seed"`, `c=3`, `d="w"`,
`sp="x y"`) plus 3–8 statements drawn from 55 arms: simple commands with
literal args, quoting vs word splitting, parameter expansion
(default/alternate, length, substring, strip, substitution, case ops),
arithmetic (including i64 overflow/wrap and masked shifts), assignments and
`$(( … ))` accumulator loops, `if`/`[` comparisons, `while read`, `case`,
`for` over words, pipelines (native multi-stage, into a capture, `PIPESTATUS`
reads), subshells and `(exit N); echo $?`, redirects (`>`, `>>`, `<`, group,
`exec N>f` + `>&N`), globs, `printf` with literal and runtime formats,
`local` shadowing across a call, a name written in a function body and read
across the call boundary, `$?` after success/failure/`:`, `${!ref}`,
`printf -v NAME`, and shapes that must stay in the store (poison names,
borrowed-only reads). `SHAPES` names eleven of these; a DEFAULT run FAILS if
any of them was never generated, so a generator edit that quietly loses a
shape is red rather than silent. Seeded coverage counts are printed
(`readonly_case=`, `overflow_case=`, `dead_case=`).

**No diff is muted.** A failure writes the minimised program to
`fixtures/rust_fuzz_regressions/seed<seed>_case<NNNN>_<cause>.sh` and REPLAYS
it on every later run (and in `cargo test --test fuzz_net`); it stays
committed and red until the render path is fixed. The corpus is currently
twenty programs, and the bugs it found are fixtures of their own:

| found by the net | fix | fixture |
|---|---|---|
| `${PIPESTATUS[i]}` read, but a stage's status write was dead (an in-process stage reported the chain's status: `1-1` for `false \| true`) | `prog_reads_pipestatus` gates the unread-status liveness | `56_pipestatus` |
| `printf -v NAME` treated as a constant / as an integer home | `printf -v` poisons the name in the const, numeric-lift and copy-propagation analyses | `57_printf_v` |
| a program whose ONLY spawn is a command substitution emitted `__sh_capture_rc` without `__sh_status` (E0425) | `helper_deps`: `capture_rc` depends on `status` | `58_capture_only_status` |
| `println!("{}", f(b.clone()))` lost the clone, moving `b` into `f` (E0382) | `drop_single_use_clones` requires the clone to BE the formatting argument (paren depth 1) | `59_nested_arg_clone` |
| `hn=3; echo hoist; hn=3; while …` — the hoisted binding's first store was dead (`unused_assignments`) | `drop_dead_local_stores` rule 1b: an unconditional same-indent overwrite that reads nothing makes the earlier store dead | `60_dead_store_overwrite` |
| `exec 3>f` twice appended instead of truncating | `redirect_render` opens (`File::create`) at exec time for fd>2 file targets | `61_fd_file_truncate` |
| `${!ref}` indirect read (earlier pass) | renderer arms + `copy_propagation::is_indirect_read` | `55_indirect_expand` |
| `__sh_print_words` arity: a nested call was invisible to the uniformity scan, so `drop_constant_nl_arg` dropped the parameter under a `, false` call (E0061) | the scan collects NESTED calls and the strip recurses | `58_capture_only_status` (its capture prints through a print word) |
| `exec 3>&-` (redirects only) shelled out to `bash -c ""` | the `exec` arm stores status 0 and spawns nothing | `61_fd_file_truncate` |

**Does the net bite?** Two injections were run and reverted, not shipped:
making `drop_single_use_clones`'s nested-argument test unconditional put
`seed6_case0000_rustc-error-e0382-borrow-of-moved-value-b` back to E0382
(`failed=1`, exit 1); making `__sh_add` subtract produced `seed 2 case 0000
DIVERGED (debug)` on a freshly GENERATED program, `matched=9 diverged=3`,
exit 1, with the program text printed — the report is `--seed 2 --cases 12`
away from reproducing.

**Deliberate narrowings** (both in `generate`, both asserted): no unquoted `!`
inside a word, because the front end splits `echo a!b` into two words (a
front-end defect, not the backend's); and `cat FILE` only reads a file this
program wrote with a terminating newline, because the `cat` → `ForEachLine`
lowering prints one newline per line and an unterminated last line is a known
gap (see below). Neither is a silenced diff: nothing in the grammar is
generated, compared and then excused.

## Known gaps (found by this slice, not fixed by it)

These are pre-existing and each has a minimal repro; none of them is exercised
by a committed fixture, which is why they are written down here instead.

1. **`${!map[@]}` / `${!arr[@]}` iterate in a different ORDER than bash.** The
   rendered map is a `BTreeMap` (sorted) and bash walks an associative array in
   hash order, so a fixture cannot assert the sequence. `46_declare_assoc`
   sums key lengths instead; giving the store an insertion-ordered map is the
   fix, and it is a store-shape change, not an emitter one.
2. **A process substitution whose consumer is compound** (`>(while read …)`,
   a subshell body) is not a single spawnable argv, so `ps_block` refuses it
   and the transform's temp-file materialization renders as before. It is a
   counted fallback (the fixture fails by name if it ships a shell), not a
   silent route; `52_procsub_compound` exercises it and pins the count at 3.
3. **`cat FILE` on a file whose last line has no newline** prints one newline
   per line, so `printf x > f; cat f` emits `x\n` where bash emits `x`. The
   fuzz grammar writes every file it reads with a newline on purpose (that
   narrowing is asserted in `generate`); the lowering, not the fixture, is
   where the fix belongs.
4. **`__sh_print_words` arity** is now uniform: `drop_true_nl_arg` only fires
   when EVERY call site has the two-argument shape with a literal `true`, and
   `48_echo_mixed` exercises plain `echo`, `echo -n` and captures in the same
   program, so a disagreement fails `--check` instead of hiding behind the
   constant the old corpus happened to bake.

## Checks

```
cargo run --bin rust_fixtures -- --check   # behaviour + promotion pins + drift
cargo run --bin rust_fixtures -- --fuzz    # 96 generated programs, bash vs Rust
cargo run --bin rust_fixtures -- --score   # idiomatic counts, per family
cargo test --lib promotion_poison_tests    # one case per poison category
cargo test --lib rust_backend::            # emitter tests
```

## The store: ONE per program, not one per variable

Everything promotion refuses shares a single store. It is one
`thread_local! { static __SH_VARS: RefCell<__ShStore> }` per program —
`__ShStore { vars: BTreeMap<String, __ShVar>, ro_trip, unwind }`, where
`__ShVar { val: __ShVal, readonly, exported }` and `__ShVal` is the class
(`Str`/`Int`/`Words`/`Ints`/`Map`). There is no `static __SHV_<name>`
anywhere: twelve stored variables in `22_vars_store` are one static, and the
harness pins both halves — `VSTORE_MAX = 1` (store statics per program) and
`PER_VAR_STATICS_MAX = 0` (per-variable statics), plus a per-fixture
`PER-VARIABLE-STATIC` / `STORE-FANOUT` / `STORE-MISSING` assertion that names
the program the corpus maximum could not.

Consumers, all through the one store under the variable's own key:

| consumer | emitted form |
|---|---|
| scalar read / write | `__sh_v_s("n")`, `__sh_v_set_s("n", …)` (`_i` for integers) |
| substring / length | `__sh_v_len("n")`, the `__sh_v_s` path then slicing |
| array element read / write / length | `__sh_v_w_at("arr", i)`, `__sh_vw_w("arr", \|v\| …)`, `__sh_v_len("arr")` |
| map entry | `__sh_v_m`/`__sh_vw_m`, `__sh_v_put`/`__sh_v_unset` |
| `readonly` / refused write | `__sh_v_rc_trip()` + `__sh_v_at(line)` for the message |
| `local` on a stored name | `let __sh_local1 = __sh_local_guard(&["n"]);` — save and restore in the same store |
| `export`ed value a child reads | `__sh_v_export("exported")`, then the child's env sync |

`66_store_forms` is the fixture that exercises every row of that table at once
(cross-scope write and read, a promoted `local` shadowing a stored name, an
exported value read by a child process, and an array element write/read/length),
and `STORE_SHAPE_EXPECT` asserts those exact shapes in its emitted text, so a
wrong store shape fails on text rather than surviving because the output
happened to match. It also found a real bug: a WORD array's element write
emitted the int array's closure accessor `__sh_vw_n`, a helper the program never
registers — the word class's `__sh_vw_w` is the right one, and fuzz arm 60 keeps
that shape in the net.

## The promotion counter, pinned exactly

The slice is measured by one number and guarded from both sides. The census
column `let` counts how many shell names became a real Rust binding (`let`,
`let mut`, or a `for … in` binding) instead of a store entry; `PROMOTED_TOTAL`
pins the corpus sum at its measured value, and `PROMOTED_FIXTURES` pins the
same number PER FIXTURE, so the boundary cannot move quietly:

| | pinned | measured | guard that fires by fixture name |
|---|---|---|---|
| corpus promotion total | `88` | 88 over 39 programs | `let  promoted to `let` bindings   pinned 88   measured …` |
| a listed program's count | its own row | e.g. `67_arith_overflow` 10 | `PROMOTION-PIN: N shell name(s) became a `let`, pinned M — the safe slice moved (now [...])` |
| a program with no row | `0` | 0 | `PROMOTION-WIDENED: N shell name(s) became a `let` in a program with no pin` |
| the individual names | `PROMOTION_EXPECT` | — | `PROMOTION-NARROWED` / `PROMOTION-STORE-ROUNDTRIP` |
| store-side footprint | `STORE_DECLS_TOTAL` 40, `STORE_KEYS_TOTAL` 96 | 40 / 96 | `STORE-LEAK` / `STORE-RETIRED` |
| per-variable statics | `0` | 0 | `PER_VAR_STATICS_MAX` |

The counts come from the SAME pass the renderer runs (`compute_local_vars`),
never from counting `let` keywords in emitted text, so a promoted name that
stopped being emitted cannot hide behind a helper's own `let`. `PROMOTION_EXPECT`
remains the name-level half: `28_promote_safe` must bind `n`/`name`,
`29_promote_poison` must keep `exported`/`fixed`/`gone`/`made` in the store,
and so on for every poison fixture — with the reason read out of the one
[`Poison`] table (`refusal_reason` → `Poison::why()`), so a widened slice fails
with a sentence instead of a diff.

### Reverted probe (the guards really fire)

`compute_local_vars` was made to return no locals (the predicate refuses every
name), then two fixtures were re-run and restored:

```
28_promote_safe      PROMOTION-NARROWED: `n` is in the safe slice but is no longer promoted
28_promote_safe      PROMOTION-STORE-ROUNDTRIP: promoted `n` still reaches the store under its own key
28_promote_safe      PROMOTION-PIN: 0 shell name(s) became a `let`, pinned 2 — the safe slice moved (now [])
  let  promoted to `let` bindings partial: pinned   88   measured    0
77_promote_poison_list PROMOTION-NARROWED: `kept` is in the safe slice but is no longer promoted
77_promote_poison_list promotion `exported`: refused — export makes the environment copy part of the value
```

Every line names the fixture and, where a name moved, the name. Behaviour still
matched bash in both profiles with the predicate off (`debug=bash release=bash
a1=ok`) — the fallback is the store, which is the whole point of the boundary.
Restoring the predicate and re-running both fixtures regenerated byte-identical
expected files (`md5sum -c` OK), so the probe cannot leave a blessed regression
behind.

### A poison reason must be the reason that actually fires

`poison_report`'s name matcher read only `IrExpr::Str` words, and a declaration
whose value is an expression arrives as an INTERPOLATED word: `readonly
fixed=$((2 + 2))` carries `fixed=` as its literal prefix and the arithmetic as a
run-time part. The name was therefore invisible to the `readonly` category and
`77_promote_poison_list` refused it with the catch-all ("never assigned") instead
of the `readonly` it hits — a refusal that is right for the wrong stated reason,
which is exactly what the fixture's report is supposed to prevent. The matcher
now takes the word's LITERAL PREFIX (`Str`, the first `Lit` of an interpolation,
or the items of a word list) and reads `NAME`/`NAME=` out of it; a word whose
name is computed stays invisible, because that is the `Indirect` category, not a
guess. Measured: `77_promote_poison_list` now reports
`promotion \`fixed\`: refused — a write to a readonly name must be refused at
run time`, matching `29_promote_poison`'s `readonly fixed=constant`; the emitted
program and every other refusal are unchanged.
