# Rust Backend: What It Wants From Core

Status: DRAFT. Mirror of `backends/c/docs/backend-c-core-needs.md`. Rust
is the **home language**: otranspilerl-cli IS Rust, the IR types are already
`pub`, and a Rust backend can consume path B (in-process) with zero
serialization overhead — the fastest to build and the closest to the
core. Worktree `backends/rust`, branch `backend/rust`.

## 0. TL;DR

The Rust backend is the **reference static backend**: it consumes the
ShIR in-process (no JSON hop), renders a `.rs` crate, and its runtime
shares the core's own type system (`IrType` maps to real Rust types).
Its byte-string story is the cleanest of all backends (`Vec<u8>`
natively — no NUL/UTF-16 issues), and it compiles to wasm natively (the
shared wasm registry, Plan 12, is a first-class asset — a Rust runtime
can *be* a wasm module). The honest caveat: Rust's borrow checker makes
the runtime store's lifetime discipline real work (a `RefCell`/`Mutex`
store, or an arena).

## 1. Consumption path

| Path | Contract | Verdict |
|---|---|---|
| A: ESTree JSON | JS-shaped — no | no |
| B: **Rust API (in-process `IrProgram`)** | types already `pub`; a renderer crate calls `sh2perl core::shir::ast_to_ir` | **today** — the cheapest path |
| C: ShIR JSON (`--shir`) | useful for the OTHER backends; a Rust backend doesn't need the JSON hop | optional |

Rust is the one backend where path B is the *right* answer (no FFI, no
JSON). Path C still matters for the *contract* itself (Rust is the
serializer's author — `serde` on `IrProgram` is the A1 implementation).

## 2. Node inventory

- `Interpolate` → `format!` (Rust's string interpolation — the direct
  map, with `{}`/`{n}` placeholders).
- `Arith` → native integer ops (`/` and `%` truncate toward zero,
  sign-follow-dividend ✓ — Rust matches bash by default; `wrapping_*`
  for the 64-bit wrap).
- `Array`/`Index` → `Vec<String>` (0-based ✓).
- `Arrow` → Rust **closures** ✓ (single-expression + multi-statement
  blocks via `|| { ... }` — the closure camp with JS/lua/java).
- `Assign`/`Var` → the renderer emits `let mut` / direct binding for
  lifted vars, the store for `Any`.

## 3. Type contract (IrType → Rust)

| IrType | Rust rendering |
|---|---|
| `Int` | `i64` (native, unboxed) |
| `Str` | `String` / `&str` |
| `Any` | a store (`HashMap<String, StoreValue>` — `StoreValue` an enum, or a string store + arith coercion like sh2runtime) |

The lift's verdicts map to real Rust types — the C doc's "guesses from
init literals" is eliminated by construction (the same as Zig's
comptime, but with Rust's type checker as the verifier). The borrow
checker then *enforces* the split: lifted vars are plain bindings; the
store is the only shared mutable state.

## 4. Purity ladder

- `PureCpu` → inline Rust ops (native — the fastest).
- `Emulable` → the runtime crate (`sh2` module).
- `Spawn` → `std::process::Command` (fork/exec via libc — C-level ✓ —
  Rust's spawn is fast and exact).

## 5. Contract guarantees

### 5.1 Byte strings
Rust strings are UTF-8 `String` — raw bytes need `Vec<u8>`/`&[u8]`. The
U+F800 marker encoding decodes in a few lines; embedded NULs pass
natively (`Vec<u8>` is length-delimited ✓ — only the JSON gate's no-raw-
NUL rule applies). The contract's marker format is directly consumable.

### 5.2 Arithmetic
Rust `/` and `%` truncate toward zero + sign-follow-dividend ✓ — matches
bash exactly, including divide-by-zero, which bash reports as an arithmetic
*error* rather than a wrap (the checked `__sh_div`/`__sh_mod` keep that arm).
Overflow is bash's signed 64-bit two's-complement WRAP in **every** build
profile, and the two profiles of a generated program must not disagree: a
release build of a plain `a * b` wraps, a debug build panics (rc 101).
`overflow-checks` is a crate-level compiler flag with no stable per-item
attribute, so the semantics have to be in the code. `Render::num_binop` in
`src/rust_backend.rs` is the ONE decision point: every emitted
`+ - * << >> / %` and unary `-` on a shell integer becomes a call to
`__sh_add`/`__sh_sub`/`__sh_mul`/`__sh_shl`/`__sh_shr`/`__sh_div`/
`__sh_mod`/`__sh_neg`, and those helpers are the only place that spells
`wrapping_add`/`wrapping_mul`/`wrapping_div`/… The shift helpers apply
bash's 6-bit mask first (`a.wrapping_shl(u32::try_from(b & 63).unwrap_or(0))`),
so `$(( 1 << 64 ))` is 1, `$(( 1 << -1 ))` is `i64::MIN` and
`$(( -1 >> 64 ))` is -1, exactly as bash prints them. Ops that cannot
overflow (`& | ^ ~`, comparisons, `&& || !`) stay plain operators; `**` is
the wrapping `__sh_pow` loop. A constant-folded expression that cannot fit an
`i64` is still rendered through `num_bigint`, producing the exact
mathematical value (`9223372036854775807 + 1` → `9223372036854775808`) where
bash would print the wrapped `-9223372036854775808`: that is the one
remaining deliberate divergence, and it is why `08_bigint` is the only
NEEDS-CRATE fixture left in the gate.
**POLICY (do not regress).** A generated program is a C-like shell, not a Rust
program: bash's arithmetic is `i64` two's-complement with WRAP on overflow,
shift counts masked to 6 bits, `i64::MIN / -1` = `i64::MIN` and
`i64::MIN % -1` = 0, and division by zero reporting bash's error. Every one of
those has to hold in EVERY build profile, so emitted code never uses a plain
arithmetic operator on a shell integer and never relies on
`overflow-checks=off`; the gate compiles each fixture with overflow checks
explicitly ON and explicitly OFF and compares both to bash, and the `ari`
counter fails by fixture name if a plain operator appears in program text.
The PROFILE CONTRACT is therefore explicit and checked, not assumed. The gate
(`src/bin/rust_fixtures.rs`, `build()`) compiles every fixture twice — **debug**
(`rustc` with no `-O` plus `-C overflow-checks=on -C debug-assertions=on`) and
**release** (`-O -C overflow-checks=off`) — and requires each binary to match
`bash` on stdout, stderr and exit status, so a debug-only panic is a named
failure rather than an invisible regression: the row reads
`DEBUG!=bash release=bash` and the failure line carries the fixture name and
which profile disagreed. Before that flag pair existed the whole corpus had only
ever been run as one profile, so an emitter that resolved an operator to a plain
one could pass the gate and still ship a program that aborts at the first
`INT64_MAX + 1` under `cargo run`.

The shapes are covered by fixtures, not by argument. `67_arith_overflow` walks
`INT64_MAX+1`, `INT64_MIN-1`, a multiply past the boundary, `i64::MIN / -1`,
`i64::MIN % -1`, `i64::MIN * -1`, `$(( 1 << -1 ))`, `$(( 8 >> -1 ))` and unary
minus of the minimum, mixing operands from a promoted `let`, the Vars store and
helper calls, and `37_arith_wrap` adds the REMAINDER of the `i64::MIN / -1`
pair, shifts wider than the type on a negative value (`-1 >> 70` is -1,
`-1 << 65` is -2), and two loop accumulators — an ADD one (`total + max`) and a
MULTIPLY one (`3^70`, i.e. wrapping at every step) — so a loop that keeps
running past the boundary cannot panic in one profile and wrap in the other, and it prints bash's values byte for byte in both profiles:
`add=-9223372036854775808 sub=9223372036854775807 neg=-9223372036854775808
mul=0 divmin=-9223372036854775808 modmin=0 shneg=-9223372036854775808
shrneg=0`. Division by zero is deliberately absent: bash reports it and abandons
the command, and the emitted program's message still differs, which §13 records
with a reproducer instead of pretending it is asserted.

Two census counters keep the lowering honest, because `rust_fuzz` compares
*behaviour* and cannot tell a helper call from a plain operator until a value
happens to overflow:

- `wrap` — call sites of `__sh_add/_sub/_mul/_shl/_shr/_div/_mod/_neg` over the
  corpus: pinned at **180** total with an exact per-fixture pin map
  (`WRAP_FIXTURE_PINS`; an unpinned fixture must emit zero). A path
  that starts emitting a plain operator loses a call *and* fails by fixture name
  (`WRAP-PIN`), so the loss cannot be masked by another fixture gaining one.
- `ari` — plain `+ - * / % << >>`, unary `-`, or an `.abs()`/`.pow(` call whose
  operand is provably a shell integer (a store read, a bash parse, or a promoted
  numeric local): pinned at **2**, both in `67_arith_overflow`, where the integer-array write's own
  `usize` index math (`if b.len() <= i { b.resize(i + 1, 0); }`) uses a
  closure-local `let i: usize` that shadows the shell name. That is the one
  legitimate case, named with its reason in `ARITH_PLAIN_FIXTURES`; any other
  fixture with a non-zero count fails as `ARITH-PLAIN` with the count and the
  sentence that it panics in a debug build where bash wraps.

Both were proven by reverted probes, not by inspection. Making `__sh_add`'s body
`a + b` while the flags stay put turns a fixture into
`DEBUG!=bash release=bash` (`dbg → "" rc=101`) with release still matching bash
— re-measured on this tree against `37_arith_wrap`: `--only 37_arith_wrap`
prints `DEBUG!=bash release=bash` and `1 fixture(s) failed`, and restoring
`wrapping_add` makes it pass again;
making `num_binop` emit `(l + r)` for `+` turns the same fixture into
`WRAP-PIN: 14 …, pinned 22` plus `ARITH-PLAIN-PIN: 4 …, pinned 2`. The unit test
`overflowing_arithmetic_lowers_to_wrapping_helpers` pins the same lowering at
the emitter — the eight helper calls present, no `min / -1`, `min % -1`,
`min * -1`, `min - 1`, `min + 1`, `<<` or `>>` left plain — so a change is
caught in `cargo test --lib` before the corpus is rebuilt.

NaN guard → `str::parse::<i64>()` error → the whole test is false ✓.

### 5.2b Variable storage: `let` where provable, ONE store elsewhere

The store is the fallback, not the rule — and it is exactly one store, not one
`thread_local!` per name (see §5.2b-i). A scalar becomes a plain Rust binding
when all of these hold:

- every mention sits in ONE scope (`main`, or one user function);
- its first mention is a top-level write in that scope (that is where the
  `let` lands) and it is read at least once;
- no mention is *pinned*: a closure body (`Capture`/`Lambda`/`Arrow`), a
  separate-process construct (`( )`, `&`, a pipeline) or opaque asm;
- no construct can reach the name dynamically: `eval`/`source` bail the whole
  analysis; `export`/`readonly`/`unset`/`read`/`mapfile`/`getopts`/`set`/
  `trap`/`printf -v` poison the name; `declare -n`/`-g` bail it; arrays and
  assoc arrays never promote, and neither do shell specials — `SECONDS`,
  `RANDOM`, `LINENO`, `PIPESTATUS`, `OPTARG`, `OPTIND`, `IFS`, `FUNCNAME`,
  `BASH_*`, and the positionals `$0…`/`$@`/`$*`/`$#`/`$?` (`is_special_var`).

The slice is measured, not described: the census column `let` counts the names
that became a binding, pinned as a corpus total (`PROMOTED_TOTAL`, 88 over 39
programs) and per fixture (`PROMOTED_FIXTURES`), with a program that has no row
required to promote ZERO — so a listed program whose count moves fails by name
(`PROMOTION-PIN`) and an unlisted one that starts promoting fails by name too
(`PROMOTION-WIDENED`). `PROMOTION_EXPECT` keeps the name-level half, and the
store's own footprint is pinned from the other side (`STORE_DECLS_TOTAL` 40,
`STORE_KEYS_TOTAL` 96, `STORE_FREE_FIXTURES`, `STORE_RESIDENT_FIXTURES`).
`docs/backend-rust-promotion.md` §"The promotion counter" carries the table and
the reverted-probe transcript.

The shared `Use::risky` bit is deliberately not consulted — it models a
renderer that lowers an argument through a *capturing* file-scope helper, and
this renderer splices every read inline. `Use::pin` is the half that applies.

That is what makes the emitted shapes match what a Rust programmer writes:

```rust
let mut count = 0;                  // was: __sh_vw_i("count", |v| v.set(0))
count = __sh_add(count, 1);         // was: __sh_vw_i("count", |v| v.set(v.get() + 1))
                                    // (the wrapping helper, not `+=`: bash wraps
                                    // on overflow, a compound assign panics in
                                    // a debug build — see §5.2)
let name = "world".to_string();
```

and what keeps it sound where bash's dynamic scoping or a subshell would be
violated: `value=1; show() { echo "$value"; }` keeps the store entry, and so
does `$( n=$((n+1)); … )`. Fixtures 11–16 in `fixtures/rust_idiom/` pin both
directions, and `22_vars_store` pins the store itself.

THE POISON LIST, in one place, next to the slice. Two kinds, and the fixtures
that pin each:

- per-NAME poisons (the name keeps the store, its neighbours keep promoting):
  `export` (the environment copy is part of the value), `readonly` (a write is
  refused at run time), `unset` (the name can be removed, not just rewritten),
  `printf -v` (the name arrives as an argument word), `read`/`mapfile`/
  `getopts`/`set` (the same argument-word shape) and `trap` (the body runs
  later, in this frame). Pinned by `29_promote_poison`, `31_promote_trap`,
  `33_promote_read` and `73_promote_local_poison`.
- whole-program BAILS (nothing in the program is promoted): `eval` and
  `source`/`.` (they can write any name at run time), `${!name}` and any
  `getVar`/`setVar` whose argument is not a literal, `declare -n` (a nameref
  aliases storage by a run-time name) and `declare -g` (it writes the GLOBAL
  frame, which no frame-local `let` can be). Pinned by `30_promote_eval`,
  `32_promote_nameref`, `55_indirect_expand` and `78_promote_bail_list`.
- a mention PINNED to another process: a closure body, `( )`, `&`, a pipeline
  or opaque asm keeps the name in the store even when everything else would
  promote it — the store is the only thing a child can see.

`77_promote_poison_list` is the guard rail: five poisoned names and one control
(`kept`) that must be a real binding, in ONE program, so a later widening that
drops an item from either list changes storage and fails by name, and it has to
keep matching bash while doing it. With `64_promote_dynamic_scope` (a name in
two scopes, a `local` read by a callee, a conditional first write) that is the
"still compiles through the store" side of the slice.

WHAT THE SLICE IS WORTH, measured (A/B on this corpus of 78 fixtures, the second
column rendered with `compute_local_vars` short-circuited to refuse everything):

| | pre-promotion shape | this tree |
|---|---|---|
| `.to_string()` in emitted text | 237 | **180** (-57) |
| `.clone()` in emitted text | 28 | **28** (unchanged) |
| `#[allow(non_upper_case_globals)]` | 0 | **0** (unchanged) |
| store keys (`pkv`) | 184 | **96** (-88) |
| static declarations (`st`) | 243 | **218** (-25) |
| literal `.to_string()` (`ltos`) | 5 | 9 (word vectors carry theirs; see 6eb04ca52) |
| emitted lines | 14886 | **12539** |
| pedantic idiom findings | 10 | **5** |

`.clone()` is unchanged because every remaining clone is in the RUNTIME (a
`stdin_path` snapshot, a captured word list), not in a store access: promotion
removed store round-trips, and a round-trip was never a `.clone()` site.
`#[allow(non_upper_case_globals)]` was already 0 before this measurement and
the census pins it there.

#### 5.2b-ii The word-vector ELEMENT type

A word list is emitted as a borrowed slice of borrowed words, not of `String`s:
`__sh_print_words::<Word>(&[&["a", "b"]])` (the `wvb` census column counts that
`&[&[` shape: **255** sites). A word that is literal at render time is a
`&'static str`: `echo "read=$k"` with a known `k` is `println!("read=…")`, and a
literal-bound local is `let name = "world";` — not `let name = "world"
.to_string();`.

Ownership survives only where a borrow cannot serve. A PARAMETER is the same
question at the call boundary: `analyze_param_use` hands it over as an owned
`String` only when the value's *bare* reference lands in a position that
outlives the call frame — returned, stored into a collection or the
environment, put in a child argument list, captured by a background body or a
nested definition — or when the copy target is written more than once. A copy
into a local that the body only formats or tests (`local who="$1"; echo "hi
$who"`) dies with the frame, so the parameter is a `&str`, the local consumes
the borrow (`let who = p0;`), and the caller passes its literal unallocated:
`greet("there")`, not `greet("there".to_string())`. An INTERPOLATION
(`"hi $who"`) copies characters into a new string and is therefore a read, not
a hand-over; a lone `$x` in a retaining position is the hand-over.

Each of the **4** remaining literal `.to_string()` sites (`ltos`) is one of
these, pinned per fixture by `LITERAL_TO_STRING_FIXTURES` in `rust_fixtures` so
a new site fails the run by name:

| fixture | why the word must be owned |
|---|---|
| `23_promote_split`, `28_promote_safe` | the promoted binding is REASSIGNED after the literal write, so a `&'static str` cannot hold it |
| `44_declare_export` | a `${x-default}` default is built inside a block over a TEMPORARY (`let __t = __sh_v_s("ex"); let __v: &str = __t.as_ref();`): the store read owns the `String`, so the non-empty arm must too — borrowing it is `E0597` (`__t` does not live long enough), measured |
| `46_declare_assoc` | an associative-array KEY: `HashMap<String, _>` owns its keys |

WORD VECTORS BUILT FROM LITERALS BORROW (`&[&["done"]]`, never
`&[vec!["done".to_string()]]`). The element is `Word = Cow<'static, str>`, so a
render-time literal is a `&'static str` inside a borrowed group; only a word
that is text at run time (a store read, a variable, a substitution result, a
dynamic word list) is owned. The BORROW-vs-OWNED decision is one pass,
`cat_peephole`, plus the seeded-local rule in the `IrStmt::Declare` arm — and
the census measures both halves: `wvb` (`WBV_MIN`) counts borrowed groups,
`wvo` (`WVO_MAX`, per fixture via `WVO_FIXTURES`) counts owned ones and is
pinned at ZERO. Measured: `46_declare_assoc` emitted
`__sh_cat(&[vec!["[a]=v".into()], vec!["[b]=w".into()]] as &[Vec<Word>])` — the
type ascription between the list and the call's `)` blocked the flatten — and
now emits one flattened `vec!["[a]=v".into(), "[b]=w".into()]` with no
`__sh_cat` and no per-element `Vec`: `wvo` 1 -> 0. The remaining owned sites are
inherent and named: a store `String` (`__sh_v_s`), a `Word::Owned` element built
from a number's decimal text, and an assoc-array key (`HashMap` owns keys).

#### 5.2b-iii The all-literal slice has ONE canonical shape

A group whose every word is a render-time literal drops the coercion entirely:
`&["wc", "-l"]`, never `&["wc".into(), "-l".into()]`. The decision is one pass,
`static_literal_word_lists` in `rust_backend` (immediately after
`borrow_word_vecs`), so there is a single place that picks the shape:

| the list | element type | emitted |
|---|---|---|
| every word literal | `&'static str` | `__sh_pipe(&[&["wc", "-l"]], …)` |
| at least one word dynamic | `Word` = `Cow<'static, str>` | `__sh_run_argv::<Word>(&["grep".into(), "needle".into(), name.into()], …)` |

The mixed list keeps the Cow element for EVERY word, so its literals are
`Cow::Borrowed` and still allocate nothing; the `::<Word>` turbofish only pins
the element type the old `&[Word]` parameter used to pin (`"lit".into()` on its
own cannot choose among the `AsRef<str>` impls and is `E0283` without it).
Both shapes reach the same helpers — `__sh_wq`, `__sh_printf`, `__sh_stage`,
`__sh_ps_spawn`, `__sh_run_argv`, `__sh_pipe`, `__sh_print_words` are all
`W: AsRef<str>` in `src/sh_rt.rs` — one seam, no parallel helper and no second
render path.

Two more places stopped copying text they only read:

- `__sh_read_fields` returns `Vec<&'a str>`: the fields of a `read` line are
  SLICES of that line (`read -r a b` splits text it already holds), so a field
  costs no `String`; a target materialises text (`.copied()`, not `.cloned()`)
  only where a `String` binding or the store needs one.
- `__sh_printf` reads its `%s`/`%*` arguments as `&str`
  (`map_or("", <W as AsRef<str>>::as_ref)`) instead of owning each one.

Measured on the SAME 81 programs before and after: `tos` 184 -> **175** (-9:
the nine `read`-family fixtures lose their field copy, the three
`printf`-interpreter fixtures lose three argument copies each). The corpus
total with the two new fixtures is **180** (`TOS_MAX`); `wvb` 269 -> **285**
(`WBV_MIN`), `wvo` still 0, `ltos` still 4.

`81_word_vectors_static` pins the static shape (`&[&["done"]]`,
`&[&["sort"]]`, `for w in ["alpha", "beta"]`, an all-literal printf cohort) and
is a `STORE_FREE_FIXTURES` program — no name ever reaches the store.
`82_word_vectors_mixed` pins the Cow shape
(`__sh_run_argv::<Word>(&["grep".into(), "needle".into(), name.into()])`,
`__sh_v_set_w("arr", vec!["first".into(), "second".into()])`); both are in
`WORD_VEC_EXPECT`, whose forbidden list (`vec!["done"`, `vec!["grep"`,
`"done".to_string()`) fails the run if an owning shape comes back.

WHERE THE REMAINING 180 `.to_string()` CALLS ARE (all genuinely dynamic text,
none of them a literal word): 57 are store map keys (`entry(name.to_string())`
— the store owns its keys), 42 are `Cow::Owned(<num>.to_string())` (a number's
decimal text IS new text), 17 are `err.to_string()` on an `io::Error`, and the
rest are a runtime line or format result being handed to the text store
(`__sh_v_set_s("n", <arith text>)`, `format!(…)` as an owning argument) plus
the 4 pinned `ltos` seeds.

WORD VECTORS BUILT FROM LITERALS BORROW

The second borrow this slice takes is the SEED: a single-write local seeded by a
literal binds the `&'static str` it already is, so `local step=1` read as a
number is `let step = "1";` instead of `let step = "1".to_string();`
(`72_promote_local_fn`, `73_promote_local_poison`) — `tos` 175 -> 173, `ltos`
6 -> 4. The decision lives in the `IrStmt::Declare` arm (`literal_init_text` +
`string_literal_word`), and it updates the READ verdict (`borrowable_vars`) in
the same step so the binding and its reads cannot disagree; a name written again
or seeded by anything computed keeps the owned path.

One of those reasons is not fundamental and is the next reduction: type a
numeric-word binding that is only read in arithmetic as `i64`. That removes the
72/73 pair and the `.trim().parse()` at every read (the "numeric type
inference" item), and it changes type decisions across the whole corpus, so it
deserves its own A/B.

The `.clone()` count is **28** and `#[allow(non_upper_case_globals)]` is **0**;
neither is touched by this shape.

#### 5.2b-i The one store

Every unpromoted name lives in `__SH_VARS`, a `thread_local!`
`RefCell<__ShStore>`:

```rust
struct __ShStore { vars: BTreeMap<String, __ShVar>, ro_trip: bool, at_line: u32 }
struct __ShVar   { val: __ShVal, exported: bool, readonly: bool }
struct __ShVal   { s: String, int: Option<i64>, words: Option<Vec<Word>>,
                   ints: Option<Vec<i64>>, assoc: Option<BTreeMap<String, String>> }
```

- The key is the **shell name as a string literal** (`__sh_v_s("COUNT")`), so
  a call site the conversion missed fails to compile (identifier where `&str`
  is required) — the fixture gate catches it instead of a silent rebinding.
- One accessor per storage class, named the way the call site reads:
  `__sh_v_i/_s/_w/_n/_m`, `__sh_v_set_i/_s/_w/_n/_m`, the in-place
  `__sh_vw_i/_s/_w/_n/_m` (materialize → body → write back through
  `__sh_v_put`), `__sh_v_len`, `__sh_v_w_at/_n_at`, `__sh_v_m_get/_set/
  _remove/_keys/_values`.
- `__ShVar` carries the two attributes a shell keeps per name, so `export`
  (`__sh_v_export` — the flag makes every later write re-sync `std::env`, which
  a one-shot `set_var` did not), `readonly` (`__sh_v_mark_readonly` — a later
  write is refused) and `unset` (`__sh_v_unset`, refusing a readonly name) are
  store operations, not renderer bookkeeping.
- **A refusal prints bash's diagnostic, and its location is threaded in, not
  post-processed.** Bash writes `<prog>: line N: <name>: readonly variable`
  (and `<prog>: line N: unset: <name>: cannot unset: readonly variable`); the
  store writes exactly that. `<prog>` is `__sh_prog()` =
  `std::env::args().next()`, which is the same expression `$0` renders to, so
  the compiled program's `$0` and its diagnostic prefix are the same string by
  construction. `N` is `__sh_v_at(N)`, a marker the renderer emits at the head
  of a statement whose text contains a checked store write — at ANY depth —
  taken from per-statement IR markup; `__sh_v_where()` reads it back when a
  refusal fires (0 = unknown, and the message falls back to the bare
  `<prog>:` prefix rather than a wrong line). The marker is anchored at the
  statement's head because emitting a statement can collapse a dead
  `__SH_RC.store` below its start, which would invalidate a splice index
  computed before the emission. The accessor API and the store shape are
  otherwise untouched.
  The markup itself is `IrProgram::stmt_line_seq` (one line per statement of a
  pre-order walk, `ir::walk_stmt_preorder`), produced by `ast_to_ir_with_lines`:
  the parser records a line on each leaf command it builds (`ast::command_line`
  reads it back through the wrappers), the lowering appends
  `(statement, line)` as each statement completes, and the pairs are matched to
  the lowered tree in post-order and then re-keyed onto the survivors of the
  optimization/transform passes. Carrying the STATEMENT with the line is what
  keeps the markup honest: a lowering arm may synthesize statements of its own
  (subshell save/restore, loop init/step) and an index-keyed pairing shifts
  every line after the first one. `stmt_lines` (top level only) is the fallback
  for a program without the per-statement markup, and the renderer keys the
  markup by statement address (re-staging it onto the cloned bodies of hoisted
  functions, which are rendered out of `fn_defs`).
- **Coverage of that diagnostic.** `22_vars_store` marks itself
  `# stderr-exact:` and the harness then compares stderr byte for byte (and
  runs the Rust binary with argv[0] = the fixture path, which is the string
  bash's `$0` is) in both the debug and the `-O` build, alongside the
  `$?`-after-refusal check. Its second half puts the same refused `LIMIT=…`
  inside a **function body, an `if` body, a `for` body, a `while` body and a
  subshell** (and a brace group at top level), plus a refused `unset` inside
  each of those: 15 refusals, each printing the offending statement's own line,
  each followed by a statement that a body bash ABANDONS must not print, with
  `$?` read immediately after the refusal and again after the compound. The
  comparison is demonstrably live: emitting `line + 1` instead makes the replay
  of the same file report `diverged=1` (the harness then reports
  `DEBUG-STDERR!=bash` / `RELEASE-STDERR!=bash`), so the bytes are really
  compared.
  The fuzz grammar has the same case — the readonly write at top level and
  again in a function body, an `if`, a `for` and a subshell, plus `unset` in a
  body — and the net compares the `(stdout, stderr, rc)` triple for every
  program; at seed 1 it lands in **14 of 60** programs (reported as
  `readonly_case=14` in the summary) with `diverged=0`, and a fresh clone of
  the commit re-ran neighbouring seeds 0, 1, 2, 3 and 7 at 60 programs each
  (both profiles) with `diverged=0` and the case present at every seed
  (`readonly_case` 6, 14, 12, 6, 8).
  **A refused assignment unwinds its enclosing compounds**, which is the
  control-flow shape bash has: an error abandons the enclosing compound command
  — function body, `if` body, loop body, brace group — and every compound
  around it up to the top level, while the top-level list keeps running; each
  abandoned compound leaves status 1. The store carries an `unwind` flag raised
  only by `__sh_v_put`'s refused path (`__sh_v_unset` never raises it: bash
  fails just that command), and every compound body is a labeled block
  (`'unwind`, `'unwind1`, … one per nesting depth) whose statements are guarded
  by `if __sh_v_unwind_pending() { break 'unwindN; }` emitted before the
  statement, with an extra `if … { break; }` at the end of a loop body. A
  function frame returns (`return;` / `return String::new()`) and re-arms the
  status trip so the call's status is 1; a caller skips printing an abandoned
  function's echo value, because bash's `echo` never ran. A subshell clears the
  flag — it is its own shell, and bash does not unwind it — and `main` clears
  it before each top-level statement. So `readonly R=1; f() { R=2; echo "after
  rc=$?"; }; f; echo "rc=$?"` prints stderr `<prog>: line 3: R: readonly
  variable` and stdout `rc=1` in both shells, with no `after rc=1` line.
  Guards and labels exist only in a program that declares a `readonly` name,
  so no other fixture's text moves.
- `ro_trip` is the `$?`-adjacent half: a refused write sets it and the next
  status write consumes it (`__SH_RC.store(i32::from(__sh_v_rc_trip()) …)`),
  so `$?` is 1 for the failed statement and 0 after the next command, like
  bash.
- A scope saves the **entry** (`__sh_v_save` / `__sh_v_restore_one`), so a
  subshell restores value *and* flags in one place.
- The helper is sliced (`vars` core + `vars_i/_s/_w/_n/_m/_len`) and pruned per
  program; `__SH_VARS` is emitted only when a store call exists. That keeps the
  `-D warnings` build clean without a `#[allow(dead_code)]`: a fixed monolithic
  helper would carry unused variants/methods, which rustc rejects as dead code.

Measured over the fixture set (`fixtures/rust_idiom/expected/*.rs`): per-
variable `static __SHV_…` **6 → 0**, store call sites naming a key
**21 → 89**, programs carrying the store **7 of 22** (one `__SH_VARS` each),
emitted lines **3528** over all 22 fixtures (`22_vars_store`: 775 lines, 65
store call sites; 57 of the total are the wrapping-arithmetic helpers of
§5.2, which `17_overflow` and the other arithmetic fixtures now call). The cost is helper lines: ~210 per program that uses it
(the `$0`/line plumbing for the refusal diagnostic is inside that budget), so
emitted lines went **1371 → 2682** over the 21 pre-existing fixtures. The per-variable static it
replaced was one line each, so this is a shape/robustness win, not a line-count
one; the census prints both numbers so the trade stays visible.

#### The census footprint of the one store (final Tier A numbers)

The store shape is asserted per fixture and pinned over the corpus, so "one
store, not N statics" is a measurement rather than a claim:

* `vst` — emitted `static __SH_VARS:` declarations. One per program is the end
  state (`VSTORE_MAX` 1), and measured over the current 84-fixture corpus
  **43** programs declare it (41 have no store at all: every name they use is
  either a promoted `let` or never stored).
* `pkv` — DISTINCT store keys a program addresses by name (`__sh_v_s("x")`,
  `__sh_v_set_s("x", …)`, `__sh_vw_n("n", …)`; helper bodies take `name: &str`
  and contribute nothing). Corpus total pinned at **107**, the widest being
  `22_vars_store` with nine names in its single `BTreeMap`; the corpus total of
  store ACCESSES (every `__sh_v*(` naming a key) is **392**, printed by the
  run next to the closed-set table.
* `pvar` — per-variable statics (`static __SHV_<name>`): **0**, and each fixture
  fails by name (`PER-VARIABLE-STATIC`) if one comes back.
* `STORE_FREE_FIXTURES` names the programs whose every name is a `let`
  (`72_promote_local_fn`): they must declare no store and address no key, so a
  promoted name that starts round-tripping fails by name (`STORE-LEAK`).
* `STORE_RESIDENT_FIXTURES` names the programs whose names the poison list
  owns (`printf -v`, `eval`, `trap`, `declare -n`, `${!name}`, the
  dynamic-scope fixtures) with each reason: every one must still address at
  least one key (`STORE-RETIRED`), so the store cannot be "retired" by
  promoting a name that cannot be promoted.

#### The set of statics a program may declare is CLOSED

`pvar` and `PER-VARIABLE-STATIC` only recognise the OLD spelling
(`static __SHV_<name>`), so a per-variable static under any other name would
have passed every pin. The harness now reads the actual `static` NAMES out of
each rendered program (`static_names`, which also sees through
`thread_local! { static … }`) and requires the set to be a subset of
`EMITTED_STATICS`, a table of four names each with the reason it is not a
variable-store entry; a name outside it fails the run BY FIXTURE AND BY NAME
(`STATIC-UNKNOWN`). The corpus-wide report prints, per name, how many programs
declare it (a name nothing emits fails too, so the table cannot become a
description of nothing) plus the total count of store accesses. Measured on the
committed tree: `__SH_VARS` **43** programs, `__SH_STATE` **46**, `__SH_CELLS`
**64**, `__SH_OUTFILE_TL` **20**, and **392** store accesses in total.

Before/after on programs that keep variables in the store — the per-variable
statics are gone and the single-purpose state statics are merged:

| program | statics before (`efa9976b6^`) | statics now | store accesses now |
| --- | --- | --- | --- |
| `05_array` | `__SHV_ARR` (+ the cells) | `__SH_VARS` | 11 |
| `13_dynamic_scope` | `__SHV_VALUE` | `__SH_VARS` | 12 |
| `21_pipeline_interleave` | 7 state statics + `__SHV_TWO` | `__SH_VARS`, `__SH_STATE`, `__SH_CELLS` | 31 |
| `03_capture` | 7 state statics | `__SH_STATE`, `__SH_CELLS` (no variable, so no store) | 0 |
| `66_store_forms` | per-variable statics per name | `__SH_VARS`, `__SH_STATE`, `__SH_CELLS` | 16 |

The variable classes that stay in the single store are the ones the promotion
slice deliberately will not own, and each is proved by a fixture that must
still address a key (`STORE-RESIDENT_FIXTURES`): `export`ed names (a child
process copies them, so a `let` would hide the write), `printf -v` / `eval` /
`trap` / `declare -n` / `${!name}` (the name arrives as a word), the
dynamic-scope fixtures (a mention spanning scopes could observe a `let`), and
anything read through the arith text wrapper. Their values, their `exported`
and `readonly` flags, and every typed payload (int, word list, int list, assoc
map) are fields of the ONE `__ShVar` entry, so a store-resident name costs no
declaration at all.

#### 5.2b-ii The scalar runtime cells are one declaration too

There is no per-variable static left to collapse: `pvar` is **0** and the
per-fixture `PER-VARIABLE-STATIC` check fails by name if one returns, so a
name is either a promoted `let` or a `__SH_VARS` key. What the `ST` census was
still counting as six declarations per program was the RUNTIME CELLS, not
variables:

| cell | why it is not a variable and cannot join the store |
| --- | --- |
| `__SH_RC` | the `$?` register: process-wide, and read on paths that must never take a lock |
| `__SH_ARITH_ERR`, `__SH_ARITH_WORD_FAIL` | read from expressions that may already hold the store's `RefCell` borrow — a second borrow would panic |
| `__SH_BGPID` | the pid `wait` reaps, same process-wide cell |
| `__SH_VARS` | the one variable store (`thread_local`, per-thread by design) |
| `__SH_OUTFILE_TL` | an open `File` for the redirect sink; `__ShStore` is CLONED for a subshell snapshot and a `File` is not `Clone` |
| `__SH_STATE` | the ONE lock the merged Mutex cells share (only emitted when a helper needs it) |

`merge_atomic_cells` folds the first three rows into a single
`static __SH_CELLS: __ShCells` whose fields ARE the atomics:

```rust
struct __ShCells { rc: AtomicI32, arith_err: AtomicBool, arith_word_fail: AtomicBool }
static __SH_CELLS: __ShCells = __ShCells { rc: AtomicI32::new(0), … };
```

Every read/write keeps its `store/load/swap/fetch_add(…, Ordering::SeqCst)`
form — the pass renames `__SH_RC` to `__SH_CELLS.rc` and drops the per-cell
declaration, so the memory order, the lock-freedom and the "not in the
subshell snapshot" property are all unchanged; only the declaration count
moves. Only the fields a program names are emitted (an unused atomic field is
a real `dead_code` error under `-D warnings`, and the merge is not allowed to
buy tidiness with an `#[allow]`). Measured on the committed tree:
`STATICS_TOTAL` **221 -> 179** (-42 declarations) and the per-program maximum
`STATICS_MAX` **6 -> 4**; what remains per program is `__SH_VARS`,
`__SH_OUTFILE_TL`, `__SH_CELLS` and — only where a helper takes the lock —
`__SH_STATE`, all four with the reasons above. The promoted-slice bindings are
untouched: `STORE_FREE_FIXTURES` (`72_promote_local_fn`) still declares no
store and addresses no key.

Re-proved by injection, then reverted: forcing a store write into every
program makes `72_promote_local_fn` report
`STORE-LEAK: … declares 0 store(s) and addresses 1 key(s)`, and emitting a
`static __SHV_ACC` makes `22_vars_store` report `PER-VARIABLE-STATIC: 1`.
#### Promotion is a refusal, not a heuristic

`compute_local_vars` promotes a name only when every one of these fails to
fire: undeclared (env read), first mention not a top-level write, never
read, mentions in more than one scope (dynamic scoping), a pinned mention
(capture/subprocess/thread), an array/assoc store, a shell special. The
whole-program poison list is `eval`, `.`/`source`, `declare -n` (nameref),
`${!name}` indirection (a `!`-prefixed name — indirection reads a name
computed at run time) and any non-literal `getVar`/`setVar` name; the
per-name poisons are `export`/`readonly`/`declare -g`/`unset`/`read`/
`mapfile`/`getopts`/`set`/`trap`/`printf -v NAME`/`let` and the `NAME=value`
words those take. The list is written down once — the doc comment on
`compute_local_vars` ("THE PROMOTION POISON LIST"), each entry naming the
function that enforces it — so widening the slice means editing that list,
not hunting scattered refusals. The harness reports the promoted-vs-stored split per
fixture (27 promoted / 89 store accesses over 22 fixtures) from the same
verdict the renderer uses, and fails a fixture when a promoted name has no
binding in the emitted text or when a per-variable `static __SHV_…`
reappears. What stays stored is documented in `fixtures/rust_idiom/README.md`
with the reason per name.

### 5.2c Post-render specialization and the emitted-code contract

- **printf specialization is a classification, not a spot fix.** A call
  site's format is classified at render time by `classify_printf_format`
  (`PrintfPlan { fmt_src, text, args }`) and decomposed by
  `literal_printf_replacement` only when the whole call is provably
  equivalent to the interpreter: a literal format, its escape conversions
  resolved at render time (`printf_unescape`), `%%` → one `%`, a literal
  `{`/`}` doubled (a brace is not a format specifier; an undoubled one would
  emit an invalid `format!` string), and every `%s` → one `{}` **matched
  one-for-one with the arguments the site actually passes** (bash pads,
  truncates and quotes nothing for `%s`). A slotless format collapses to a
  single string only when the site passes no arguments at all (`&[]` is an
  empty list, not an argument) — bash re-applies a slotless format once per
  argument group.
- **The fallback conditions are named in `PrintfFallback`** so a refusal is
  a decision the census counts: `NotLiteral` (a variable, an interpolation,
  a capture — nothing to decompose), `Unsupported` (a `%q` conversion, a
  FLOAT conversion `%f/%F/%e/%E/%g/%G`, an invalid directive, a lone `%`, a
  `*` width or `.*` precision whose WORD is a run-time word list), `BackslashB`
  (`%b` escapes come from the argument at run time), `StopOutput` (`\c`
  truncates the output), and `Arity` (fewer/more arguments than `%s` slots —
  the interpreter pads with empties or repeats the format). A word-list
  argument is refused as well (`printf '%s\n' "$@"`, a glob): bash
  re-applies the format once per word, which a single `format!` cannot
  express. When in doubt the site falls back; a wrong specialization is a
  semantic regression, so the guard stays conservative.
- **The interpreter is kept, not deleted**, because those shapes still need
  it: `%d`/`%u`/`%c` conversion, `%b`'s run-time escape expansion,
  widths/precision/flags, `\c`, arity padding/repetition, and any format
  only known at run time. Its dependency cluster
  (`__sh_printf`, `__sh_printf_b`, `__sh_atoi`, `__sh_atou`, `__sh_atof`,
  `__sh_echo_esc`, `__sh_q_printf`) is pruned per program: `19_printf_literal`
  emits none of them (only `__sh_print_words`), while `20_printf_dynamic`
  emits all seven.
- **Census, per fixture and total** (`cargo run --bin rust_fixtures`; `pfx`
  = specialized sites, `pfi` = calls left on `__sh_printf`, `pfl` =
  interpreter body lines): `07_redirect` 44 lines / 1 / 0 / 0,
  `19_printf_literal` 31 lines / 4 / 0 / 0, `20_printf_dynamic` 235 lines /
  0 / 1 / 114, the other 18 fixtures 0 / 0 / 0 — **TOTAL 21 fixtures, 1371
  lines, pfx 5, pfi 1, pfl 114**. Before/after, measured rather than
  remembered: before this pass (commit `e4fe8c187`) the census had no printf
  columns, 0 of 18 fixtures called `__sh_printf` (`git grep -c` over the
  expected files) and 0 interpreter lines were measured — yet the 114-line
  body was still reachable by any literal-format site that fell back (a
  slotless `printf '100%%\n'` used to). After: 5 specialized / 1 interpreted
  / 114 lines, all 114 in the dynamic fixture; `20` (235 lines) versus `19`
  (31 lines) is what keeping the interpreter costs.
- **Constant-argument specialization (measured).** The rule the classification
  follows is: the format is render-time knowledge, so a slot whose ARGUMENT is
  also a literal is a constant. `bash_printf_field` computes it with bash's own
  field rules at render time — width, precision (a minimum digit count for
  integers, a maximum width for `%s`/`%b`), the sign living in the prefix, the
  `0` flag ignored for strings/`%c`/`%b` and once a precision is given, `%#o`'s
  leading 0 as a DIGIT inside the body versus `%#x`'s `0x` as a PREFIX before
  the fill, and `%b`'s escapes expanded before truncation — and `%u`/`%o`/`%x`/
  `%X` are folded too, through `printf_u64_lit`, which accepts only the shapes
  `__sh_atou` reads exactly (a canonical decimal or `0x` hex) so a literal
  argument can never print different bytes from the same text in a variable.
  A call is folded SLOT BY SLOT, so one literal argument no longer pays for the
  whole call: a mixed `printf '%#o|%#08x' 8 "$n"` keeps one run-time conversion
  and prints the first from the template. `pfv` (`__sh_printf_conv` CALL
  sites, the interpreter's own body excluded) is the measurement: **14 -> 11**
  over the 74 fixtures, and no interpreter status moved (`pfn` 3, `pfc` 4
  before and after; no fixture with a literal format ever shipped it).
  `39_printf_field_dynamic` 10 -> 7 (its literal `%+.3d`/`%-3c`/`%5s`
  arguments), `62_printf_literal_fields` 7 -> 1 (its `%#o`/`%#08o`/`%#x`/
  `%#08X`/`%u`/`%5.2s` constants), and the three dynamic-format fixtures keep
  exactly the one call inside the interpreter body. `PRINTF_CONV_MAX` pins the
  total and `PRINTF_CONV_FIXTURES` names the five fixtures allowed a non-zero
  count with the reason; every other fixture must be 0, so a new program that
  keeps a constant conversion fails by name.
- **Star geometry is render-time knowledge too (`%*d`, `%.*s`).** The width
  of `%*d` is an ARGUMENT, not format text, so a star spec used to defeat the
  bare `%d`/`%s` fast path and ship the interpreter for a call that was fully
  known at render time. `PrintfConv` now carries `star`/`star_prec`,
  `classify_printf_format` parses both, the bare-slot arm is gated on
  `!star && !star_prec`, and `resolve_printf_stars` consumes the geometry word
  from the site's OWN argument list before either fold runs: a literal
  width/precision is baked into the spec, a NEGATIVE width becomes the `-`
  flag on its absolute value, a negative precision means "no precision" —
  bash's rules, settled at render time. Only a genuinely run-time width is
  left on the interpreter. The gate caught the bare-slot bug this fixes:
  `printf '[%*d]\n' 6 7` used to fold to `[6]\n[7]` (the width printed as the
  value) instead of bash's `[     7]`. Measured: `80_printf_star_fields` —
  ten sites covering `%*d`, `%-*s`, `%.*s`, `%.*d`, a negative width, a
  negative precision, `%0*d`/`%+*d`, two star slots in one format, a trailing
  conversion and a `*` width supplied by a PROMOTED local (`w=6`) — emits
  **0 `__sh_printf` definitions, 0 calls and 0 `pfv`**. Measured A/B on the
  same fixture: with `src/rust_backend.rs` reverted to this slice's parent it
  emits 1 definition and 11 call sites (and prints bash's `[     7]` as
  `[6]\n[7]`, the width as a value); with the star fold it emits neither.
  Corpus totals did not move: `pfn` 3, `pfc` 4, `pfv` 11, `tos` 177,
  `ltos` 6.
- **A `*` word that is a RUN-TIME value lands at the call site, not on the
  interpreter.** Literal star words fold (above). `printf '%*d' "$w" 7` with
  `w` unpromotable used to keep the whole interpreter, on the theory that the
  width was not render-time knowledge — but the width is not the only fact a
  call site needs: the conversion, its flags and its precision are still
  constants. `PrintfConv` now carries `star_w`/`star_p`, the WORD's own
  expression, and `printf_format_call` emits a block that settles it exactly as
  `__sh_printf` does (trim, parse to `i64` with 0 for junk, a negative width is
  `-` on its absolute value, a negative precision is `-1`) and hands the settled
  field to `__sh_printf_conv`. No format string is scanned at run time.
  Repetition is resolved the same way: bash re-reads the `*` words on every
  pass, so `resolve_printf_stars` EXPANDS the passes when the call has star
  words (ceil(args / words-per-pass), a short last pass padded with the empty
  word) and binds each width to the argument position bash would read it from.
  `printf '%*d' 5 1 7 2` now prints `    1` and `      2`; before this expansion
  it printed only the first, because the second width was never read. The one
  shape still refused is a `*` word that is a WORD LIST (`printf '%*d' $ws 7`):
  its ELEMENT COUNT moves every later conversion, which is the interpreter's
  sequence, not one field. Measured: `83_printf_star_dynamic` — 19 sites
  (`%*d`, `%*s`, `%-*s`, a negative width, `%0*d`, `%+*d`,
  `%*x`/`%*X`/`%*o`/`%*u`/`%*i` in one format, `%*c`, `%*b`, `%.*s`, `%.*d`, a
  negative precision, `%*.*s`, a two-pass repeat, a short last pass, and the
  format escapes `\t`/`\x41`/`\101` beside a `%b` escape) — emits **0
  `__sh_printf` definitions, 0 calls and 21 `__sh_printf_conv` calls**, and
  every line is byte-identical to bash in debug and `-O`.
- **An octal escape in a literal format silently forced the interpreter.** The
  octal arm of `printf_unescape` bound `c` — the BACKSLASH it had just
  consumed — instead of the digit the `match` had matched, and
  `'\\'.to_digit(8)` is `None`, so any literal format or literal argument
  containing `\101`/`\0` returned `None` and fell back to `__sh_printf`, with
  a "the format is a run-time value" comment (which is why nothing noticed).
  Found by `83_printf_star_dynamic`'s `\x41\101` site; fixed by binding
  `d @ '0'..='7'`, and pinned by
  `printf_unescape_resolves_every_escape_the_interpreter_does`, which checks
  `\n \t \\ \x41 \101 \1011 \0 \e \q` against the interpreter's own
  rules.
- **The runtime IS a module in the crate, not string literals.** Every
  generated program still carries the `__sh_*` helpers it needs (that is what
  makes it one self-contained file, and it is not going away), but those
  helpers used to exist ONLY as string literals inside `helper_source`, so the
  compiler never saw them and the only way to test one was to render a shell
  program, write a Rust file and run it.
  - `src/sh_rt.rs` now holds **every** helper group the renderer can emit (91).
    The renderer does not have a copy: `helper_source` IS `sh_rt::group`,
    which extracts the group's text back out of the module's source, so the
    two sides cannot disagree — an edit in the module changes the emitted
    program, and there is nowhere else to edit. Emitted output is untouched:
    `rust_fixtures --check` reports all 79 fixtures byte-identical.
  - The state is the module's. `Word`, the word/variable store structs, the
    sink, the status cells and the merged `__ShState`/`__ShCells` are
    DECLARED in `sh_rt.rs`, and the renderer's preamble now takes those
    declarations from it (`sh_rt::decl`). That is what let the state-touching
    helpers move: `__sh_print_words`, the store accessors, `__sh_printf`, the
    printf decomposition and the pipeline runners (`__sh_ps_spawn` and
    friends) are ordinary `pub fn` items.
  - `cargo test` drives them directly with no generated program in the loop:
    store round-trip (scalar, word vector, index, unset), `__sh_printf`'s
    format decomposition, `__sh_print_words` writing the sink the module owns
    (both the escape and no-escape shapes), and `__sh_ps_spawn` running a real
    child. Semantics pinned the same way the pure cohort was: wrapping on
    overflow in a debug build, `2^64` masking to 1 on `<<`, a negative
    exponent being 1, a signed `-0x10` not being bash's hex shape, unsigned
    reads keeping the top bit, `${#s}` counting characters.
  - Drift is checked in BOTH directions by one test: every `HELPER_ORDER` key
    must render non-empty text that is exactly the module's, and every group
    marker in the module must be a name the registry can ask for (a group with
    no renderer arm is text that has already drifted). That second direction
    immediately found one: `__sh_mod_is_zero` was defined but not in
    `HELPER_ORDER` and called by nothing — dead helper text, now removed.
  - The few helpers the renderer emits in two ALTERNATIVE shapes
    (`__sh_print_words` with/without the escape arm, `__sh_v_put`/`__sh_v_unset`
    with/without the readonly refusal) live in one submodule per variant, since
    a program has exactly one of each; the groups carry the variant asked for.
- **ONE store, and the redirect sink lives in it.** The variable store
  (`__SH_VARS`: a thread-local `RefCell<__ShStore>` holding
  `BTreeMap<String, __ShVar>` plus the refusal state) was already the single
  home of every name the promotion slice leaves unpromoted — there is no
  per-variable `static` left to find. What was still a second owner of the same
  shell's state was the redirect SINK (`__SH_OUTFILE_TL`): fd-1 state belongs
  to the execution the variables belong to, so `merge_sink_into_store` — the
  ONE decision point, text-level like the other merges because the store only
  becomes known once every body has rendered — moves it into the store as
  `outfile: Rc<RefCell<Option<File>>>` and deletes the standalone thread-local.
  `Rc` because `__ShStore` is `Clone` (a subshell fork copies it) and
  `std::fs::File` is not, and because a subshell writing the SAME file is what
  bash's inherited fd does; the merged declaration therefore drops its
  `const { … }` wrapper (`Rc::new` is not const-callable). A program with no
  store keeps the plain thread-local: there is nothing to merge into, and
  manufacturing a `__ShStore` around one field would reintroduce the per-kind
  static this removes. Measured: `st` static declarations **181 -> 161** and
  the per-program ceiling **4 -> 3** — exactly the 20 programs that carried
  both, each now `store + state + cells`. The store definition itself is ~14
  lines (`struct __ShStore` + field docs) and it holds **96 distinct keys**
  across the corpus (`pkv`), i.e. every unpromoted name. `STATICS_FIXTURES`
  pins all 71 fixtures with a non-zero count by NAME, `STATICS_MAX` 3 and
  `STATICS_TOTAL` 161 are threshold rows, and an unpinned fixture with a
  static fails as `STATICS-UNPINNED`. Reverted probe: making
  `merge_sink_into_store` return its input unchanged prints
  `22_vars_store STATICS-PIN: 4 static declaration(s), pinned 3` with the rows
  `st statics per program partial: pinned 3 measured 4` and
  `st static declarations partial: pinned 161 measured 181`; restoring
  regenerates the expected files byte-identically (`md5sum -c` OK).
- **One decision function, and the interpreter says WHY it is still there.**
  Specialization is decided in ONE place, `literal_printf_replacement`: it
  returns the replacement text when the call is provably static, or a
  `PrintfKeep` reason when it is not (`CallShape`, `DynamicFormat`,
  `Unmodelled`, `BackslashB`, `StarArg`, `Residual`). The reason is not
  internal bookkeeping — it is written into the EMITTED program as a comment at
  the surviving call site, e.g. `/* __sh_printf kept: the format is a run-time
  value (a store read, a variable or a substitution result), not a
  render-time literal */ __sh_printf(&fmt, …)`. So every call site left on the
  interpreter carries its own reason, and the definition itself is skipped (the
  pass leaves `fn __sh_printf(` byte-identical: annotating it would both
  mislabel the helper and hide it from the helper-body census, which finds it
  by that prefix — measured: `pfl` 111 -> 0 and `ari` 0 -> 10 when it did).
  Measured over the corpus: `pfx` **116** specialized sites, `pfi` **4**
  interpreter sites, in exactly three fixtures (`20_printf_dynamic`,
  `35_printf_computed_fields`, `36_printf_fields`) whose formats are VALUES —
  a store read or a variable assembled from pieces. `07_redirect`'s
  `printf '%s\n' "a b" > out.txt` (the mission's "esc is always false" case)
  emits `__sh_print_words(&[&["a b\n"]], false)`: one literal write, no
  interpreter, and the helper takes a single bool — the `esc` flag is gone from
  the signature, so there is no bool to pass through.
  `PRINTF_SPECIALIZED_FIXTURES` pins the exact per-fixture count on both sides
  and `PRINTF_INTERP_FIXTURES` states each surviving site's reason in code;
  `PRINTF_SPECIALIZED_TOTAL` 116 and `PRINTF_INTERP_MAX` 4 are threshold rows,
  and an unlisted fixture with a non-zero count fails as `PRINTF-<side>-UNPINNED`.
  Reverted probe: forcing the decision function to always return
  `Err(PrintfKeep::DynamicFormat)` makes `19_printf_literal` report
  `PRINTF-SPECIALIZED-PIN: 0 site(s), pinned 8` and the row
  `pfx … partial: pinned 116 measured 0` plus `pfi … partial: pinned 4
  measured 8`; restoring it regenerates the expected files byte-identically
  (`md5sum -c` OK).
- **A `%d` slot does not round-trip through text.** `printf 'n=%d\n' "$n"`
  with `n` an integer ALREADY known as an `i64` at render time used to emit
  `format!("n={}\n", __sh_atoi(&n.to_string()))`: format the integer to
  decimal text, then parse the text back to the same integer. `format!("{}", i)`
  IS bash's `%d` of that integer, so `printf_int_arg` now strips the
  `.to_string()` when the slot's text is *typed at render time* — one of three
  shapes: a numeric home (a bare identifier, the pre-existing rule), a
  suffixed literal (`(3i64)`, `(-5i64)`), or a call **this program itself
  declares** `-> i64` (`__sh_add(3i64, 1)`), each also accepted inside
  parentheses (`(__sh_v_len("a"))`, `${#a[@]}`). The justification is the
  emitted program's own type declaration, not a helper allowlist:
  `i64_declared_fns` scans the text once per program and a `-> i64` immediately
  after the matched parameter list is what admits a call (a closure returning a
  `String` is not admitted). Everything else keeps the parse, because there the
  parse IS bash's conversion rather than a round trip: a store read
  (`__sh_v_s("n")` — a value the promotion slice cannot own is text), the
  arith-error wrapper (`$((0 - 5))` in text position yields `String::new()` on
  an arith error, so the argument is text by construction), a `printf -v` store
  key, and the interpreter's own `%d` arm. Ten call sites over eight fixtures
  remain, each named with its reason in `ATOI_FIXTURES`.
  Measured: `71_idiom_census` **2 -> 0** `__sh_atoi` calls and 193 -> 187
  emitted lines (it now emits `format!("n={} first={}\n", (3i64), arr[0])` and
  `format!("sum={} last={}\n", __sh_add(3i64, 1), arr[2])`); corpus total
  **11 -> 9** (`ato` column, `ATOI_TOTAL`); `tos` **177 -> 175** (exactly the
  two `.to_string()` sites the strip removed in `71_idiom_census`), `ltos` 6,
  `.clone()` 28, `#[allow]` 0, and every fixture still matches bash in debug
  and release.
  `67_arith_overflow` gained `printf 'add=%d\n' "$b"` over a value that has
  already WRAPPED, which is the overflow proof for this slot: the direct
  `format!` of the wrapped `i64` prints bash's number, and the pre-slice form
  parsed the decimal text of that same wrapped integer, so the bytes agree
  either way. The parenthesised form is pinned by
  `only_typed_i64_shapes_skip_the_parse` rather than by a fixture: a new
  program adds a whole set of helper bodies to the corpus census (three
  `.to_string()`s in the store/array helpers alone), and the frozen counter
  `tos` 177 is worth more here than a second fixture.
- **The interpreter learned `*` instead of being bypassed.** A run-time width
  is exactly the shape that must stay interpreted, so `__sh_printf` now reads
  `*`/`.*` geometry from its argument list (negative width = left justify on
  the absolute value, negative precision = none) and holds width and
  precision as NUMBERS accumulated with saturating arithmetic — a debug build
  cannot panic on `%99999999999d`, and the helper adds no `.to_string()` (the
  corpus `tos` total is the proof: it stayed at 177 across the three
  interpreter-shipping fixtures). The differential cover for that residual is
  two `printf` shapes in `rust_fuzz` (`%*d|%-*s`, `%.*s|%0*d` with a
  run-time `$a`), which is where a negative width/precision is compared
  against bash for values nobody hand-picked; the hand-written corpus keeps
  the specialized side (`80_printf_star_fields`).
- **Fixtures pin both sides**: `19_printf_literal` is the specialized path
  (four literal sites including `%%` and literal braces; zero
  `__sh_printf`, identical output), `20_printf_dynamic` is the fallback (a
  run-time-assembled format must keep *and call* the interpreter, so an
  over-eager specialization fails the gate instead of changing output).
  `rust_fuzz` renders every class (`%%`, a literal brace, `%d`, a run-time
  format), so the classification is exercised on scripts nobody hand-wrote.
  Two real bugs fell out of making the rule explicit: a slotless literal
  format with an empty argument list used to fall back (`printf '100%%'`
  shipped the interpreter), and a literal brace in a format produced an
  invalid `format!` string.
- **No `echo -e` means no `esc` parameter**: the two-argument
  `print_words_noesc` helper is emitted and `drop_esc_arg` removes the
  literal `false` from every call site. `07_redirect` used to pass
  `, true, false` to a helper that did `let _ = esc;`; it now emits
  `__sh_print_words(&[&["done"]], true)` — the one remaining bool is `nl`
  (the trailing-newline flag), NOT `esc` — against
  `fn __sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl: bool)`. The comment
  the emitted helper carries ("no unescape arm and no `__sh_echo_esc`
  dependency, and no argument to pass for one") is therefore true of the
  code around it: the fixture contains no `__sh_echo_esc` reference outside
  that comment, and it ships no `__sh_printf` either.
- Generated code carries no bare `.unwrap()` and no blanket `#[allow(...)]`
  for the codegen-noise lints (`dead_code`, `non_upper_case_globals`,
  `unused_variables`/`_parameters`/`_imports`, `unused_mut`, needless
  borrows). Measured on the journal fixtures: `#[allow(` 9 → 0,
  `non_upper_case_globals` 8 → 0, `dead_code` 1 → 0, `.unwrap()` 2 → 0,
  `.expect(`/`panic!`/`unreachable!` 0 → 0, emitted lines 553 → 547. The
  *decided dispositions*:
  - Unpromoted variables are **store keys, not statics** — `__sh_v_s("COUNT")`
    takes the shell name as a string literal, so there is no `static`
    identifier that could need `non_upper_case_globals` and no per-name
    declaration at all. A promoted local keeps the shell spelling (one name →
    one storage class, which the post-render leak guard and `-Oz` golf rely
    on); the store key is derived in one place (`tls`), so every accessor and
    the body agree.
  - A poisoned lock still yields its data
    (`unwrap_or_else(std::sync::PoisonError::into_inner)` — the same hand-back
    as a path rather than a closure), the capture slot defaults to the
    empty buffer, and a non-hex digit reads as 0 (`unwrap_policy`).
  - The two remaining panicking shapes are gone by construction:
    `split_first` uses `let Some(..) = .. else { .. }` (the compiler sees the
    empty case, so there is nothing to unwrap), and an unopenable redirect
    target is `.or_else(|_| File::open("/dev/null")).ok()` — an unset sink
    discards the same bytes `/dev/null` would, and cannot abort. The sink
    detectors key on the set prefix, not on `Some(`, so the panic-free shape
    cannot be mistaken for "no sink".
  - `clippy::print_literal`/`print_with_newline`: a folded constant echo of a
    lone string literal prints the literal as its own format string
    (`println!("done")`, or `print!` when it ends in a newline) instead of
    `println!("{}", "done")`; a literal containing `{`/`}` keeps the
    placeholder form.
  - Indexing inside the helpers is guarded by construction: every
    `p[i]`/`bytes[i]` is inside a `while i < len` loop or preceded by an
    explicit `i < len` test on the same expression, and slice boundaries come
    from `char_indices`/`is_ascii_*` checks, so no helper can panic on a
    boundary or an index.
- A store whose value nobody reads is **dropped, not allowed**. This is ONE
  decision point, `drop_dead_local_stores` in `src/rust_backend.rs`; it
  replaces the old `local_dead_init` analysis and the
  `#[allow(unused_assignments)]` it emitted. A plain shell assignment has no
  observable effect, so the faithful translation of `x=1; x=$((x << 63))` with
  no reader is no store at all, and `x=1; x=2; echo $x` is `let x = 2;`
  (`unused_variables`/`unused_mut` go the same way: the binding disappears and
  `mut` is stripped). The right-hand side is dropped only when it is provably
  pure — a whitelist, so an unknown call keeps the work as `let _ = …;`. Rules
  are gated to the function that owns the promoted name (a helper's own
  short-name local is never rewritten), aggregate bindings (`[1, 2, 3]`,
  `vec![…]`) are skipped whole because bash mutates them through indexed
  stores a text pass cannot model, and the unused-helper/static prunes re-run
  because a dropped store can orphan the helper it was the only caller of.
- ONE `#[allow]` shape remains emittable but never fires on the fixtures
  (census 0), recorded at its emission site: `non_snake_case` for a promoted
  local whose shell name has an uppercase letter (the local keeps the shell
  spelling so one name maps to one storage class). `unused_assignments` is no
  longer in that list: nothing allows it, the dead store is dropped.
- Every word list (the `__sh_print_words` argument, `__sh_wq`,
  `__sh_split_ifs`, `__sh_lines`, `__sh_read_fields`, `__sh_glob`,
  `__sh_brace`, `__sh_aindex`, `__sh_printf`'s arguments) and the text-array
  store carry `Word = std::borrow::Cow<'static, str>`, emitted once in the
  prelude and pruned when unused; a runtime word is adopted from the `String`
  it already built. The alias is what lets one call site hold both a bare
  `&str` element and an owned `String` element.
- Word vectors are BORROWED wherever they can be. `borrow_word_vecs` in
  `src/rust_backend.rs` is the one documented decision point, and it sorts
  every construction site by its elements: all-literal →
  `&'static [&'static str]` (`__sh_print_words(&[&["done"]], true)`),
  literal + runtime → `&'static [Word]` with the literals `Cow::Borrowed`
  (`__sh_print_words::<Word>(&[&["a".into(), x]], false)`, the turbofish
  pinning `W` because `.into()` is ambiguous across `AsRef<str>`), all-runtime
  → the same `&[Word]` (`.as_slice()` when the word list is a `Vec` local).
  The read-only helpers take that shape and never allocate a `Vec` per list:
  `__sh_print_words<W: AsRef<str>>(ws: &[&[W]], nl)`, its no-`-e` twin, and
  `__sh_pipe<W: AsRef<str>>(stages: &[&[W]], …)`. Two helpers own their input
  on purpose and are declared at that same point: `__sh_v_set_w(name, v:
  Vec<Word>)` (the store keeps the vector as the array payload) and
  `__sh_cat(ws: &[Vec<Word>]) -> Vec<Word>` (it returns an owned word). A
  literal in a word list must never be a `String`: `"100%\n".to_string()
  .into()` was an allocation discarded immediately, and the pass emits
  `"100%\n".into()`. Measured over the 22 fixtures: `.to_string()` **110 → 92**
  (the rest is the store's own text and helpers that return `String`),
  `vec![` word groups **72 → 20** (all 20 at the two owning helpers), 62 call
  sites on the borrowed form (`wvb` in the census).
- The same borrowing rule now reaches the three construction sites that still
  built an owned `String` from a literal, each behind its own proof:
  * a constant-length text array whose every element is a plain literal and
    whose ONLY write is the declaration homes as `[&'static str; N]`
    (`all_str_literal_arrays` in `src/rust_backend.rs`, the twin of
    `all_int_literal_arrays`): `let arr = ["one", "two", "three"];`, with
    element reads emitted as the bare `&str` (`arr[0]`, and the negative-index
    form without its `.to_string()`). Any second write, or an element that is
    not a literal, keeps the `[String; N]`/store form.
  * a `case` subject that is a literal stays a `&'static str` temp
    (`let __sh_case0 = "alpha";`): the temp exists only so the arms share one
    value, and each arm passes it as `dg` (a `&str`, not `&dg` — the reference
    would be `clippy::needless_borrow`).
  * a literal written into a WORD array element is handed over as the literal:
    the element type is `Word` (`Cow<'static, str>`), so `b[i] = "B".into()`
    is `Word::Borrowed` where `"B".to_string()…into()` was `Word::Owned` —
    one allocation per such write, gone.
  Measured: `ltos` (`.to_string()` on a literal) **14 → 9** and `tos` **168 →
  163** over the 74 fixtures, `wvb` 246 and `vtbl` 0 unchanged. The nine that
  remain are shapes a borrow cannot serve and are listed at `LIT_TOS_MAX`:
  an owned-`String` parameter, a seed that is mutated later, one arm of a
  ternary whose other arm is owned, a `BTreeMap<String, String>` key, and a
  promoted local read as a number.
- Numbers stay numbers. A value the source compares or does arithmetic with
  is carried as `i64` in the emitted program: a numeric-comparison operand
  (`[ "$c" -gt 0 ]`, `-eq … -ge`) resolves to the number when its home is
  already `i64` (`TestParser::operand_numeric`), instead of being stringified
  into `c.to_string().trim().parse::<i64>()`. `read_num_of_str` parses a text
  home *inside* the borrow (no `borrow().clone()` copy) or in place for a
  promoted `String` local. The remaining text→number conversions are
  semantic, not detours: an element of a text array read by `$((sum + x))`
  (`05_array`), and the `RefCell<String>` home of an `export`-poisoned name
  (`15_export_poison`) — `export` reaches the name as a string, so there is no
  `i64` to carry. `__sh_atoi` is not emitted by the shell renderer at all
  (census 0), and `borrow().len() as i64` is the array length read, already
  numeric.
- The gate for all of this is `cargo run --bin rust_fixtures -- --check`
  (stale check; the **render mirror** — the real `shir_render --target rust`
  binary, built and run by the harness, must reproduce every fixture
  byte-for-byte or the gate names the fixture and the first differing line;
  `rustc -D warnings` in debug *and* `-O`; behaviour vs `bash` in both
  profiles; **clippy `-D warnings` in debug *and* `-O`**, which must be
  EMPTY — the invocation is `-W clippy::pedantic -A <UNAVOIDABLE_PEDANTIC>
  -D warnings`, so a PEDANTIC finding is a hard failure, and `rust_fuzz` runs
  the same check over every generated program in both profiles (a
  `clippy_fail` is a failure, never "the metric's job"); and the **idiom
  metric**: every `clippy::*` diagnostic the `pedantic` group raises over the
  generated program, counted by lint name and ratcheted against the measured
  `IDIOM_BASELINE` — **5 findings in ONE family** on this tree, and a family
  that grows or is not in the baseline fails the gate and prints every
  `fixture:line: message`. Two lints are suppressed — `clippy::too_many_lines`
  (an emitted `fn` is as long as the script) and
  `clippy::many_single_char_names` (the bindings are the SCRIPT'S variable
  names: five one-character variables make five single-character bindings, and
  renaming them would rename the user's variables in the output) — and both
  decisions are recorded once, in
  `rust_backend::UNAVOIDABLE_PEDANTIC`: an emitted `fn` is as long as the
  script it came from (`22_vars_store`'s `main` is 332 lines, the ERE matcher
  142, `__sh_printf` 109), and shortening it needs a body-chunking emission
  architecture (per-block functions with an explicit continuation) that
  `let` scoping, `break`/`return` targets, `'unwind` blocks and redirect
  guards would not survive. Nothing else is `-A`'d, no `#[allow(` is
  emitted, and the metric still counts that lint. Nothing is a hand-written pattern
  list, so an idiom nobody classified is measured by the same number:
  `clippy::bool_to_int_with_if` (43) and
  `clippy::redundant_closure_for_method_calls` (118) only appeared when the
  metric was made clippy-derived, and fixing them in the emitter —
  `i32::from(cond)` for every `if cond { 1 } else { 0 }` status write, method
  paths instead of `|e| e.into_inner()` / `|x| x.to_string()` closures — took
  the score 243 → 82, and the `inline_format_args` pass (a bare identifier
  moves into its `{}` placeholder) took `uninlined_format_args` 26 → 10, so the
  tree measured 66 at that point. The hard gate then drove the remaining
  thirteen families to zero in the emitter: a long literal is emitted
  `2_000_000_000`, a spawn becomes `let Ok(mut ch) = c.spawn() else { … }`,
  `map_or(1, …)` replaces `map(…).unwrap_or(1)`, the loop status store is
  `if ran { last } else { 0 }`, a non-empty test is the named predicate
  `__sh_nonempty`, `write!` replaces `push_str(&format!(…))`,
  `__sh_v_set_s` takes `impl Into<String>`, helper bindings are named rather
  than single letters, and `i64::try_from(…)` replaces the `as i64`/`as usize`
  casts. The metric also caught a real defect on the way: `inline_format_args`
  treated the CHAR literal `'"'` in an emitted escape helper as the start of a
  string and silently stopped inlining everything after that line. The targeted
  assertions survive as hard failures — zero `#[allow(`, zero
  `.unwrap()`/`.expect(`/`panic!`/`unreachable!`, zero per-variable store
  static) plus the
  differential net `cargo run --release --bin rust_fuzz` (seeded; **320**
  generated programs by default — 8 seeds x 36 — measured at 9m48s on the
  committed tree, see §5.2e for the seed policy and the report format; each run
  under `bash` and under the rendered+compiled Rust in
  BOTH a debug and a `-O` build, comparing stdout, stderr and the exit status,
  and **linted at the fixture gate's strictness** — a pedantic finding is a
  `CLIPPY-FAIL` counted in `clippy_fail`, so the net cannot disagree with the
  gate about idiomaticity. It found ten families the fixtures never showed:
  `nonminimal_bool` (`if !(i < len)`), `blocks_in_conditions` (a command
  lowered to a block in a condition), `cmp_owned`, `useless_format`, the
  literal-in-`{}` family, `needless_bool`, `needless_else`,
  `items_after_statements`, `unnecessary_to_owned` and `unnecessary_flatten`.
  The fixture path fixes those with `cond_hoisted` (a block condition becomes
  `let __sh_ok = { … };`), two textual format passes
  (`unformat_single_slot`, `fold_literal_format_args`) and the `case`
  catch-all check that keeps a dead `else { }` out of the output;
  `--script` replays a minimized case and the summary line reports
  seed/programs/divergences). Its grammar includes a capture glued to literal
  text in one unquoted word (`x=$(cmd)z`, `x=z$(cmd)`, `x=$(cmd)-$(cmd)`) —
  the shape whose parsing dropped the literal until `append_plain_text` /
  `merge_expansion_into_word` learned to turn any single-expansion word into
  interpolation parts. It also generates **pipelines** (an all-external
  multi-stage chain, a `builtin | external…` chain, a chain into `$()` and into
  a word, and the one redirection-stage fallback), **shell output
  interleaved with a child's inherited fd 1**, which is the shape that keeps
  the flush discipline honest, and a **refused readonly write** (`readonly
  R="$b"`, then `R="$b-x"` at top level and again inside a function body, an
  `if` body, a `for` body and a subshell, plus `unset R` in a body, compared
  including stderr, with argv[0] aligned to bash's `$0`). Clippy is a
  required check, not an optional extra: if the component is missing the gate
  prints `HARD GAP: clippy did not run` and exits non-zero. It already pays
  for itself — `clippy::print_with_newline`, `clippy::format_in_format_args`
  and `clippy::useless_vec` were all live in the emitted code and are now
  fixed in the emitter (`println!("x")` instead of `print!("x\n")`, one
  `format!` instead of a nested pair, `&[a, b]` instead of `&vec![a, b]`).
  The nested-pair family has two members and both are closed: the print-macro
  form (`println!("{}", format!(..))`) and the `%s`-slot form, where an
  INTERPOLATED argument (`printf '%s\n' "p=$((2 + 2))"`, `"q=$b"`,
  `"r=${b}x"`) used to nest its own `format!` inside the template. The slot
  assembly now splices the argument's format into the template literal
  (`format!("p={}\n", x)`), and `(( expr ))` no longer parenthesizes its `let`
  initializer (`clippy::unused_parens` was a hard build failure there).
  `75_arith_command` and `76_printf_interp_arg` are the fixtures that keep both
  shapes linted in debug and `-O` on every gate run.

#### 5.2c-bis The gate thresholds, with direction

The census mixes two directions. `wvb` (`word_borrowed`, word lists emitted as
`&[&[…]]`) is a shape that SHOULD exist, so its pinned value is a MINIMUM;
`tos` (`.to_string()` call sites) is a badness count, so its pinned value is a
MAXIMUM. Both are enforced in `rust_fixtures` (`WBV_MIN`, `TOS_MAX`) at the
pinned numbers, and the harness prints the direction next to the measurement:

| threshold | pinned | direction | measured | verdict |
|---|---|---|---|---|
| `wvb` | `>= 62` | minimum | 62 | satisfied |
| `tos` | `<= 92` | maximum | 85 | satisfied (a tightening, not a lowered floor) |
| idiom findings | `<= 5` (from `<= 66`) | maximum | 5 | satisfied |
| `#[allow(` / `.unwrap()` / panic macros / per-variable statics in emitted text | `0` | maximum | 0 | satisfied |
| render mirror | `22/22` | equality | 22/22 | satisfied |
| fuzz `diverged`/`render_fail`/`rustc_fail`/`clippy_fail` | `0` | maximum | 0 on the full 320-program gate (plus 23 replayed regressions) | satisfied |
| NEEDS-CRATE | `1` (`08_bigint`) | equality | 1 | satisfied |

**`tos` is an UPPER bound.** It counts `.to_string()` call sites — each one an
owned `String` a literal never needed — so lower is better, the pinned `92` is
a MAXIMUM, and the measured `85` is a tightening seven under that bound, not a
lowered floor. `TOS_MAX` stays pinned at 92, and the harness prints
`pinned <= 92   measured 85   satisfied` so the direction is read off the
output rather than remembered. `wvb` runs the other way: it counts word lists
emitted as `&[&[…]]`, a shape that should exist, so its pinned `62` is a
MINIMUM (`WBV_MIN`).

Threshold direction audit: `uninlined_format_args` fell `26 → 10`
(`eefa78035`), thirteen families reached zero and left `IDIOM_BASELINE`
(`c3a75d77d`) — every baseline change is downward. The metric run is still
`-W clippy::pedantic` with no `-A`, so the measurement is unchanged; the only
allow surface is `UNAVOIDABLE_PEDANTIC` (two lints, each with why it cannot be
fixed in emitted text and what it would take), passed only to the gate run.

Test-hygiene note (not renderer policy): one test verifies the PRODUCTION
`-Os` entry point by flipping the process global for its own render, which
under `cargo test`'s default parallel threads made concurrent renders observe
`-Os` — the parallel-suite flake. The fix is confined to test builds: in a
test build an explicit `size_opt_scope` answers in both directions, while the
non-test read stays `override OR global` exactly as before (the `#[cfg(test)]`
block is absent from a non-test build). A permanent production change to
`size_opt_enabled` would be a core-owner request per AGENTS.md, not a
backend edit.

### 5.2d Pipelines and stdout: the emitted program owns the process wiring

A pipeline used to be reconstructed as command text and handed to
`bash -c`. Every stage whose argv this renderer can spell is now spawned by
the emitted program itself and connected with real OS pipes (`__sh_pipe`):
`a | b`, a multi-stage chain, a stage with arguments/globs it expands, and a
chain feeding `$()` or a following word. Real pipes — not a byte buffer
between stages — are what keeps SIGPIPE working (`yes | head`), `__SH_PIPESTATUS`
gets one entry per stage, and `$?` stays the last stage's status, as in bash.

The fallback is kept for the shapes whose argv cannot be spelled at render
time, and the emitter names them: a stage carrying a redirection or heredoc, a
subshell or `&&`/`||` stage, an exec whose command word is not a plain literal
(`"$cmd" …` could name a builtin), and one carrying per-command env
assignments. Those still become one `bash -c` pipeline, because there the
shell text *is* the command. `21_pipeline_interleave` is the fixture that pins
both halves: `03_capture`, `cat … | tr … | wc -l`, `printf … | sort | head`
and pipeline-into-`$()` shapes render with no `bash -c`, while the
redirection-stage shape still does and still matches bash byte-for-byte.

Numeric type inference (POLICY: a value the renderer holds as an integer reaches
its use site as an integer). Three rules, all checked:

* **Writes.** A name whose EVERY write is an integer-valued expression
  (`$((…))`, `${#…}`, `${#a[@]}`, an integer literal, an element read of an
  integer array) is stored as `i64` (`collect_int_writes`); ONE write the
  renderer cannot prove numeric — `read`, `printf -v`, a capture, an array
  element write, a `for` variable, `unset` — disqualifies it and it stays
  TEXT, exactly what bash stores.
* **Coercion.** When a shell TEXT value is used as a number, there is ONE
  parser, `__sh_atoi`, and it implements bash's base-0 rule: blanks ignored,
  optional sign, `0x`/`0X` hex, a leading `0` octal, everything else decimal,
  an out-of-range decimal WRAPS (`max*10` is -10, `99999999999999999999` is
  7766279631452241919), and the empty string is 0. `printf '%d' 010` is 8, not
  10, which is what the old `parse::<i64>` answered. Every former hand-rolled
  `x.trim().parse::<i64>().unwrap_or(0)` — positional parameters, `$1` inside
  `$((…))`, captures, `*` widths and precisions, array elements — now calls
  `__sh_atoi`, so a text value coerces the same way wherever it is read.
  (Text bash rejects outright — `08`, `12abc` — is 0 here; bash prints
  "value too great for base" and abandons the command, the same documented
  class of divergence as the division-by-zero message in §13.)
* **No detour back.** A `%d`/`%i` slot whose argument is already an integer at
  render time hands the integer to `format!` (`format!("{}", i)` IS bash's
  `%d`), and the arith TEXT wrapper `{ let __v = (X).to_string(); if
  <ERR>.swap(…) { … } }` is re-read as the integer it was built from
  (`{ let __v = X; if <ERR>.swap(…) { 0i64 } else { __v } }`) instead of being
  parsed back with `__sh_atoi`.

The census `nrt` (`numeric_roundtrips` in `src/bin/rust_fixtures.rs`) counts
the detour families in PROGRAM text — `__sh_atoi(&{ let __v`, `__sh_atoi(&format!`,
a hand-rolled `trim().parse::<i64>()`, `to_string().len()`, `.len() as i64`,
`borrow().len()`, `__sh_len(&format!` — and is pinned at **0**, failing by
fixture name (`NUMSTR-ROUNDTRIP`) with the family it names. `ato` stays the
other half of the pair: `__sh_atoi` call SITES, pinned per fixture with the
reason each one is genuinely TEXT at run time (a store read, the interpreter's
`%d` arm, a `printf -v` key).

`84_numeric_end_to_end` is the fixture that proves the first rule end to end:
arithmetic, `${#…}` lengths, a comparison, a `%d` field and a loop accumulator,
with `ato = 1` (the `%d` of the length read from the store cell) and `nrt = 0`
in its emitted text. It also covers the sign boundary: `${#neg}` of `-42` is
3, not 2, both as a bare expansion and as a `%d` argument and an arithmetic
operand; the emitted `__sh_int_len(neg)` keeps the value an `i64` end to end,
with no formatting round trip. `85_numeric_text_coercion` is
the mirror: `012` (octal 10), `0x1f` (31), `" 7 "` (7), the empty value (0),
`-5`, `+9` and a wrapping `max * 10`, every one printed byte-for-byte as bash
does in both profiles, because the names stay TEXT and every numeric read goes
through `__sh_atoi`.

The `ato` census is exact, not a ceiling: the per-fixture pins sum to **60**,
and the corpus row is `==` (not `<=`), so a fixture that gains or loses an
`__sh_atoi` call fails by name (`ATOI-PIN`, `ATOI-ROUNDTRIP`) instead of
passing quietly.

Interleaving discipline (POLICY: flush before handing off inherited stdout, in
every profile). shell output goes out through `print!`/`println!` (Rust's
line-buffered stdout), so a child that inherits fd 1 is preceded by an explicit
flush — `printf 'pre-'` without a newline sits in the buffer, and without the
flush the child's bytes would come out first, which bash never does
(`printf x; /bin/echo y` is `xy`). The flush lives in `sh_rt`, not in generated
code, and today **eleven** spawn sites follow the rule: `__sh_capture`/
`__sh_capture_rc`, `__sh_pipe` (the stage that keeps fd 1), `__sh_run_argv`,
`__sh_ps_spawn`, `__sh_ps_ensure_fifo`'s `mkfifo`, `__sh_spawn`, `__sh_bg`,
`__sh_grepmatches`, `__sh_regex` and the two capture spawns. The exit path is
the same rule once more: `exit N` renders as `__sh_exit(N)`, which flushes and
then leaves the process — `printf 'G1:'; exit 3` must print `G1:` (bash writes
it before exiting; a lost buffer would print nothing). `__sh_exit` returns
`i32` on purpose: `std::process::exit` diverges, and a divergent statement
makes the emitted `fn main`'s epilogue `unreachable_code` under the gate's
`-D warnings`, so `exit` is spelled through a call that *types* as a value.

Two counters keep it from regressing silently. Per generated program,
`spawn_fns_without_flush` reports **`SPAWN-NO-FLUSH`** naming the helper that
spawns with no flush at all. Corpus-wide, `spawn_flush_sites` reads
`src/sh_rt.rs` itself and reports **`SPAWN-FLUSH`** naming the helper and its
line when a spawn site has no flush between the enclosing `fn` and the spawn
(so a flush moved *after* the spawn, or two spawns sharing one flush, fails
too); the site count is pinned exactly (`SH_RT_SPAWN_SITES`, 11), so a new
spawn has to be declared and ordered on purpose.

The fuzz net carries the same shape: shape 21 generates an UNTERMINATED
`printf '%s' "$b"` followed, half the time, by an external `cat` that inherits
fd 1 and then more output, so a byte-order regression shows up as a behaviour
divergence in both profiles rather than only in the fixture.

`70_stdout_order` is the fixture that pins all of it: a background child under
an unterminated print, a child before a print, a pipeline whose last stage
inherits fd 1 between two prints, a command substitution between two prints, a
child writing to stderr while the program holds stdout bytes, an EXTERNAL
command directly after an unterminated print with the shell printing between
the two children (`F1:`/`F2:`/`F3`), and an `exit` straight after an
unterminated print (`G1:`). Measured, not asserted: removing `__sh_bg`'s flush
prints the child's `bgline` FIRST — `bgline\nA1:A2\n…` against bash's
`A1:bgline\nA2\n…` — and the gate reports
`SPAWN-NO-FLUSH: __sh_bg …`, `SPAWN-FLUSH: sh_rt __sh_bg (line 2211) …` and the
row `DEBUG!=bash RELEASE!=bash`; restoring the flush makes it green again.

The widening also exposed a real bug in the emitter's own text passes: the
`pass-4` dead-status-store collapse removed the previous line whenever it held
a `__SH_RC.store(...)`, on the assumption that the payload was side-effect
free. It is not for `__SH_RC.store(__sh_pipe(…))` — collapsing it deleted the
pipeline itself. The collapse now requires a call-free payload
(`rc_store_payload_pure`).

### 5.2d2 Native idioms: the shell-out fallback is LAST, and now measurably empty

The backend's rule (the worktree policy, §2 of the agent guide) is that a
construct is TRANSLATED into the target language, and fork/exec of `bash` is a
last-resort fallback for what genuinely cannot be lowered — never a shortcut.
It is now a measured property, not a style note: `rust_fixtures` counts
`Command::new("bash")` in every emitted program against
`BASH_FALLBACK_MAX`, which is **0**, with an EMPTY exception list. A fixture
that routes a construct back through a shell fails the run by name.

The five sites that used to exist, and what each became:

| site | construct | lowering |
|---|---|---|
| `52_procsub_compound` (×2) | `__ps_tmp0=$(mktemp)`, `rm -f $__ps_tmp0` (the temp-file materialization of a process substitution whose consumer is compound) | static word-argv → `__sh_run_argv(&__sh_cat(&["mktemp"]))` / `(&["rm","-f",…])`, i.e. `Command::new("mktemp")` |
| `22_vars_store` | `trap 'TRAPPED=9' EXIT` | the body is PARSED at render time and registered as a nested `fn` that `__sh_run_traps` calls in the same store |
| `31_promote_trap` | `trap 'n=$n' EXIT` | same |
| `70_stdout_order` | `cat f.txt &` | `__sh_bg_argv(&__sh_cat(&["cat","f.txt"]))`: a real child of this program, same pid/`wait` bookkeeping, same flush-before-fork order |
| `70_stdout_order` | `cat no_such_file 2>&1` | `__sh_run_argv_err(…)`: `merge_err` DUPLEXES the child's fd 2 onto its fd 1 (one socket end for both when capturing, a dup of our own fd 1 when inherited), so the merged bytes keep bash's write order |

The seam is one helper. `__sh_exec(argv, input, merge_err, line)` is the single
direct-exec primitive: it carries the stdin buffer a stage pipe or `<<<`
supplies, bash's 127/126 diagnostic naming the source line, the redirect sink
`__SH_OUTFILE_TL`/`__SH_OUT` honours, and the `2>&1` dup above.
`__sh_run_argv`/`__sh_run_argv_err` are `__sh_exec` plus the `PIPESTATUS`
write; `__sh_bg_argv` is the fork form.

What still exists in `sh_rt` and when it is emitted (each is a documented
fallback, not a default):

* `__sh_run(cmd)` / `__sh_spawn(cmd, …)` — a shell STRING is still built for
  the shapes whose argv cannot be spelled at render time: a computed command
  word (`"$cmd" -x`), per-command environment (`FOO=1 cmd`), a command that
  turns out to be a builtin, and a pipeline stage that is not one argv. No
  fixture in the corpus reaches any of them now.
* `__sh_run_traps` no longer touches a shell at all: it calls the registered
  `fn()` handlers. A trap whose body does not PARSE (`trap "$x" EXIT`) is
  wrapped in a closure that spawns the text — the reference sits at the
  registration site in the program, so a program whose handlers all translate
  names no shell.

A `bash -c 'literal script'` in the SOURCE is NOT inlined, deliberately: a
`bash -c` child is a new shell whose environment view is exactly the exported
names, so re-running the literal inline would make `$GREETING` read a store
value the child cannot see (`22_vars_store` is that case — `export GREETING`
is why the child prints it). It is executed as the program the script named
(`__sh_run_argv(&["bash","-c",…])`), which names no `bash -c` string and
keeps the child's environment semantics; a `bash -c` whose script names no
variable at all could be inlined later without changing a byte.

### 5.2e The differential fuzz net (the safety net under the text passes)

Eight of the passes that make the emitted file idiomatic rewrite EMITTED TEXT
after it is rendered (`compound_assign`, `drop_single_use_clones`,
`drop_dead_literal_lets`, the `__sh_cat` flattening, the literal-`printf`
specialization, `drop_esc_arg`, the helper pruner). Several decide a rewrite by
classifying or counting identifiers in a string, which no hand-written fixture
can prove safe. The net compiles a generated program and runs it against
`bash` on the same bytes.

```
cargo run --release --bin rust_fuzz
```

That one command is the gate, and it runs two things in order:

1. the committed regressions in `fixtures/rust_fuzz_regressions/` — every
   program this net has ever proved divergent, replayed first, so a fixed bug
   can never quietly come back;
2. `DEFAULT_SEEDS = [1, 2, 3, 4, 6, 7, 8, 9]` × `DEFAULT_CASES = 40` = **320
   generated programs**;
3. the MUTATION check ([`mutation_check`]): the render is corrupted on purpose
   and the net must report it (see below).

**Seed policy.** The generator is a seeded LCG, and the program text is a pure
function of `(seed, case index)`: the same command produces the same 320
programs byte for byte on every run and on every machine, so a failure is
reproducible from one number. `--seed N` runs a single set, `--cases M` widens
it (`--seed 7 --cases 120`), and neither changes what a failure MEANS. Both
axes are free of wall-clock or environment input: no clock, no `$RANDOM`, no
directory listing.

**What is compared.** For each program, the file is rendered, compiled twice
(plain `rustc`, with debug assertions and overflow checks on, and `rustc -O`),
and linted twice with `clippy-driver` at the fixture gate's strictness
(`-W clippy::pedantic -A <UNAVOIDABLE_PEDANTIC> -D warnings`). Then the program
is executed three ways — `bash`, the debug build, the `-O` build — and stdout,
stderr, the exit status AND the files left in the working directory must all
match. A generated-code panic is a divergence by construction (it writes to
stderr and exits 101), which is how a resolved-to-plain-operator `+` that wraps
in bash but panics in debug is caught rather than excused.

**No silent skips.** The generator only draws shapes the renderer claims to
handle; a shape it cannot handle surfaces as `render_fail`/`rustc_fail`/
`clippy_fail`, which are FAILURES, not skips. Two further assertions make
silence impossible: `executed == generated` (a program generated and never run
is red), and a default run must generate all twenty-three [`SHAPES`] — a
generator change that stops covering a surface fails the gate by name instead
of passing quietly. Eleven of those shapes were added for the last three idiom
landings, because uniform random shell never draws them: an ALL-LITERAL word
vector, an ALL-DYNAMIC one, a MIXED literal+dynamic one, an empty word beside
an `IFS`-altered split, a variable read exactly ONCE, exactly TWICE, once on
each side of a BRANCH, a name that is a SUBSTRING of another (`wsub` inside
`wsubx`), an integer literal beside the same value arriving as run-time text,
a `*` printf width from a variable with both signs plus a computed format, and
a pipeline whose stages carry word lists (`wp.txt` into `cat | wc`, an
all-dynamic argv into `sort`, a redirect read back).

**The net must bite.** Passing is only evidence if a known-wrong program
fails, so every default run ends with the mutation check: two contained
corruptions of the RENDERED text, each modelling a real bug class of the
rewrites above —

| mutation | what a real bug of that class looks like | evidence |
|---|---|---|
| `swap-static-words` | the all-literal word vector emitted its words in the wrong order | `&["A", "B"]` → `&["", "A"]`-style swap under the first word list in the program body; caught at seed 1 case 0000 (`r=` empty where bash prints `r=6`) |
| `default-ifs` | the splitter used the default IFS although the script wrote `IFS` | `, &__sh_ifs()` → `, " \t\n"`; caught at seed 1 case 0012 |

Each mutation must FIRE on a generated program and produce a `Diverged` verdict
(not a compile error) judged against bash on the same script; the report prints
the corruption's name, the program and the seed, and the run exits nonzero if a
mutation goes unnoticed (`--mutate` runs just this check). The renderer is never
modified: the corruption is applied to the rendered text inside the harness, so
it cannot leak into the tree.

**What a divergence report contains.** The seed and case index (`seed 3 case
0007`), the program text, which profile diverged and both sides of the
comparison (exit status and the stdout/stderr diff), a one-line reproducer
(`cargo run --release --bin rust_fuzz -- --script <case.sh> --seed 3`), the
greedily minimised program that still fails, and the committed regression
fixture the case landed as
(`fixtures/rust_fuzz_regressions/seed3_case0007_<cause>.sh`), which replays on
every later run and in `cargo test --test fuzz_net`. The command exits nonzero
on any divergence.

**What it has found.** Widening the gate from 96 to 288 programs found a
compile break no fixture could: `drop_single_use_clones` decides by COUNTING
identifier occurrences, and `promoted_locals` is program-wide, so a program
local named `x` made the runtime helper's `|x| Word::Owned(x.clone())` look
like that local's last use. The pass dropped the clone and the emitted program
failed to compile (`Word::Owned` takes a `String`, the closure had a
`&String`). The pass now refuses any rewrite inside a `__sh_*` runtime helper,
where the name can never be the program's binding. Both cases (seed 4 case
0015, seed 7 case 0031) are committed regressions in
`fixtures/rust_fuzz_regressions/` and replay on every run.

**What the new shapes found.** The empty-word/IFS arm diverged immediately:
`IFS=:` was IGNORED — `for w in $q` with `q="a:b::c"` printed one word, because
every split site baked `" \t\n"` in at render time. That was a real bug in the
runtime helpers, so it is FIXED rather than exempted: a program that can write
`IFS` now splits through `__sh_ifs()` (which reads the store: an unset `IFS` is
the default three characters, an empty one disables splitting), `IFS` is on the
promotion poison list (a `let`-bound `IFS` would be invisible to the splitter),
and a program that never writes `IFS` keeps the render-time literal so it does
not ship the store for the splitter. `__sh_read_fields` uses the same run-time
separator, so `read` and `$x` agree.

**Measured cost** on the committed tree (release binary already built,
2026-12-01): **9m48s** for the 288 programs (**~11 min** for the 320 of the
current gate, plus ~25 s for the mutation check). The three counters
below the summary (`readonly_case`, `overflow_case`, `dead_case`) are printed
for visibility and deliberately not pinned; the twelve [`SHAPES`] counts are
gated on presence only, because an exact pin would fire on every grammar edit
while a shape that disappears is still caught by name.

### 5.3 Hygiene + hoisting
Rust keywords: `fn/let/mut/if/else/while/for/loop/match/struct/enum/
impl/trait/return/...` — A6 extends the hygiene pass. Rust also has
**raw identifiers** (`r#if`) — a second, non-renaming escape. Hoisting:
Rust requires declarations before use ✓ — the hoisting guarantee is
required; the borrow checker makes the loop-var scoping natural (loop
bindings are block-scoped).

### 5.4 Statement vs expression
Rust HAS closures ✓ AND expression statements ✓ — blocks are expressions
in Rust (`{ ... }` yields a value) — expression-position commands map
*cleanly* (the IR's `Arrow`-in-expression → a Rust block or closure).
Rust is the *cleanest* for this — no helper-function workaround needed.

### 5.5 Control flow
Native `break`/`continue`/`return` ✓ (labeled loops ✓ — the
RETURN-out-of-captured-context maps to labeled break or the signal
register; Rust's `'label: loop` is idiomatic). The loop sync tag → Rust
is always-sync (no async needed unless a capture requires it — and
Rust's async is `async`/`await` with a runtime like tokio — opt-in).

## 6. The `sh2.*` namespace as data (A4)

The 39-callee spec → the runtime crate's `pub fn` surface (generated
from the spec). The spec's Rust form is the *canonical* one (the core
already uses these names in `sh2_call`).

## 7. The runtime port

| sh2.* family | Rust implementation |
|---|---|
| `exec`/`pipeline`/`redirect`/`capture`/`subshell`/`background` | `std::process::Command` + real OS pipes: a pipeline the renderer can spell is spawned stage by stage in the emitted program itself (`__sh_pipe`, no `bash -c`), the rest keep the shell-text fallback |
| `builtin` | a table of ~30 functions |
| `getVar`/`setVar`/`setArray`/... | a `HashMap` store behind a `RefCell`/`Mutex` (single-threaded: `RefCell` — same as sh2runtime's map) |
| `param`/`caseMatch`/`test` | `regex`/`globset` crates + a test parser |
| `arith`/`arithEval`/`idiv`/`imod` | `i64` through the `wrapping_*` helpers of §5.2 (bash's 64-bit wrap in every profile) |
| `bc*` | the SHARED wasm module (a Rust runtime loads `bcwasm.wasm` via `wasmtime`/`wasmer` — or compiles the same `number.rs` in — it's the same crate!) |
| `fs.*` | `std::fs` |
| `positional`/`lastExit`/`functions.set`/`shoptState.set` | module-level statics |

## 8. Ask list

A1–A7 (shared) + Rust-specific:
- **R1**: the arith contract must say *which* overflow semantics the
  target owes. For Rust the answer is bash's: signed 64-bit two's-complement
  wrap in every build profile (§5.2), so the emitted code calls the
  `wrapping_*` helpers rather than the plain operators — a release build
  would agree either way, but a debug build panics where bash wraps, and a
  generated program must not change meaning with the profile it is built in.
- **R2**: A6's hygiene list includes Rust's keywords; the raw-identifier
  escape (`r#name`) is the preferred fix.
- **R3**: the A1 serializer (`shir_to_shir_json`) is *the* Rust
  implementation of the cross-backend contract — Rust owns it.

## 9. Honesty

- Easy: in-process consumption (no JSON), native arithmetic, closures +
  expression-statements (the cleanest expression-position story),
  wasm-native, the same language as the core.
- Hard: the borrow checker's lifetime discipline for the store (a
  `RefCell`-wrapped map with careful borrow scopes); compile times;
  keeping emitted *shape* idiomatic (dead `__SH_RET` stores, single-use
  `.clone()`, `println!("{}", format!(..))`) — the `idiom_peephole` pass
  plus the checked-in fixtures in `fixtures/rust_idiom/` are the guard
  against that regressing.
- The wasm angle: a Rust backend's runtime can compile to
  `wasm32-unknown-unknown` and *be* a module in the shared registry —
  the strongest wasm story of the static backends.

## 10. Relationship to the other backends

The reference static backend — Zig's sibling (same native semantics,
comptime→types), C's successor (safety + the same POSIX model), and the
author of the A1 serializer every other backend consumes. The wasm
registry (Plan 12) is shared with JS/Zig/Lua/Java.

## 11. CORE REQUEST: per-statement line markup is dropped after a pipeline

Found by the differential net (`rust_fuzz`), not by a fixture. A program that
combines a **multi-stage pipeline whose stages read files** with a later
`readonly` write loses its per-statement line markup from the pipeline on, so
the Rust backend cannot name the offending line the way bash does:

```sh
b="seed"
readonly R="$b"
printf '%s\n' "$b" > pa.txt
printf '%s\n' zz "$b" > pb.txt
cat pa.txt pb.txt | tr a-z A-Z | wc -l
R="main"
echo "r=$R rc=$?"
rn() { R="$b-y"; echo "rn-after"; }
rn
echo "rn=$R rc=$?"
```

bash names lines 13/16; the emitter renders the function-body write with the
line of an EARLIER statement because `IrProgram::stmt_line_seq` is zeroed from
the pipeline onward (`[1,2,3,4,5,6,7,7,8,8,0,0,0,38,0,…]`). The re-key in
`ast_to_ir_with_lines` pairs the lowering's post-order record with the lowered
tree by STATEMENT EQUALITY; the pipeline's rewritten statement/children do not
match their pre-images, the cursor desynchronises, and every later statement
gets 0 (or, worse, a line belonging to another statement).

Backend side, done here: a statement with no markup now renders with `cur_line`
CLEARED, so a refusal inside it prints the bare `<prog>:` prefix instead of a
different statement's line (the contract the code already documented).

What the core needs: a per-statement line that survives a rewrite — either a
line field on `IrStmt` (so transforms carry it), or re-keying that does not
depend on structural equality (e.g. keeping a `(pre_stmt_id, line)` table and
giving synthesized statements their parent's line). Until then, a program of
this shape prints the line without the `line N:` part where bash prints it, and
the fuzz net's grammar does not generate the combination (a `readonly` refusal
after a file-reading multi-stage pipeline), because it is the front end's
statement identity that is missing, not the backend's rendering.

## 12. BUG: an array-element write is dropped before another write to it

Two consecutive writes to the SAME element lose the first one, even when the
second READS the element (or a variable read from it). Minimal reproducer:

```sh
arr[0]=7
arr[0]=$((arr[0] + 1))
echo "${arr[0]}"
```

bash prints `8`; the emitted program prints `1`, because the seed store never
appears in the generated Rust — with an `echo` between the two writes it does.
Same for a large seed (`arr[0]=9223372036854775807`) and for a second array, so
it is the statement pair, not the value. This is a dropped store, i.e. a
correctness bug in an emitted-text rewrite, and it predates the arithmetic work
(the overflow fixture hit it while forcing an array accumulator and was shaped
around it: `67_arith_overflow` reads the seed before the accumulating write).

The differential net does not cover it because no arm writes the same element
twice; adding one would make `rust_fuzz` report a divergence, so it is recorded
here instead of being asserted.

## 13. BUG: division by zero inside a quoted expansion prints a value where bash prints none

```sh
echo "div=$((1 / 0))"
echo after
```

bash writes `…: 1 / 0: division by 0 (error token is "0")` to stderr, abandons
THAT command (so no `div=` line appears), continues with `after`, and exits 0.
The emitted program prints `div=0` and no message, and leaves `$?` at 0.

Measured, the substitution is not one arm but THREE consumers of the single
`__SH_ARITH_ERR` bit: number formatting (`echo "div={}"`) ignores the flag and
prints the raw 0; the string boundary swaps it and substitutes `String::new()`
(a blank argument where bash prints nothing); the assignment path maps it to
`0`. Because the flag is global, an unconsumed one also blanks the NEXT
string-boundary expansion in an unrelated command, which is a second, quieter
divergence. `ZERO.md` at the root of this worktree documents the whole thing —
bash's `DISCARD`-the-top-level-command semantics, the emitted code for each
shape, why a value-returning helper cannot express an abort, and the four
pieces that would close it.

Recorded rather than fixed: the overflow fixture covers every wrap shape and
deliberately leaves div-by-zero out (`67_arith_overflow` says so in place), and
`src/fuzz_net.rs`'s `KNOWN_GAPS` holds an asserted entry for it.

## 14. BUG: `${#x}` and `$#` contribute 0 inside arithmetic

Inside a `$(( ))`, a length does not resolve to the count:

```sh
s=hello
echo "len=$(( ${#s} + 1 ))"     # bash prints len=6; the emitted program prints len=1
set -- a b c
echo "params=$(( $# - 1 ))"     # bash prints params=2; the emitted program prints "params="
```

`${#s}` as a WORD is correct (`__sh_len`), and `${#arr[@]}` in arithmetic is
correct too (`count=6` matched) — it is the `${#name}`/`$#` forms inside the
arithmetic parser that arrive as 0, and `$#` also trips the arithmetic-error
arm (empty result). Pre-existing and unrelated to the numeric-storage
conversion (`68_length_as_int` asserts the positional-slice path that DOES work
and says in place why the arithmetic forms are left out).

## 15. BUG: a literal `printf %d` argument emits `__sh_atoi(&"0x10")`

A literal argument to a `%d` conversion is folded, then still takes its
address, so the emitted text is `&&str`:

```sh
printf '[%d]\n' 0x10 7
```

emits `format!("[{}]\n", __sh_atoi(&"0x10"), __sh_atoi(&"7"))`, and
`clippy::needless_borrow` rejects that — an error under `-D warnings`, i.e. the
generated program does not compile. Output is correct (`[16]`, `[7]`) when the
lint is off. Pre-existing; the idiom metric already counts it
(`clippy::needless_borrow: 2, baseline 0`), and the fix belongs to the printf
specialization, which this item may not touch. `69_unwrap_arms` therefore feeds
its `%d` arguments through variables read from a pipe, which emits the correct
borrow.

## 16. BUG: arithmetic string coercion is decimal-only (`0x1f` reads as 0)

`__sh_atoi` (printf `%d`) accepts hex; the coercion of a *string variable*
inside `$(( ))` uses `.trim().parse::<i64>()`, which does not:

```sh
z=0x1f
echo $((z + 1))      # bash prints 32; the emitted program prints 1
```

Bash's arithmetic treats a leading `0x`/`0X` as hex and a leading `0` as octal
(`echo $((010))` prints 8), and supports `base#digits`. The emitted fallback is
the right *shape* (`unwrap_or(0)` — a non-number is 0, never a panic) but the
wrong *parser* for the radix forms. Pre-existing, unrelated to the abort policy
(it is a value question, not a panic question), so it is recorded rather than
fixed here.

## 17. BUG: a shell function taking a string argument emits `f(x.clone().into())`

A function that takes an argument and is called with a value that is already a
`String` emits a conversion to itself, and its parameter is taken by value:

```sh
label() { local tag=$1; printf '<%s>\n' "$tag"; }
out=$(printf 'inner\n')
label "$out"
```

emit:

```rust
label(out.clone().into());          // useless_conversion: `String` -> `String`
fn label(p0: String) { … }           // needless_pass_by_value: never consumed
```

`clippy` rejects both, so any generated program whose function takes a string
argument fails the `-D warnings` build — i.e. this is a hard failure, not just
an idiom. It surfaced while building `71_idiom_census` (the metric named both
findings by fixture and line) and is FIXED by the promotion slice:

* the call site no longer converts a word to its own type — `owned_word` drops
  the `.into()` a rendered word already carries, so the argument is the owned
  `String` itself (`label(out)`), not `label(out.clone().into())`;
* a `local tag="$1"` COPIES the positional into a local, and that copy now
  moves the owned parameter (`let tag = p0;`) instead of re-stringifying it
  (`let tag = (p0).to_string()`), which is what the `needless_pass_by_value`
  finding was about — the parameter is consumed by the binding.

`74_param_str` is the fixture (both lint families at zero on it). One shape is
still owned by the parameter and not yet clean: an UNQUOTED `local tag=$1`
renders the copy as a `String` materialization, so the parameter is only read
and `clippy::needless_pass_by_value` can still fire there. Moving the parameter
in that case needs proof that no later `$1` read in the body would then be a
use-after-move — a decision for the slice that owns positional lowering, so it
is recorded rather than guessed.
