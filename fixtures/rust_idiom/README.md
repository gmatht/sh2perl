# Rust backend idiom fixtures

Small shell programs whose *rendered Rust* is checked in, so the shape of
the backend's output can be reviewed and diffed like ordinary code, and a
differential fuzz net that tries the same shapes at random.

    src/*.sh          the shell input
    expected/*.rs     what `rust_backend::shir_to_rust` emits for it

Re-render after a backend change, then look at the diff:

    cargo run --bin rust_fixtures            # rewrite expected/*.rs
    git diff fixtures/rust_idiom/expected

## The gate

    cargo run --bin rust_fixtures -- --check
    cargo run --bin rust_fuzz              # 60 programs, seed 1, debug + release

`--check` runs six checks per fixture, in this order:

1. **stale** — the fresh render equals the checked-in `expected/*.rs`.
2. **render mirror** — every fixture is also rendered by the REAL
   `shir_render --target rust` binary. The harness builds that sibling binary
   itself (always, so a stale one cannot disagree), writes the same A1 JSON the
   CLI ingests, feeds it in, and requires byte-for-byte equality with the text
   it measures; a difference names the fixture and the first differing line.
   This is what keeps the harness's mirror of the render path honest: a
   backend change the mirror missed would otherwise leave the gate green. The
   run prints `render mirror: 22/22 fixtures byte-identical to shir_render
   --target rust`, and an unavailable renderer is a **hard gap** (exit 2), not
   a skip.
3. **rustc** — the program compiles under `rustc --edition 2021 -D warnings`
   in BOTH a debug and a `-O` build. Debug matters: every integer operation
   that can overflow goes through a `wrapping_*` runtime helper
   (`__sh_add`/`__sh_sub`/`__sh_mul`/`__sh_shl`/`__sh_shr`/`__sh_neg`, plus the
   checked `__sh_div`/`__sh_mod`), so a debug build (overflow checks ON) wraps
   exactly like bash and like a release build instead of panicking with rc
   101. Both profiles are always compared with bash; there is deliberately no
   per-fixture opt-out (an earlier `# debug-overflow:` marker was exactly the
   hole this closes).
4. **behaviour** — each build runs in a scratch directory seeded with the same
   three files the `bash` run sees, and stdout, exit status and every file it
   creates must equal `bash <fixture>`. A fixture may additionally opt into a
   **byte-for-byte stderr diff** with a `# stderr-exact: <why>` line in its own
   source; the Rust side is then run with argv[0] set to the fixture path, so
   the program's `$0` is the string bash's `$0` is, and a diagnostic carrying
   `$0` can be compared at all. The comparison is opt-in on purpose: most
   fixtures use constructs whose stderr is not part of the contract, and a
   global diff would fail on unrelated pre-existing formats. Today exactly
   `22_vars_store` opts in — the `readonly` refusals it pins.
5. **clippy** — every built fixture is linted (`cargo clippy` in a one-file
   scratch package) in BOTH the debug and the `-O` profile with
   `-D warnings`; any finding fails the fixture. This is the half of the
   metric that catches families nobody named by hand —
   `clippy::print_with_newline`, `format_in_format_args`, `useless_vec` all
   came out of it and are fixed in the emitter now. A missing component is a
   **hard gap**, not a skip: the summary prints `HARD GAP: clippy did not
   run` and the gate exits 2. (`rustup component add clippy`.)
6. **the idiom metric** — "idiomatic" is a number, and the number is
   clippy's: every `clippy::*` diagnostic the `pedantic` group raises over the
   GENERATED program is counted BY LINT NAME and ratcheted against the
   measured `IDIOM_BASELINE` in the harness. A family that grows, or one that
   is not in the baseline at all, fails the gate and prints every offending
   `fixture:line: message`. Because the families are clippy's catalog rather
   than a list we wrote, an idiom nobody has named yet is measured by the same
   number — and the ratchet then takes it down. Of the 243 findings first
   measured, 43 were `clippy::bool_to_int_with_if` (the `if b { 1 } else { 0 }`
   status shape) and 118 `clippy::redundant_closure_for_method_calls`, neither
   of which any hand-written counter here looked at; both are now 0 in the
   emitter (`i32::from(cond)` instead of the if/else, and
   `std::sync::PoisonError::into_inner` / `ToString::to_string` /
   `char::to_lowercase` / `<[u8]>::to_vec` as paths instead of closures), which
   took the score to 82, and a final pass that moves a bare identifier into its
   `{}` placeholder (`format!("hi {}", who)` → `format!("hi {who}")`, in
   `inline_format_args`) took `uninlined_format_args` 26 → 10. The hard
   `-D warnings` gate (next section) then forced the rest out — the last
   families were `manual_let_else`, `single_match_else`, `map_unwrap_or`,
   `if_not_else`, `format_push_string`, `needless_pass_by_value`,
   `explicit_iter_loop`, `match_same_arms`, `many_single_char_names`,
   `unreadable_literal` and the two `cast` lints — so the score is now
   **5 findings in ONE family** (`clippy::too_many_lines`), which is the only
   lint the gate suppresses and the only one it may.
   `cargo run --bin rust_fixtures -- --idiom-only` runs the
   render, census, metric and mirror check without the rustc/behaviour passes.

   The gate still prints the structural census per fixture — `lines`, `let`
   bindings and store accesses (the promoted-vs-stored split), `pfx`/`pfi`
   specialized vs interpreted printf sites, `pfl` interpreter lines, `wvb`
   word lists emitted as borrowed slices of slices, `tos` `.to_string()`
   calls in the emitted file and `wrap` integer operations routed through the
   wrapping helpers — but the
   hand-written idiom families (`.clone()`, `.to_string()`, `#[allow(`,
   abort, `Command::new("bash")`, emitted `__sh_*` helpers) are GONE from it:
   they are now whatever clippy says. What was a hard gate in them stays a hard
   gate: any `#[allow(` in generated code fails the fixture, so does
   `.unwrap()`/`.expect(`/`panic!`/`unreachable!`, and so does a per-variable
   `static __SHV_…` (unpromoted variables share the ONE `__SH_VARS` store).

## The word vector type

Every word list — `__sh_print_words`, `__sh_wq`, `__sh_cat`, `__sh_split_ifs`,
`__sh_lines`, `__sh_read_fields`, `__sh_glob`, `__sh_brace`, `__sh_aindex`,
`__sh_printf`'s arguments, and the text-array store — carries `Word`, a
`std::borrow::Cow<'static, str>` alias emitted once in the prelude:

    type Word = std::borrow::Cow<'static, str>;

so a runtime word (a capture, an interpolation, an integer read) is adopted as
`Cow::Owned` from the `String` it already built, while a literal word stays
`Cow::Borrowed`. The alias is pruned from programs that use no `Word` at all.

### Ownership: one decision point

`borrow_word_vecs` in `src/rust_backend.rs` is the single documented place
that classifies every word-vector construction site, by its elements:

| class | emitted form | example |
|---|---|---|
| (a) all-literal | `&'static [&'static str]` | `__sh_print_words(&[&["done"]], true)` |
| (b) literal + runtime | `&'static [Word]`, the literals `Cow::Borrowed` | `__sh_print_words::<Word>(&[&["a".into(), x]], false)` |
| (c) all-runtime | the same `&[Word]`; the expression decides borrow vs owned | `__sh_print_words::<Word>(&[v.as_slice()], true)` |

No class builds a `Vec` for the list itself, and a literal never becomes a
`String` first: `vec!["100%\n".to_string().into()]` allocated a heap `String`
only to hand the `Cow` a copy of it, so the pass rewrites that element to
`"100%\n".into()` — and to a bare `"100%\n"` when the whole list is literal.
The read-only helpers take the borrowed form:
`__sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl)`, its no-`-e` twin, and
`__sh_pipe<W: AsRef<str>>(stages: &[&[W]], …)`. `W` is inferred as `&str` for
an all-literal list; a `Word` list carries `::<Word>` because `.into()` would
otherwise be ambiguous against every `AsRef<str>` type. A helper that only
reads words therefore never allocates a `Vec` per word list.

Two helpers genuinely own their input, and this is the place that says so:
`__sh_v_set_w(name, v: Vec<Word>)` — the store KEEPS the vector as the array
payload — and `__sh_cat(ws: &[Vec<Word>]) -> Vec<Word>`, which returns an
owned, concatenated word. A `String`-typed variable binding is a scalar, not a
word vector, and keeps its owned form.

Measured over the 22 fixtures: `.to_string()` in the emitted files **110 → 55**
(the remainder is the store's own `String` payload and helpers that return
`String`, not word lists), `vec![` word-group constructions **72 → 20** (all 20
are the two owning helpers above), and **62** call sites now pass a borrowed
slice of slices (`wvb`). Emitted lines **3456 → 3471**: a guarded echo keeps
its words in a `__shv_w`/`__shv_p` pair so the borrow outlives the call, and a
program whose only `Word` mention is a turbofish gets the alias back.

What still carries `.to_string()`, and why. The counter covers the WHOLE
emitted file, helpers included, so it is two numbers. Over the 21 fixtures
that existed before the store consolidation it is **39 → 85**, and the split
is the story: program **body 31 → 31** (unchanged), **helper 8 → 54**. The
difference is the one store helper, emitted once per program that needs it
instead of one `thread_local!` + `.with(...)` plumbing per name; no
program-body conversion was added. (`.clone()` behaves the same way: 12 → 16,
helper 9 → 16, body 3 → 0.)

Where the program-body conversions sit:

| where | why it must own |
|---|---|
| a literal bound to a `String` local (`let name = "world".to_string()`) | `analyze_var_borrowable` withheld, so the binding's home is `String` — a promoted-binding question, not a word-list one |
| a literal passed to a `String` parameter (`greet("there".to_string())`) | the parameter type comes from the function's `FnSig`, which is `String` |
| `String::from_utf8_lossy(&cap).to_string()` | the text is borrowed from a temporary capture buffer; it must be owned before the buffer drops |
| BigInt → decimal (`08_bigint`) | an out-of-`i64` value has no text form other than this |
| a numeric value entering a word list (`n.to_string().into()`) | the value is an `i64`; text is the semantic conversion bash performs at that boundary |
| a store read crossing into text (`__sh_v_s`, `__sh_v_m_*`) | the store hands out owned text, so a read never borrows the store across a write |

Inside the store helper the same conversions appear once (`int.to_string()`,
`Word`→`String`, assoc value→`String`, the shell name as a key) — that is the
54 above, and it is the price of the consolidation, paid once per program
instead of once per variable.

## Integer arithmetic: one decision point

bash arithmetic is signed 64-bit two's complement and **wraps**. A release
build of the emitted program wraps the same way, but a debug build has
overflow checks on and *panics* (rc 101, a message on stderr) — the identical
program behaves differently under the two profiles. It cannot be fixed by a
flag either: `overflow-checks` is a crate-level compiler option with no stable
per-item attribute, so the semantics have to be in the code.

`Render::num_binop` in `src/rust_backend.rs` is the single documented decision
point. Every emitted `+ - * << >> / %` and unary `-` on a shell integer
becomes a call to a wrapping runtime helper, and those helpers are the only
place that names `wrapping_add`/`wrapping_mul`/…:

| op | emitted | why not the plain operator |
|---|---|---|
| `+` `-` `*` | `__sh_add` `__sh_sub` `__sh_mul` | wraps in bash, panics in a debug build |
| `<<` `>>` | `__sh_shl` `__sh_shr` | bash masks the count to 63 bits and wraps; a plain shift panics |
| `/` `%` | `__sh_div` `__sh_mod` | keep bash's divide-by-zero *error* arm, then `wrapping_div`/`wrapping_rem` for `i64::MIN / -1` |
| unary `-` | `__sh_neg` | `-i64::MIN` wraps in bash |
| `&` `|` `^` `~`, comparisons, `&&` `||` `!` | plain | cannot overflow |

The shift helpers apply bash's mask before the conversion
(`a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0))`), so `$(( 1 << 64 ))` is
1, `$(( 1 << 65 ))` is 2, `$(( 1 << -1 ))` is `i64::MIN` and `$(( -1 >> 64 ))`
is -1 — exactly what bash prints. The `try_from` keeps the conversion total
*and* keeps clippy quiet (an `as u32` would add `cast_possible_truncation`
findings to the metric).

Measured: `wrap` **34** call sites over the 22 fixtures (`17_overflow` alone:
23), emitted lines **3471 → 3528** — every program that does arithmetic now
carries the few helpers it calls, and `prune_unused_helpers` still drops the
rest — and the idiom score is unchanged at **66**: clippy has no opinion about
a wrapping helper call. The one visible idiom shift is `let`-bound arithmetic:
`count += 1` is now `count = __sh_add(count, 1)`, because the compound-
assignment operator carries the same debug panic a plain `+` does.

## Numeric text round-trips

A value that the shell compares or does arithmetic with must stay *numeric*
in the emitted program. Two shapes were leaking it:

* **comparison operands** — `[ "$c" -gt 0 ]` rendered the operand through its
  `String` form and then appended `.trim().parse::<i64>()`:
  `c.to_string().trim().parse::<i64>() > 0` for a `let mut c: i64`. The test
  parser now resolves a numeric-comparison operand (`-eq … -ge`) to the
  number when the home is already `i64` (`TestParser::operand_numeric`), so
  `16_while_loop` / `17_overflow` are `while { let __b = c > 0; … }`.
* **text homes parsed for arithmetic** — `read_num_of_str` copies the stored
  text only to parse it, so the store's own numeric read does the parse inside
  the entry (`__sh_v_i("X")` → `__sh_v_get(name)` then `.trim().parse()`), and
  a promoted `String` local parses in place. Only capture slots, loop bindings
  and borrowable `&str` locals keep the owned read.

Census, measured from the committed `expected/*.rs` (before = this round's
starting HEAD):

| counter | before | after | note |
|---|---|---|---|
| `.to_string()` | 39 | 85 | body 31 → 31; the 54 new ones are the store helper |
| `.clone()` | 12 | 16 | body 3 → 0 |
| `trim().parse::<i64>()` | 4 | 5 | one more: the store's numeric read parses stored text (`__sh_v_i`) |
| `__sh_atoi(` | 4 | 4 | bigint/`%d` paths |
| `borrow().len() as i64` | 1 | 0 | the per-variable `RefCell` read is gone (`__sh_v_len`) |

Those text counters are history: the gate no longer counts `.to_string()` or
`.clone()` itself — the idiomatic score is the clippy metric (item 6 above).
The hand-written families that metric replaced summed, over the 22 fixtures, to
`.clone()` 19, `.to_string()` 115, `#[allow(` 0, `abort` 0,
`Command::new("bash")` 2 — four of those five numbers were zero or trivial
while 43 `if b { 1 } else { 0 }` status conversions and 118 redundant closures
sat unmeasured. The replacement measured **243** findings over the same 22
generated programs in 16 clippy families; fixing those two families in the
emitter (they are named, so they can be) left 82 in 14, and the format-argument
pass left **66 in 14**, ratcheted per family.

Per fixture, `to_string`/`clone`/`parse` (`05`, `15`, `16`, `17` are the ones
that moved): `01 1/0/0`, `02 1/0/0`, `03 1/1/0`, `04 1/0/0`, `05 0/0/1`,
`06 0/0/0`, `07 0/0/0`, `08 1/0/0`, `09 0/0/0`, `10 0/0/0`, `11 1/2/0`,
`12 1/0/0`, `13 0/0/0`, `14 2/0/0`, `15 2/1/1`, `16 0/0/0` (was `1/0/1`),
`17 0/0/0` (was `1/0/1`).

The two surviving parses, and the one surviving `len() as i64`:

* `05_array` — `sum = __sh_add(sum, x.trim().parse::<i64>())` where `x` iterates a *text*
  array (`["1", "2", "3"]`). The element is a `&str` by construction and
  bash's `$((sum + x))` accepts any numeric *text*; parsing is the semantic
  operation, not a detour through a number that already existed.
* `15_export_poison` — `__sh_v_i("COUNT")`. `export COUNT` reaches the name
  as a string, so the entry is a text payload; the store's numeric read parses
  it once instead of copying the `String` out and parsing that.
* `05_array` — `__sh_v_len("arr")` is already the numeric length (the payload
  is `Vec<Word>`); it is the fixed point of the array-length read, not a
  stringify-reparse, and no `borrow().len() as i64` survives.

## The ONE variable store

Every variable the promotion slice leaves alone lives in one place, not in one
`thread_local!` per name:

```rust
thread_local! { static __SH_VARS: RefCell<__ShStore> = ... }

struct __ShStore { vars: BTreeMap<String, __ShVar>, ro_trip: bool }
struct __ShVar   { val: __ShVal, exported: bool, readonly: bool }
struct __ShVal   { s: String, int: Option<i64>, words: Option<Vec<Word>>,
                   ints: Option<Vec<i64>>, assoc: Option<BTreeMap<String, String>> }
```

- **The key is the shell name as a string literal** (`__sh_v_s("COUNT")`), so
  the emitted text names variables the way the script does. A call site the
  conversion missed renders a bare identifier where `&str` is required, which
  is a compile error in the generated program — caught by the fixture gate,
  never a silent rebinding.
- **One accessor per storage class** keeps the call sites recognisable:
  `__sh_v_i/_s/_w/_n/_m` (read), `__sh_v_set_i/_s/_w/_n/_m` (whole value),
  `__sh_vw_i/_s/_w/_n/_m` (in-place mutation, materialize → body → write
  back), `__sh_v_len`, `__sh_v_w_at/_n_at`, the `__sh_v_m_*` assoc family.
  The value type is one struct with optional typed payloads, so `text()` reads
  every payload and no program carries a dead variant.
- **The entry, not the value, is what a scope saves**: `__sh_v_save(name)` /
  `__sh_v_restore_one(name, saved)` restore value *and* flags, which is what a
  subshell and a dynamic-scope save actually need.
- **`export` / `readonly` / `unset` are store operations.** `export` sets the
  flag (`__sh_v_export`) and every later write re-syncs `std::env`, so a child
  sees the current value, not the one the name had at export time. `readonly`
  marks the entry (`__sh_v_mark_readonly`) and `__sh_v_put` refuses a later
  write with bash's `<prog>: line N: <name>: readonly variable` + status 1;
  `unset` goes through `__sh_v_unset`, which refuses a readonly name with
  bash's `<prog>: line N: unset: <name>: cannot unset: readonly variable`. The
  refusal is remembered in `ro_trip` and consumed by the next status write, so
  `$?` is 1 exactly for the failed statement.
- **The refusal's location comes from the renderer, not from the message.**
  Bash prefixes a diagnostic with `$0` and the line of the offending
  statement, and so does the store: `__sh_prog()` is the program's own
  `std::env::args().next()` — the same expression `$0` renders to, so the
  emitted program's `$0` *is* its argv[0] — and `__sh_v_where()` formats
  `<prog>: line N:` from `__sh_v_at(N)`, which the renderer emits at the head
  of a statement that contains a checked store write — at ANY depth. N comes
  from per-statement markup in the IR: the parser records a line on the leaf
  commands it builds (a `NAME=value` assignment, a simple/builtin command), the
  lowering records each statement it produces together with the line of the
  command it came from, and `ast_to_ir_with_lines` pairs the two and re-keys
  the result onto the statements that survive the optimization/transform
  passes, as `IrProgram::stmt_line_seq` — one entry per statement of a
  pre-order walk (`ir::walk_stmt_preorder`). Both sides of that pairing are
  POST-orders of the same statements and each record carries the statement it
  describes, so a lowering arm that SYNTHESIZES statements of its own
  (subshell save/restore, a loop's init/step) cannot shift a line onto its
  neighbour — an index-keyed pairing silently did. The renderer turns the
  markup into an address-keyed map before rendering (re-staged onto the clones
  of hoisted function bodies, which are rendered out of `fn_defs`), and `stmt`
  emits `__sh_v_at(N)` before a statement that has a line, so a refusal inside
  a function body, an `if`/`for`/`while` body or a subshell's command list
  names its own line, exactly the line bash names. The top-level-only
  `stmt_lines` markup is still there as the fallback for a program whose
  per-statement markup is absent. The marker is anchored at the statement's
  head rather than spliced in afterwards, because emitting a statement can
  collapse a dead `__SH_RC` store below its start and shift every later index.
  Only programs with a `readonly` name carry any marker, and a statement that
  turns out to write nothing the store can refuse has its marker removed again
  (`05` is the fixture: `__SH_VARS` with no `__sh_v_at` at all).
  **A refused assignment unwinds its enclosing compounds, as bash does.** Bash
  answers a failed assignment with an error that abandons the enclosing
  compound command — function body, `if` body, loop body, brace group — and
  every compound around it up to the top level; the top-level list itself keeps
  running, and each abandoned compound leaves status 1. The store therefore
  carries an `unwind` flag that only `__sh_v_put`'s refused path raises (a
  refused `unset` fails just its own command, so `__sh_v_unset` never does),
  and every compound body is a labeled block (`'unwind`, `'unwind1`, … one
  label per nesting depth) with
  `if __sh_v_unwind_pending() { break 'unwindN; }` emitted BEFORE each
  statement, plus an `if … { break; }` closing a loop body. A function frame
  returns instead of breaking (`return;` for a unit function,
  `return String::new()` for a value-returning one so its value tail stays
  intact) and re-arms the status trip (`__sh_v_unwind_trip`), which makes the
  CALL's status 1; a caller also skips printing an abandoned function's echo
  value, because bash's `echo` never ran either. A subshell clears the flag —
  it is its own shell, which bash does not unwind — and `main` clears it before
  each top-level statement, because bash's top level continues. Guards and
  labels are emitted only for a program that declares a `readonly` name, so no
  other fixture's text moves.
- **The helper is sliced, and pruned.** `vars` (types, get/put/export/
  readonly/unset/save) plus `vars_i/_s/_w/_n/_m/_len` are separate helpers, so
  a program that only ever reads a scalar does not drag in the assoc-map code;
  the body's own store calls (`__sh_v_n("a")` in a sum, `__sh_v_m_keys("m")`)
  pull in their slice by name. `__SH_VARS` itself is emitted only when some
  store call exists.

Measured over the fixture set (before = `5a41d43a0`, after = this tree):
per-variable `static __SHV_…` **6 → 0**; programs carrying the store: **7**
(one `__SH_VARS` each, `05`, `13`, `14`, `15`, `18`, `21`, `22`); store call
sites naming a key **21 → 89**; emitted lines over all 22 fixtures **3546**
(`22_vars_store` alone: 779 lines, 65 store call sites; the 75 lines over the
pre-arithmetic-helpers 3471 are the wrapping helpers `17_overflow` and the
other arithmetic fixtures now call). The store helper costs
~200 lines per program that uses it — the location plumbing
(`__sh_prog`/`__sh_v_at`/`__sh_v_where`) is part of that budget — and that is
the trade: one shared, documented, flag-carrying store instead of a static plus
its `.with(...)` plumbing per name.

## Promotion: the safe slice

Most variables are a bare Rust binding, not a store entry. The
decision is a structural verdict (`compute_local_vars` in
`src/rust_backend.rs`), never a heuristic, and every rule is a refusal:

A name is promoted only when ALL hold:

1. it is *declared* (a write exists — an undeclared name reads the process
   environment, and a `let` would shadow it with `""`);
2. its first mention is a top-level write in the owning scope (that is where
   the `let` lands) and it is read at least once;
3. every mention — read or write — lives in ONE scope: `main`, or one
   function body. Two scopes means bash's dynamic scoping can connect them,
   so it stays in the store;
4. no mention is *pinned* (a capture block, a separate process, a thread);
5. it is not an array or an assoc array (their storage is a `Vec`/map);
6. it is not a shell special (`$?`, `$#`, `$@`, `$$`, …).

A promoted local whose ONLY write is a single literal binds as the borrow that
literal already is — `let plain = "alpha";` — with no `.to_string()` at the
write and no `.clone()` at any read. `literal_seed_locals` is the shape rule:
one write, the RHS a literal (not an interpolation, a capture or a read of
another variable), the literal escape-free so it really is a `&'static str`,
and the name not dynamically addressable (no nameref, no computed name). The
shared verdict (`analyze_var_borrowable`) proves the same thing plus "every read
is a borrow"; this slice is wider because a literal seed cannot dangle or be
mutated, so it is safe at the write whatever the reads look like.

The reads are what need care, and each owned context has exactly one accessor:

* `read_str_owned` — a store or any sink that needs a `String`;
* `owned_word` — a `String` parameter of user code (`f(b)` with
  `fn f(b: String)`), and the `case` discriminant temp;
* `write_str` — an owned local slot adopting a bare `&str` read;
* `drop_borrow_of_borrow` — the `&` in front of a `&str` helper argument,
  which would otherwise be a `&&str` (clippy::needless_borrow). One textual
  pass decides it from the same binding set for every helper call site.

All four consult `borrowable_vars`, the same set the binding decision writes,
so a binding and its reads cannot disagree. Anything the rule cannot prove
stays an owned `String` (`let mut greeting = "hi".to_string();`), and the
unpromotable names keep their `__sh_v_set_*`/`__sh_v_get_*` round-trip.

Whole-program vetoes (every name keeps its store) — the poison list:

| construct | why |
|---|---|
| `eval`, `.`/`source` | can read and write any name at run time |
| `declare -n` / nameref | aliases storage by RUNTIME name and can be retargeted |
| `${!name}` | indirection reads a name computed at run time |
| any `getVar`/`setVar` whose name argument is not a literal | the name is computed |

Per-name poisons (that name keeps its store, the rest of the program may
still promote): `export`, `readonly`, `declare -g`, `unset`, `read`,
`mapfile`/`readarray`, `getopts`, `set`, `trap`, `printf -v NAME`, `let`,
and any `NAME=value` word handed to those builtins.

Measured per fixture (`cargo run --bin rust_fixtures`), `let` / `store`:

| fixture | let | store | the stored names, and why |
|---|---|---|---|
| 01, 02, 04, 06, 08, 09, 10, 11, 12, 16, 17 | 2,1,1,3,1,1,1,3,2,1,3 | 0 | — |
| 03_capture, 19_printf_literal | 1,0 | 0 | — |
| 07_redirect | 0 | 0 | no variables |
| 17_overflow | 6 | 0 | `a`, `i`, `b`, `mmax`, `big`, `j` are single-scope scalars (the wrapping helpers keep them plain `i64` locals) |
| 20_printf_dynamic | 1 | 0 | — |
| 05_array | 1 | 2 | `arr` is an array (`Vec<Word>` payload) |
| 13_dynamic_scope | 0 | 3 | `value` is written in `main` and read in `show` — two scopes |
| 14_capture_pin | 1 | 4 | `n` is written inside `$( … )` (a subshell) |
| 15_export_poison | 0 | 5 | `COUNT` is exported (reachable by name from a child) |
| 18_eval_poison | 0 | 6 | `eval` can reach `n` at run time |
| 21_pipeline_interleave | 1 | 4 | the stage variables of the pipeline/pin paths, plus `PRINTF_NUM` (`printf -v` names it) |
| 22_vars_store | 0 | 65 | `GREETING` (export + unset), `LIMIT` (readonly), `n` (function + main), `w` (pipeline `read`), `TRAPPED` (`trap`), `NAMEREF_TARGET` (`declare -n`), `POSARG`, and every name after the `. /dev/null` (`source` bails the whole program) |
| 23_promote_split | 2 | 1 | `target` is written by `printf -v` (the builtin names it) and keeps its store round-trip; `plain` (literal seed) binds as `let plain = "alpha";` and `greeting` (reassigned) as `let mut greeting` — borrowed, owned and stored in one program, decided by shape |
| **TOTAL** | **30** | **91** | |

The refusals are one named list, not scattered special cases: the doc comment
on `compute_local_vars` is **the** definition of the slice and enumerates each
poison entry with the function that enforces it (dynamic scope, pinned
subshell/pipeline mentions, `eval`/`source`, the name-taking builtins
their `head_poison` table names — `export`/`readonly`/`read`/`unset`/
`printf -v`/`trap`/`getopts`/… — `declare -n`, `${!name}`, arrays, the
`is_special_var` set (`SECONDS`, `RANDOM`, `LINENO`, `PIPESTATUS`, `OPTARG`,
`OPTIND`, `IFS`, `BASH_*`), positionals, and any name the emitter cannot
attribute). `22_vars_store` exercises `trap`, `source`, `declare -n` and a
positional read, `21_pipeline_interleave` exercises `printf -v`, and 13/14/15/18
cover the dynamic-scope, capture, `export` and `eval` entries.

11_promote and 18_eval_poison are the two halves of the boundary written
down as programs: `count`, `name`, `total` and `n` in 11 become `let`
bindings (`let mut count = 0;`, `for n in [1, 2, 3]`), while 18's
`n=0; n=$((n + 1)); eval 'n=$((n + 10))'; echo "$n"` keeps `n` in the store and
prints the same `11` as bash. Loosening the slice must fail 18, not change
what it prints.

The numbers are measured, not asserted: the harness asks the renderer for
`promoted_names` (the same `compute_local_vars` call the emission makes),
counts the store calls that name a key, and **fails the fixture** if a
promoted name has no `let`/`let mut`/`for … in` binding in that text (skipped
for fixtures that carry a `TODO(unsupported)` marker, where the construct was
not lowered at all), or if a per-variable `static __SHV_…` reappears. The
same invariant is pinned from the other side by the `rust_backend` unit test
`stored_names_share_one_variables_store`: a poisoned name emits
`__sh_v_set_s("x")`/`__sh_v_s("x")` and the program declares exactly one
`static __SH_VARS` however many stored names it has, with the literal-seed
borrow still landing beside it.

Still stored, and the next widening if it ever happens: a variable whose
only write sits inside a branch (`if c; then x=1; fi; echo "$x"`) stays in
the store — a `let` there would need a hoisted default initializer, which
rustc flags as an unused assignment for the path that always writes first.

## printf: decomposing a literal format

A `printf` call site is decided at **render** time. `classify_printf_format`
(in `src/rust_backend.rs`) turns the format literal into a segment list —
literal text, `%s` slots, `%d`/`%i` slots (`PrintfPlan { segs, slots }`) —
and `literal_printf_replacement` emits a `format!` at the call site (or a
plain string constant) only when the whole call is provably equivalent to
the interpreter:

- the format is a Rust string literal the renderer already produced (so the
  site's format is known statically, not built at run time);
- its **escape conversions** happen at render time (`\n`, `\t`, `\\`,
  `\NNN` … — `printf_unescape`), `%%` becomes one literal `%`, and a literal
  `{`/`}` is doubled when the `format!` template is built — a brace is *not*
  a format specifier, and an undoubled one would emit an invalid template;
- every `%s` becomes one `{}` (bash pads, truncates and quotes nothing for
  `%s`), and every `%d`/`%i` becomes `__sh_atoi(&arg)` — the parse the
  interpreter itself runs, so the two agree by construction;
- bash's **format re-application** is modelled, not refused: a format
  shorter than the argument list is replayed once per argument group
  (`printf '<%s>' x y z` prints `<x><y><z>`), and a format longer than it
  pads the last pass (`%s` → `""`, `%d` → `0`), which is what bash prints; a
  slotless format prints its text exactly once, extra arguments ignored;
- the arguments arrive as a literal **list** (`&[…]`). A word list handed
  to the site whole — an unquoted `$words`, which reaches the renderer as
  `&__sh_cat(&[…])` — is a `Vec`, and bash expands it into several
  arguments before re-applying the format; that shape keeps the interpreter
  rather than pretending the vector is one `%s` value (`rust_fuzz` caught
  exactly this as a compile failure on a generated program);
- when **every argument is a literal** the whole call folds to one string
  constant. A `%d` literal folds only when it is a canonical decimal: bash
  parses base 0 (`010` is 8, `0x10` is 16) and truncates floats, so those
  shapes stay on the interpreter rather than freeze a guess.

Anything else FALLS BACK to `__sh_printf`, and the interpreter is then still
emitted in that program. The reasons are named in `PrintfFallback`, so a
refusal is a decision the census can count, not a silent miss:

| condition | `PrintfFallback` |
|---|---|
| the format is not a literal (a variable, an interpolation, a capture, anything computed) | `NotLiteral` |
| a conversion or flag the specializer does not model exactly: `%u`/`%o`/`%x`/`%c`/`%q`, floats, widths, precision, `*` | `Unsupported` |
| `%b` — backslash escapes come from the *argument* at run time, so they cannot be resolved at render time even for a literal format | `BackslashB` |
| an unparsable format (a lone `%` before a non-conversion) | `Unsupported` |

Arity is no longer a refusal: bash's repetition and padding are part of the
model above. When in doubt the site still falls back — a wrong specialization
is a semantic regression — so the accepted set stays narrow and the guard
conservative. The fallback interpreter is kept whole (not deleted) precisely
because these shapes still need it. `__sh_printf`'s dependencies
(`__sh_atoi`, `__sh_atou`, `__sh_atof`, `__sh_printf_b`, `__sh_q_printf`)
are pruned per program: a program that never falls back carries none of them,
and a `%d` site carries only `__sh_atoi`, which it calls directly.

### Constant mode arguments, not runtime parameters

The same render-time decomposition applies to a helper argument that is the
same constant at **every** call site in the program:

- `esc` — a program with no `echo -e` keeps no unescape arm: the third
  argument and the `__sh_echo_esc` dependency are gone (`drop_esc_arg`).
- `nl` — when every `__sh_print_words` call passes the same literal, the
  newline is baked into the helper and the parameter dropped
  (`drop_constant_nl_arg`): `19`, `03`, `14` and `22` ship
  `fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]])` with `s.push('\n');` or
  no newline at all. A program that mixes `echo` and `echo -n` (`07`) keeps
  the parameter, because there the value is genuinely per-call. The pass
  needs the helper definition (a program whose prints were all inlined has
  nothing to rewrite) and refuses as soon as one call site disagrees or
  passes something that is not a literal.

### Pinned by fixtures

- `19_printf_literal.sh` — eight literal sites (`'name=%s\n'`,
  `'%s-%s\t%s\n'`, `'100%%\n'`, literal braces, `'n=%d\n'` with a literal
  and with a run-time argument, `'<%s>'` over three arguments, `'%d/%d\n'`
  with one). The emitted file has **no** `__sh_printf`, no interpreter helper
  and no `nl` parameter; the literal calls collapse to bare string constants
  and the run-time `%d` reads `__sh_atoi(&i.to_string())`. It prints exactly
  what bash prints, in a debug build and in `-O`.
- `20_printf_dynamic.sh` — the format is assembled at run time
  (`fmt="$piece/$piece\n"`); the site must keep **and call** the
  interpreter, so an over-eager specialization fails the gate instead of
  silently changing output.
- `07_redirect.sh` — a literal site inside a redirect, folded to the string
  constant `"a b\n"`; because this program prints with and without a
  newline, `nl` stays a real parameter there.

### Measured

The census prints, per fixture and in total, `pfx` (sites specialized),
`pfi` (call sites left on `__sh_printf`), `pfl` (lines of interpreter body in
the emitted file). From `cargo run --bin rust_fixtures`:

| fixture | lines | pfx | pfi | pfl |
|---|---|---|---|---|
| 07_redirect | 44 | 1 | 0 | 0 |
| 19_printf_literal | 62 | 8 | 0 | 0 |
| 20_printf_dynamic | 243 | 0 | 1 | 110 |
| 21_pipeline_interleave | 523 | 8 | 0 | 0 |
| the other 18 fixtures | — | 0 | 0 | 0 |
| **TOTAL (22 fixtures)** | **3359** | **17** | **1** | **110** |

Before/after over the same fixture sources (the previous renderer binary vs
this one):

| fixture | lines | bytes | `__sh_printf(` |
|---|---|---|---|
| 19_printf_literal | 257 → 61 (−196) | 11,337 → 2,482 (−8,855) | 5 → 0 |
| 21_pipeline_interleave | 725 → 522 (−203) | 33,750 → 24,782 (−8,968) | 5 → 0 |
| 20_printf_dynamic | 243 → 242 (−1) | 10,515 → 10,470 (−45) | 2 → 2 |
| 07_redirect | 45 → 43 (−2) | 2,013 → 1,938 (−75) | 0 → 0 |
| 03_capture, 14_capture_pin | 154, 273 (unchanged) | −26, −32 | 0 → 0 |
| 22_vars_store | 778 (unchanged) | 34,808 → 34,590 (−218) | 0 → 0 |
| **all 22** | **3,739 → 3,337 (−402)** | — | — |

Census totals moved with it: `tos` (`.to_string()` calls) 85 → 83, `wvb`
(borrowed word vectors) 62 → 66, and the clippy idiom count 5 → 4 (the
`IDIOM_BASELINE` was lowered to 4 in the same change, so the ratchet holds
the new number). The word-ownership change below took `tos` on to **55**
(83 → 55) with `TOS_MAX` lowered to 55 in the same commit.

The cost of keeping the interpreter is visible in the same table: `20` is 181
lines longer than `19`, and 110 of those lines are the interpreter body.

`rust_fuzz` renders literal formats of every class above (`%%`, a literal
brace, `%d` with a numeric argument, and a format assembled at run time), so
the classification is exercised on scripts nobody hand-wrote.

The net lints as well as runs: every generated program goes through
`clippy-driver` at the SAME strictness as this gate (`-W clippy::pedantic
-A <UNAVOIDABLE_PEDANTIC> -D warnings`, debug and `-O`) and a finding is a
`CLIPPY-FAIL` counted in `clippy_fail`, so the net and the fixture gate agree
on what "idiomatic" means. It paid for itself immediately: the ten families in
the table above that only appear on scripts nobody wrote
(`nonminimal_bool`, `blocks_in_conditions`, `cmp_owned`, `useless_format`,
the literal-slot family, `needless_bool`/`needless_else`,
`items_after_statements`, `unnecessary_to_owned`, `unnecessary_flatten`) were
found there, not in the fixtures.

## Naming, lints and aborts

The emitted program is meant to read as if a person wrote it: no
`#[allow(...)]` blanket and no `.unwrap()`. Census over the committed
`expected/*.rs` (before = the previous commit, after = the render in this
tree):

| counter | before | after |
|---|---|---|
| `#[allow(` — total | 9 | **0** |
| ├ `non_upper_case_globals` | 8 | 0 |
| └ `dead_code` | 1 | 0 |
| `.unwrap()` | 2 | **0** |
| `.expect(` | 0 | 0 |
| `panic!(` / `unreachable!(` | 0 | 0 |
| emitted lines | 553 | 547 |

The rules behind the zeros:

- **Unpromoted names are store keys, not statics.** `__sh_v_s("COUNT")` is a
  string literal, so there is no `static` whose identifier could need a
  `non_upper_case_globals` allow, and no per-name declaration at all. A
  promoted local keeps one deterministic identifier for the whole program
  (one name → one identifier, which the leak guard, `drop_single_use_clones`
  and `-Oz` golf rely on), and `ident_base` chooses that identifier so that no
  lint can apply to it: a spelling that is already snake_case keeps it
  exactly (`plain`, `count`), while one Rust would flag maps to `sh_` plus its
  lowercased sanitizer form — `COUNT` → `sh_count`, `MIXED_str` →
  `sh_mixed_str`, `ITEM` → `sh_item` in a `for` binding — and a Rust keyword
  takes the existing `_` suffix (`fn` → `fn_`). The de-dup loop keeps the map
  collision-free, so `count` and `COUNT` coexist as `count` and `sh_count`.
  Because the identifier is right, the three `#[allow(non_snake_case)]`
  emission sites (promoted scalar binding, owned binding, loop binding) are
  deleted rather than left as dead code — as is the stray
  `#[allow(non_upper_case_globals)]` that used to sit in front of `fn main()`
  (where the lint cannot even apply), gone with the `attrs_ok` flag.
- **A lone string literal is its own format string.** `__sh_print_words`
  folded to a print call on a constant word emits `println!("done")`, not
  `println!("{}", "done")` (`clippy::print_literal`); a trailing `\n` in the
  literal becomes `print!` (`print_with_newline`), and a literal containing
  `{`/`}` keeps the `{}` placeholder form because it would need doubling.
- **The ERE helper's `enum N` is fully live**, so its `#[allow(dead_code)]`
  was stale and is removed (proved by compiling the file with it stripped).
- **No panic path.** `let Some((head, rest)) = v.split_first() else { … }`
  replaces `v.split_first().unwrap()` (infallible by construction: the
  compiler sees the empty case), and a redirect target that cannot be opened
  falls back with `.or_else(|_| File::open("/dev/null")).ok()` instead of
  `unwrap_or_else(|_| File::open("/dev/null").unwrap())`. `.ok()` cannot
  panic: if even `/dev/null` cannot be opened the sink is simply left unset,
  and the sink-detection passes key on the *set* prefix
  (`__SH_OUTFILE_TL.with(|v| *v.borrow_mut() = `), not on the old `Some(`
  spelling, so nothing inlines a live sink away.

Remaining `#[allow]` shapes the emitter can still produce, recorded at the
emission site in `src/rust_backend.rs` and absent from all 22 fixtures (the
gate asserts zero):

| lint | when | why the emission cannot avoid it |
|---|---|---|
| `non_snake_case` | a *promoted local* whose shell name has an uppercase letter (`let COUNT = …`) | the local keeps the shell spelling so one name maps to one storage class for the whole program (the leak guard and the golf renamer both rely on that); renaming it would need a second name map |

There used to be a second row here — `unused_assignments` for a promoted
local whose first write is control-flow dependent. It is gone: the emission no
longer allows anything, the dead store is dropped instead (below).

## Dead stores: one decision point, no allow

A promoted variable is a plain `let`, so rustc's lints now judge the emitted
program: a store whose value is never read is `unused_assignments`, a binding
nobody reads is `unused_variables`, a `mut` that never mutates is
`unused_mut`. bash prints none of that — assigning a scalar has no observable
effect — so the faithful translation DROPS the store rather than silencing the
lint:

```sh
a=1; a=$((a << 63)); echo "$b"   # the whole `a` pair renders NOTHING
a=1; a=2; echo "$a"              # `let a = 2;` (dead init merged, no `mut`)
```

ONE function owns the rule, `drop_dead_local_stores` in `src/rust_backend.rs`
(it replaces the old `local_dead_init` analysis and the
`#[allow(unused_assignments)]` it emitted). Four rules, applied to a fixpoint
over the program text, for promoted names only:

1. `name = rhs;` with no mention of `name` later in its function, not inside a
   `while`/`for`/`loop` body, and a side-effect-free right-hand side → drop the
   line; if the right-hand side is not provably pure it becomes `let _ = rhs;`
   so no work is lost.
2. `let … x = INIT;` followed immediately by `x = V;` at the same indent (V
   never mentioning x) → one declaration holding `V`: nothing could read INIT.
3. a declaration whose name is mentioned nowhere else loses the binding (or
   becomes `let _ = INIT;` when the initializer can have an effect).
4. `mut` is stripped when no store to the name remains.

Aggregate bindings (`let mut a = [1, 2, 3];`, `vec![…]`) are left alone
entirely: bash mutates an array through indexed stores (`a[0]=x`), which this
text pass does not model, and stripping their `mut` would break the program
(E0596) as well as the const-length index folding that keys on the `mut`.

Purity is a whitelist (`PURE`: the emitted helpers, the inline-able methods and
macro names). An unknown call keeps the store as `let _ = …;` — the pass never
drops something it cannot prove is effect-free. Promotion is per function, so a
helper body that reuses a short name (`let mut c = std::process::Command::new(…)`)
is never touched: each rule is gated on the line sitting inside the function
that owns the name. A dropped store can orphan the helper (or the store static)
it was the only caller of, so the unused-helper/static prunes run again
afterwards — and a helper defined on ONE line now drops as its own line (the
old scan ran to the next bare `}`, swallowing the following function).

The differential fuzz net keeps the shape adversarial: every overflow arm also
emits `mmax2=1; mmax2=$((mmax2 << 63))` that nothing reads, and one arm emits
nothing but that shape. `rust_fuzz` compiles those programs with
`-D warnings` in debug and `-O`, so a non-zero rustc exit is a failure — the
reverse of avoiding the shape.

## clippy `-D warnings` is a gate, not a metric

Two clippy runs with two different jobs:

| run | flags | job |
|---|---|---|
| the metric | `-W clippy::pedantic` | counts every pedantic finding by lint name and ratchets it (`IDIOM_BASELINE`) |
| the gate | `-W clippy::pedantic -A <UNAVOIDABLE_PEDANTIC> -D warnings` | **fails the fixture** on any finding outside that list, in debug *and* `-O`; `rust_fuzz` runs the same check over every generated program in both profiles |

The exclusion list is ONE constant, `rust_backend::UNAVOIDABLE_PEDANTIC`, with
TWO entries. `clippy::too_many_lines` — an emitted `fn` is exactly as long as the
script it came from (`22_vars_store`'s `main` is 332 lines, the native ERE
matcher 142, `__sh_printf` 109), and shortening it means chunking a
straight-line body into synthetic sub-functions, which cannot preserve `let`
scoping, `break`/`return` targets, `'unwind` blocks or redirect guards. Nothing
else is suppressed anywhere, no `#[allow(` is emitted, and the metric keeps
counting that lint, so the number is not narrowed either.

The second entry is `clippy::many_single_char_names` (>4 one-character bindings
in a scope), and it is the same kind of decision: the bindings ARE the script's
variables. A promoted `a` renders `let a`; a script with five one-character
variables puts five single-character bindings in `main` because the user wrote
them, and no rendering of `$a` can avoid the name `a`. Renaming them (`a` →
`v_a`) is possible but costs the rule these fixtures are built on — emitted
names are the script's names — and would touch every store key, golden and the
census's promoted-name proof. The metric still counts the lint, so the family
stays a number in the census even though it is not a build failure.

What each family the gate caught was fixed by, in the emitter:

| finding | emitted fix |
|---|---|
| `unreadable_literal` | `group_digits`: a long literal is emitted `2_000_000_000` / `9_223_372_036_854_775_807i64` |
| `manual_let_else`, `single_match_else` | `let Ok(mut ch) = process.spawn() else { … };` instead of `let mut ch = match …` |
| `map_unwrap_or` | `ch.wait().map_or(1, \|s\| s.code().unwrap_or(1))` |
| `if_not_else` | the loop status store is `if ran { last } else { 0 }`; a non-empty test is the named predicate `__sh_nonempty` |
| `format_push_string` | `let _ = write!(body, "\\x{:02x}", c)` with a function-local `use std::fmt::Write as _;` |
| `needless_pass_by_value` | `fn __sh_v_set_s(name: &str, v: impl Into<String>)` — the value is consumed |
| `explicit_iter_loop` | `for ch in &mut children` |
| `match_same_arms` | `Ok(0) \| Err(_) => break,` |
| `many_single_char_names` | helper bindings are named (`text`, `idx`, `kont`, `chars`, `out`), not `s`/`i`/`k`/`c` |
| `cast_sign_loss`, `cast_possible_wrap` | `i64::try_from(len).unwrap_or(i64::MAX)` / `usize::try_from(p).unwrap_or(0)` instead of `as` |
| `uninlined_format_args` | `format!("{fv:.p2$}")`, `format!("{piece}{}", …)`, plus the scanner fix below |
| `nonminimal_bool` | a loop guard is emitted `if i >= items.len() { break; }`, not `if !(i < items.len())` |
| `blocks_in_conditions` | `if cmd; then` — a command lowered to statements — is hoisted: `let __sh_ok = { … }; if __sh_ok {` (`cond_hoisted`) |
| `useless_format` | `format!("{}", x)` → `(x).to_string()` (`unformat_single_slot`, one textual pass over every word producer) |
| literal with an empty format string | a constant word is TEXT: `println!("end {}", "0")` → `println!("end 0")` (`fold_literal_format_args`) |
| `cmp_owned` | `x == "lit".to_string()` → `x == "lit"` (a `String` compares against `&str` in place) |
| `needless_bool`, `needless_else` | `if c { x } else { false }` → `c && x`; a `case` with a catch-all arm no longer emits a dead `else { }` |
| `items_after_statements` | the nested `fn m` of the glob matcher is emitted BEFORE the `let`s, not after them |
| `unnecessary_to_owned` | `File::open("f".to_string())` → `File::open("f")` |
| `unnecessary_flatten` | `lines(..).flatten()` → `…map_while(Result::ok)` |

The last one is the kind of defect the gate exists to find: `inline_format_args`
met a CHAR literal (`'"'`) in an emitted escape helper, treated it as the start
of a string, and silently stopped inlining anywhere after that line — 21's
pipeline stage format and 22's loop-status formats had been left uninlined for
that reason, not by choice. The scanner now skips char literals.

## Gate thresholds: pinned, direction, measured

The census mixes two directions, and each threshold below states which one it
runs in — reading a tighter measurement as a loosened floor is exactly the
mistake this table exists to prevent. `wvb` and `tos` are now **enforced**
(`rust_fixtures`' `WBV_MIN`/`TOS_MAX`), not printed columns.

| threshold | pinned | direction | measured | verdict |
|---|---|---|---|---|
| `wvb` word lists emitted as `&[&[…]]` | `>= 62` | **MINIMUM** — a shape that should exist, so higher is better | **66** | satisfied (4 over the floor) |
| `tos` `.to_string()` calls in emitted text | `<= 58` (was `<= 92`, ratcheted down) | **MAXIMUM** — a badness count (an owned `String` the code around it did not need), so lower is better. A TOTAL over the fixture set: the 22 pre-existing fixtures measure **52** (was 55 before the literal-seed borrow); `23_promote_split` adds 6 for the split it proves | **58** | satisfied (at the bound) |
| idiom findings, `clippy::pedantic` | `<= 4` (was `<= 5`, was `<= 66`) | **MAXIMUM** — badness; `IDIOM_BASELINE` may only fall | **4** (`too_many_lines` only) | satisfied |
| `#[allow(…)]` in emitted text | `0` | maximum | `0` over all 23 goldens (no emitter left: `ident_base` maps a non-snake spelling to `sh_<lower>`, so there is nothing to silence) | satisfied |
| `.unwrap()`/`.expect(`/`panic!`/`unreachable!` in emitted text | `0` | maximum | `0` | satisfied |
| per-variable store statics (`static __SHV_…`) | `0` | maximum | `0` | satisfied |
| render mirror vs `shir_render --target rust` | `22/22` | equality | `22/22` | satisfied |
| fixtures matching `bash` | `22` × debug **and** release | equality | 22 + 22 | satisfied |
| rustc and clippy `-D warnings`, both profiles | `0` findings | maximum | `0` | satisfied |
| fuzz `diverged`/`render_fail`/`rustc_fail`/`clippy_fail` | `0` each | maximum | `0` each, seeds 1 (60 cases) and 7 (100 cases), `dead_case` 7 and 17 | satisfied |
| NEEDS-CRATE fixtures | `1` (`08_bigint`, `num_bigint`) | equality | `1` | satisfied |

The `tos` figure is the one to read twice: it counts badness, so it has an
UPPER bound, and the series 92 → 85 → 83 → 55 is a tightening at every step.
The bound is not a floor that stays put: `TOS_MAX` follows the measurement down
in the same commit, so a later regression has to fit under the number actually
achieved rather than under the original allowance. The 55 that remain are
owned on purpose — a `String` local slot, a callee whose parameter is `String`,
a helper that returns `String`, and a `Vec<String>` element. Nothing is left
that converts a *borrow* into an owned `String` for a sink that takes one.

### What decides ownership

The value parameter of the text store is `impl Into<String>`
(`fn __sh_v_set_s(name: &str, v: impl Into<String>)`), so the sink performs the
conversion once and the call site owes it nothing. The renderer therefore
classifies the value expression by SHAPE, never by fixture:

| value expression | emitted | why |
|---|---|---|
| a string literal (`X=hello`) | `__sh_v_set_s("X", "hello")` | `&'static str` already satisfies `Into<String>` |
| a `&str` loop binding (`i=$w`) | `__sh_v_set_s("i", __sh_w5)` | the binding is a borrow; the sink owns once |
| a `Word`/`Cow` (`read x`) | `__sh_v_set_s("w", __f.first().cloned().unwrap_or_default())` | `Cow` satisfies `Into<String>` |
| a literal that a later pass materialized (`printf -v X '%d' 42`) | `__sh_v_set_s("X", "42")` | `drop_lit_to_string_in_text_store` re-applies the sink rule after specialization |
| a capture / interpolation / arithmetic | `…format!(…)…`, `{ let __v = (…).to_string(); … }` | the value is computed, so it is owned |
| a promoted LOCAL whose only write is a literal | `let plain = "alpha";` | a literal seed cannot dangle or be mutated, so the binding is the borrow the literal already is; reads materialize only where ownership is genuinely required |
| a promoted LOCAL that is reassigned or seeded from a computed value | `let mut greeting = "hi".to_string();` | the slot is written twice, or built at runtime, so it owns its value |

The same rule governs word vectors: a list whose every element is a literal is
a borrowed slice of slices (`&[&["done"]]`, `W = &str`), a list carrying an
expansion stays `Word` (`&[&["wc".into(), format!(…)]]`), and a word list handed
to the site whole (`&__sh_cat(&[…])` from an unquoted `$words`) keeps the
interpreter, because it is a `Vec` rather than one `%s` value.

### What moved, in which direction (audit)

| commit | threshold change | direction |
|---|---|---|
| `eefa78035` | `uninlined_format_args` baseline `26 → 10` | down (ratchet) |
| `c3a75d77d` | 13 families reached `0` and left `IDIOM_BASELINE`; `too_many_lines` stays `5` | down; nothing raised |
| `c3a75d77d` | the metric invocation is still plain `-W clippy::pedantic` (no `-A`) — `UNAVOIDABLE_PEDANTIC` is passed only to the *gate* run | measurement not narrowed |
| `c3a75d77d` | allow surface: `UNAVOIDABLE_PEDANTIC` gained `clippy::many_single_char_names` (with `clippy::too_many_lines`) | widened, ONCE, documented in code + this README + `docs/backend-rust-core-needs.md` |
| this commit | `wvb`/`tos` became enforced constants at the pinned values | both pinned bounds are now machine-checked |
| word-ownership commit | `tos` `92 → 55`, `IDIOM_BASELINE` unchanged at `4` | down (ratchet): the store's `impl Into<String>` sink stops receiving `Strings` it converts again |
| literal-seed borrow | `tos` **62 → 58** (`52` on the 22 pre-existing fixtures, from 55); idiom `4`, `wvb` `66` unchanged; per fixture: `01`, `02`, `11`, `23` each −1, none up | tighter everywhere it moved, no fixture loosened |

## What each fixture pins

| fixture | shape |
|---|---|
| `01_assign` | plain scalar assignment, arithmetic |
| `02_regex` | `=~` lowered to the native ERE matcher |
| `03_capture` | `$( … )` capture block whose `ls -1 \| wc -l` is wired by the emitted program (`__sh_pipe`), no `bash -c`; every pipeline stage is an all-literal borrowed argv (`&["ls", "-1"]`), so the stage list is `&[&[…]]` with no `Vec` and no `String` |
| `04_function` | user function with a parameter |
| `05_array` | array in the ONE store (`Vec<Word>` payload; arrays are not promoted) |
| `06_arith_i64` | integer arithmetic, pow helper |
| `07_redirect` | redirect + a literal-`printf` site folded to the string constant `"a b\n"`: the emitted file calls no part of the 110-line `__sh_printf` interpreter, and keeps `nl` only because the program prints both ways |
| `08_bigint` | `num_bigint` lowering for out-of-`i64` constants |
| `09_regex_group`, `10_regex_alt` | best-effort `[[ =~ ]]` (see below) |
| `11_promote` | promoted scalars: `let mut count = 0; count = __sh_add(count, 1);` (the compound operator would panic on overflow in a debug build) |
| `12_local_fn` | function-local promotion: `let who = p0;` |
| `13_dynamic_scope` | **must stay in the store**: a function reads a `main` variable (bash dynamic scoping) |
| `14_capture_pin` | **must stay in the store**: a variable written inside `$( … )` is pinned by the closure/process boundary |
| `15_export_poison` | **must stay in the store**: `export COUNT=…` reaches the name by word, so a `let` would drop the export |
| `16_while_loop` | a `while [ … ]` condition whose status write keeps a block expression |
| `17_overflow` | **pins bash's 64-bit wrap**: add/multiply past the boundary, shifts masked to 63 bits, and a run-time-built `i64::MIN` negated, doubled, decremented, divided and moduloed by -1 — all through the wrapping helpers, so debug and `-O` both match bash (this was the `# debug-overflow:` divergence; it is a passing fixture now) |
| `18_eval_poison` | **must stay in the store**: `eval` reaches `n` by text, so no promotion |
| `19_printf_literal` | **pins the specialized path**: eight literal formats (`%s`, `%d`/`%i`, `%%`, literal braces, format repetition, last-pass padding) fold to string constants or `format!`; zero `__sh_printf` in the file and no `nl` parameter |
| `20_printf_dynamic` | **pins the fallback**: a format assembled at run time must keep *and call* the 110-line interpreter |
| `22_vars_store` | **pins the ONE store**: `export GREETING=…` then a later write, with the child (`bash -c`) seeing the new value; `readonly LIMIT=3` then `LIMIT=9` (refused with bash's `<prog>: line 15: LIMIT: readonly variable`, `$?`=1, value kept) and `unset LIMIT` (refused with `<prog>: line 17: unset: LIMIT: cannot unset: readonly variable`, `$?`=1) — this is the `# stderr-exact:` fixture, so stderr is diffed byte for byte too; `unset GREETING`; `n` written in `grow` and in main (dynamic scope) plus subshell isolation `( n=11; … )`; and the stored `n` read inside a pipeline `while` stage. Its second half pins the refusal *locations*: the same refused `LIMIT=…` inside a function body, an `if`, a `for`, a `while` and a subshell, and a refused `unset` inside each of those, each printing the OFFENDING statement's line and `$?`=1 after the compound — one refusal per body because bash aborts a body at a failed assignment |
| `21_pipeline_interleave` | **pins the process/IO path**: pipelines spawned by the emitted program (`cat … \| tr … \| wc -l`, `printf … \| sort \| head`, a chain into `$()` and into a word), shell output interleaved with a child's inherited fd 1, and the one named `bash -c` fallback (a stage carrying a redirection) |

Fixtures 13–15 are the negative half of the promotion work and are as
important as 11–12: promotion is only sound where no construct can reach the
name from another scope or from another process.

## Promotion rules (what may become a `let`)

A scalar stays in the ONE store unless ALL of:

* every mention sits in ONE scope (`main`, or one user function);
* its first mention is a top-level write in that scope (that is where the
  `let` lands) and it is read at least once;
* no mention is a **pin** — a closure body (`Capture`/`Lambda`/`Arrow`), a
  separate-process construct (`( )`, `&`, a pipeline) or opaque asm;
* no construct can reach the name dynamically — `eval`/`source` (which bail
  the whole analysis), `export`/`readonly`/`unset`/`read`/`mapfile`/
  `getopts`/`set`/`trap`/`printf -v`, `declare -n`/`-g`, arrays/assoc, and
  shell specials (`$?`, `$!`, `$#`, …).

The shared `risky` bit in `list_profile::scopes` is deliberately NOT
consulted: it models a renderer that lowers an argument through a file-scope
helper which *captures* the value. This renderer splices the read inline
(`read_str` hands back the binding's name), so `s="x"; if [[ "$s" == *x* ]]`
is a plain `let`. `Use::pin` is the part that does apply here.

## Known-best-effort fixtures

`09_regex_group.sh` and `10_regex_alt.sh` use `[[ "$x" =~ ^v([0-9]+)... ]]` —
a parenthesized group in a `[[ ]]` test, which the front end does not lower
yet, so they render a `// TODO(unsupported)` marker. They are kept because
they pin two things: the native ERE matcher is *not* reached for them (they
must therefore still compile), and the dead `let` left behind by the
unsupported construct is removed rather than warned about.

## The differential fuzz net

    cargo run --bin rust_fuzz                       # 60 programs, seed 1, both profiles
    cargo run --bin rust_fuzz -- --cases 300 --seed 7
    cargo run --bin rust_fuzz -- --script case.sh   # replay one program
    cargo run --bin rust_fuzz -- --cases 20 --keep  # keep every scratch dir

Each generated program is run twice on the same bytes — under `bash` and under
the freshly rendered + compiled Rust — and **stdout, stderr and the exit
status** must all match. Every program is built in BOTH profiles (plain
`rustc`, which keeps overflow checks on, and `rustc -O`), so a
resolved-to-plain-operator arithmetic path that wraps in bash but panics in a
debug build is a divergence, not a crash to ignore: a generated-code panic
writes to stderr and exits 101, which the diff catches like any other
divergence. The net exists because most of the idiom work is done by TEXT
passes (`compound_assign`, `drop_single_use_clones`, the `__sh_cat`
flattening, `specialize_literal_printf`, `drop_esc_arg`, the helper pruner)
and several of them decide a rewrite by classifying or counting identifiers in
a string: a pass like that can only be trusted if it is shown not to change
meaning on shapes nobody hand-wrote.

The generator is a seeded LCG and the seed is a first-class input, so any
failure is one command away from reproducing: the failing case stays in its
scratch directory and the run prints
`--script <dir>/case.sh --seed <seed>`. One summary line reports seed,
profiles, programs and divergences, so a regression — or a quiet collapse in
coverage — is visible at a glance:

    rust_fuzz: seed=1 profile=debug+release programs=60 matched=60 diverged=0 render_fail=0 rustc_fail=0 readonly_case=14

The grammar reaches the seams the recent passes work on: quoted vs unquoted
expansion of a value with a space, multi-word `echo`/`printf` argument lists,
command substitution — nested, word-split in a `for` list, and **glued to
literal text inside one word** (`x=$(cmd)z`, `x=z$(cmd)`,
`x=$(cmd)-$(cmd)`, quoted and unquoted) — `$var` in
arithmetic and in `[ ]` comparisons, positional parameters and loop variables,
`case`, `$?`, `false || …`, redirects (`>` and `>>`) read back through a
capture, **pipelines** — an all-external multi-stage chain, a
`builtin | external…` chain, a chain feeding `$()` and one feeding a word, and
a stage carrying a redirection (the named `bash -c` fallback) — **shell output
interleaved with a child's inherited fd 1** (`printf 'pre-'` with no newline,
then an external command, then more shell output), single-use string
variables, repeated literals, **the variable store** (an exported name
re-synced into a `bash -c` child after a later write, `unset` taking the entry
back out, a name written in a function body and in main so dynamic scoping
keeps it out of a `let`, and **a refused write** — `readonly R="$b"`, then
`R="$b-x"` at top level and again inside a function body, an `if` body, a
`for` body, a `while` body, a brace group and a subshell, plus `unset R` (also
inside a body) — **every refusal followed by a statement and by a `$?` read**,
so a body that bash abandons must print neither and must leave status 1, and
all of it compared on bash's `<prog>: line N:` stderr line too) — and
`printf` sites of every class the specializer classifies: literal formats with
0/1/N `%s` slots, `%%`, escapes, `\c`, literal braces, `%d`, `%c`, both arity
mismatches, a slotless format that still passes an argument, and a format
assembled at run time (the interpreter fallback).

A refused store write is only comparable if `$0` matches: bash was handed the
script path as `$0`, and a compiled program's `$0` is its argv[0], so the net
runs the Rust binary with argv[0] set to the same path. That is what lets the
readonly case be compared on **stderr as well** — which the net does for every
case, not only that one: each side is compared as the `(stdout, stderr, exit
status)` triple.

Documented seeds: **1** (the default, and what a gate run uses) plus 7,
424242 and 20261126 for a wider sweep — all four ran clean (60 programs at
seed 1, 100 at each of the others). After the store consolidation a
150-program `--keep` sweep at seed 1 also ran clean in both profiles, and the
grammar provably reached the new shapes: 18 programs contained the exported
store name, 26 the dynamic-scope case, and 108 emitted programs carried
`__SH_VARS`. With the refused-write case back in the grammar, the seed-1 run
puts it in **14 of 60** programs (every one of them compared on stderr) and
still reports `matched=60 diverged=0`; the summary carries that count
(`readonly_case=14`) so a collapse in its coverage is as visible as a
divergence.

Re-measured from a fresh clone of the commit — nothing carried over from the
session that wrote it — across neighbouring seeds **0, 1, 2, 3 and 7**, 60
programs each in both profiles: `diverged=0` everywhere, with the
refused-write case present at every seed (`readonly_case` 6, 14, 12, 6, 8).

Divergences this net found, each fixed at its cause:

- **the readonly case could define its function twice in one program** (fixed
  in `src/bin/rust_fuzz.rs`). The case can be drawn more than once, and bash
  lets a script redefine a function while the renderer emits one `fn` per name,
  so seeds 0 and 3 each produced a program with `fn rn` twice that rustc
  rejected (`E0428: the name 'rn' is defined multiple times`) — the net could
  not compare those programs at all. The definition is now guarded the way the
  other function cases already are, and the call stays unconditional.
- **an unwound function still printed its empty value and cleared `$?`**
  (fixed in `src/rust_backend.rs`). A refused write with statements after it
  inside a function body made the frame return `String::new()`, which the
  caller printed as `""` — a blank line bash does not print, because its `echo`
  never ran — and then stored the status of that empty string (`rc=0` where
  bash has 1). The abort now re-arms the status trip so the CALL's status is 1,
  and a print whose words call a user function evaluates them into a local and
  skips the print while the unwind flag is set.
- **`readonly R="$b"` was silently DROPPED** (fixed in `src/rust_backend.rs`).
  A declaration whose `NAME=value` arrives as one interpolated word
  (`Interpolate([Lit("R="), <value>])`) — any non-literal value, quoted or not
  — matched neither the `Str("NAME=")` + value-word path nor the bare-name
  path in `decl_words`, so the emitted program had no write AND no readonly
  attribute: a later write was not refused, and the value was missing. The
  declaration now takes an `Interpolate` branch that rebuilds the value
  expression and applies the export/readonly attribute like the literal form.
- **the statement→line markup drifted whenever a pass deleted a statement**
  (fixed in `ast_to_ir_with_lines`). `stmt_lines` is keyed by statement index
  and was filled before `optimize_stmts` (dead-assignment elimination) and the
  transform passes ran, so one dropped statement shifted every later key by
  one — the refusal diagnostic then printed the *previous* statement's line.
  The keys are now re-derived after the passes by matching surviving
  statements against the lowered list (a pass-rewritten statement has no
  pre-image and simply carries no line).
- three `Cow`/`String` type mismatches left by the `Word = Cow` change — a
  `for` item read out of a `Vec<Word>`, a `read` target, and a folded constant
  echo word (`vec!["0".to_string()]` where a `Word` was required). No fixture
  had any of the shapes; all three were `-D warnings` build failures in the
  generated program.
- `drop_esc_arg` skipped a nested `__sh_print_words(…)` call *inside* another
  call's word list, leaving a 3-argument call against the 2-argument helper
  (E0061). The pass now rewrites the arguments recursively and never abandons
  the scan on a shape it cannot delimit.
- a semantic bug in the `printf` interpreter: bash keeps `\c` in a **format**
  literally — it only truncates in a `%b` **argument** — while the render-time
  unescape and the interpreter both stopped the output. Both now match bash.
- a capture glued to literal text lost the literal (`x=$(cmd)z` rendered as
  `x=hi`). The word parser's continuation path (`append_plain_text` /
  `merge_expansion_into_word` in `src/parser/words.rs`) could only extend a
  `Literal`, a `Variable` or an existing interpolation, so a fragment after a
  bare `CommandSubstitution` was consumed and then discarded (`_ => false`
  after `lexer.next()`). Both helpers now turn ANY single-expansion word into
  interpolation parts through `expansion_into_parts`, so the word keeps every
  part — unquoted or quoted, with a prefix, a suffix or several fragments.
- the dead-status-store collapse in `emit` deleted the **previous line** when
  it stored `__SH_RC`, assuming the payload had no effect. Native pipelines
  made that visible: `__SH_RC.store(__sh_pipe(…))` carries the whole pipeline
  in its argument, so collapsing it silently dropped the command (bash printed
  `1`, the emitted program printed nothing). The collapse now requires a
  call-free payload (`rc_store_payload_pure`); a store of a helper call is
  kept.
- **the statement→line markup stopped at top level** (this pass). A refusal in
  a function/`if`/`for`/`while`/subshell body printed the enclosing statement's
  line (or none), where bash names the offending nested statement. Fixed end to
  end: the parser records a line on the leaf command it builds, the lowering
  records `(statement, line)` per statement it produces, `ast_to_ir_with_lines`
  matches the two as post-orders and re-keys onto the passed-over tree, and the
  renderer anchors `__sh_v_at(N)` at any depth. A first attempt keyed the
  records by index and refused the whole markup whenever a lowering arm
  synthesized a statement (a subshell's save/restore) — the fuzz case showed
  the fixture silently losing every nested line, which is why the record
  carries the statement itself.
- **a `$?` after a refused write inside a function body was 0, not 1** (fixed
  in `src/rust_backend.rs`). The post-pass that makes a statement's status ask
  the store about a refusal (`__sh_v_rc_trip`) only rewrote main's body and
  every function body kept a plain `__SH_RC.store(0, …)`, so the function
  returned 0 and `$?` after the call was 0 where bash reports 1.
- **`for w in "$b"` did not compile** (`E0282`, fixed in `src/rust_backend.rs`).
  A one-element word list rendered as `vec![__sh_v_s(…).into()]`, whose
  `.into()` had no target type; the item list now states `Vec<Word>`.
- **a `for` over a one-element list was lint-rejected** (`clippy::
  single_element_loop`). `[x]` is now `std::iter::once(x)` — same iteration,
  and the emitted code stays `-D warnings` clean.
- **a value-returning function that was not the last emitted one kept a
  needless `return`** (`clippy::needless_return`, fixed in
  `drop_dead_ret_register`). The "this `return` is the function's tail" test
  asked whether the rest of the *program* was braces, which only held for the
  last function; it now stops at the function's own terminator brace.
