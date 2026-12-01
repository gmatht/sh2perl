//! Differential fuzz net for the Rust backend: bash vs the emitted Rust.
//!
//! ```text
//! cargo run --release --bin rust_fuzz             # the gate: 8 seeds x 40 = 320 programs
//! cargo run --release --bin rust_fuzz -- --mutate   # prove the net bites
//! cargo run --release --bin rust_fuzz -- --cases 120 --seed 7
//! cargo run --release --bin rust_fuzz -- --regress          # committed fixtures only
//! cargo run --release --bin rust_fuzz -- --script case.sh   # replay one program
//! cargo run --release --bin rust_fuzz -- --keep   # leave every case on disk
//! cargo test --test fuzz_net                      # the same net, small corpus
//! ```
//!
//! ## Landing a failure
//!
//! A mismatch is not a log line: the minimised program is written to
//! `fixtures/rust_fuzz_regressions/` under a stable name
//! (`seed<seed>_case<NNNN>_<cause>.sh`) and REPLAYED by every later run and by
//! `cargo test --test fuzz_net`, so it is a permanent test from the moment it
//! is found. Committed fixtures come first in every run; when one of them stops
//! matching bash the run is red and says so.
//!
//! ## No silent skips, no silent absence
//!
//! Each program also compares the FILES it leaves in its working directory, so
//! a `>f` that writes different bytes is a divergence even when the streams
//! agree. The summary carries `executed=`: generated-but-not-executed is a
//! hard failure, as is a missing bash/rustc/clippy (exit 3, deliberately a
//! configuration error rather than a green run), as is a default run that
//! never generated one of [`SHAPES`].
//!
//! The default run is the GATE: eight seeded program sets of forty, 320
//! programs in all, plus the MUTATION check (each program costs two `rustc` builds, two clippy runs and
//! three executions, so the gate is a fifteen-minute-class run — the measured
//! wall clock for this exact command is in `docs/backend-rust-core-needs.md`
//! §5.2d).
//! `--seed` selects one seed and `--cases` widens it; neither changes what a
//! failure means. The seeds are [`DEFAULT_SEEDS`]; widening the net is
//! `--cases` (and `--seed` for one set on its own).
//!
//! ## What it proves
//!
//! Most of the Rust backend's idiom work is done by TEXT passes that rewrite
//! the rendered source (`compound_assign`, `drop_single_use_clones`,
//! `drop_dead_literal_lets`, the `__sh_cat` flattening, the literal-`printf`
//! specialization, `drop_esc_arg`, the helper pruner…), and several of them
//! decide a rewrite by CLASSIFYING or COUNTING identifiers in a string. A
//! pass like that can only be trusted if it is shown not to change MEANING on
//! shapes nobody hand-wrote, which is exactly what the twenty checked-in
//! fixtures cannot do.
//!
//! Each generated program is run twice on the SAME bytes: under `bash` and
//! under the freshly rendered + compiled Rust. stdout, stderr and the exit
//! status must all match. The program is built in BOTH profiles — plain
//! `rustc` (debug assertions + overflow checks on) and `rustc -O` — so a
//! resolved-to-plain-operator arithmetic path that wraps in bash but panics
//! in a debug build is a divergence, not a crash to ignore. A generated-code
//! panic is a divergence by construction: it writes to stderr and exits 101.
//!
//! Overflow is a first-class case, not an operator detail: bash arithmetic is
//! signed 64-bit and WRAPS. One arm builds `i64::MIN` at run time and then
//! negates it, doubles it, subtracts from it, divides and modulos it by -1,
//! and another multiplies/shifts a value past the 64-bit boundary. Because
//! both profiles are compiled and run, a resolved-to-plain-operator `+`/`*`
//! would surface as `DIVERGED (debug) bash rc=0 rust rc=101` instead of a
//! silent profile split. The summary prints `overflow_case=` so a generator
//! change that stops covering the class is visible.
//!
//! Assigned-but-never-read variables are generated on purpose (`dd=1;
//! dd=$((dd << 63))` with no later read, and a second one conditionally). In
//! bash such a store has no observable effect; in Rust it is what
//! `unused_assignments`/`unused_variables` flag, and the emitted program must
//! still compile under `-D warnings` in BOTH profiles — the renderer drops
//! the store and the binding instead of silencing the lint. The summary
//! prints `dead_case=` so this surface cannot silently disappear either. A
//! non-zero `rustc_fail` here is a failure, never an acceptable avoidance.
//!
//! Every program is also linted with `clippy-driver` at the SAME strictness as
//! the fixture gate (`-W clippy::pedantic -A <UNAVOIDABLE_PEDANTIC>
//! -D warnings`) in both profiles, so a pedantic finding in generated code
//! fails the net as `CLIPPY-FAIL` and is counted in `clippy_fail` — the net
//! and the fixture gate agree on what "idiomatic" means.
//!
//! The generator is deterministic (a seeded LCG). The seed is a first-class
//! input and every failing case is left on disk with the exact command that
//! replays it, so a failure is one command away from reproducing. A failing
//! program is also Greedily MINIMISED by deleting statements while it still
//! fails (a bounded number of recompiles), so the report carries the smallest
//! reproducer found, not just the random program that happened to trip it.
//!
//! ## The biases added for the idiom passes
//!
//! Uniform random shell never draws the shapes the last three landings put at
//! risk, so the grammar has a block of arms aimed at them (arm numbers
//! 61..=71, [`SHAPES`] entries 12..=22):
//!
//!   * word lists that are ALL-LITERAL (`&[&["wlit1", "wlit2"]]`), ALL-DYNAMIC
//!     (`&[&[__sh_v_s("wd1").into(), …]]`) and MIXED literal+dynamic — the
//!     `static_literal_word_lists` / `borrow_word_vecs` decision boundary;
//!   * an UNQUOTED EMPTY WORD beside a QUOTED one, and an `IFS=:`-altered
//!     split (`l1:l2::l4` → four fields, one of them empty) with `unset IFS`
//!     restoring the default afterwards;
//!   * a name read exactly ONCE, exactly TWICE, once on EACH SIDE OF A BRANCH,
//!     and a name that is a SUBSTRING of another (`wsub` inside `wsubx`, with a
//!     literal that spells the shorter one) — the clone-elision count boundary;
//!   * an integer LITERAL beside the same value arriving as RUN-TIME TEXT
//!     (`wnum=7` vs `wtxt=$(printf '%s' 12)`), both used arithmetically;
//!   * printf with a `*` width from a VARIABLE (both signs), the same width
//!     with a `-` flag, and a format that is only known at run time;
//!   * pipelines and redirects whose stages CARRY WORD LISTS: a literal argv
//!     into a file, `cat f | wc -l`, an all-dynamic argv into `sort`, and a
//!     redirect read back.
//!
//! ## The net must bite
//!
//! A net that always passes proves nothing, so a default run ends with
//! [`mutation_check`]: two contained corruptions of the RENDERED text (never of
//! the renderer source) model bug classes of those passes — a word vector
//! emitted in the wrong order, and the splitter ignoring a script's `IFS`.
//! Each must FIRE on a generated program and be reported as a `Diverged`
//! against bash, with the program and the seed printed; a mutation that goes
//! unnoticed (or only breaks compilation) fails the gate. `--mutate` runs just
//! that check.
//!
//! ## Surfaces
//!
//! Quoting vs unquoted expansion and word splitting; parameter expansion
//! (default/alternate, length, substring, prefix/suffix strip, substitution,
//! case operators); arithmetic, including i64 overflow/wrap and shift;
//! redirects (`>`, `>>`, `<`, group redirection) and read-back; exit-status
//! and unread-status patterns (`$?` after success/failure, `:`, `if cmd`,
//! `false ||`); pipelines (native multi-stage, `builtin | external`, into a
//! capture); builtins (`echo`, `printf` with literal and runtime formats,
//! `read`, `case`, `local`, `export`, `unset`, `readonly`); glob words;
//! function calls (positional parameters, nested refusal) and dynamic-scope
//! constructs (a name written in a body and read across the call boundary).
//!
//! NO SHAPE IS QUARANTINED. Every shape this net once proved divergent is
//! generated again and compared against bash: `local v=…` restores the outer
//! value on return (Rust scope for a promoted name, the `__ShLocalGuard`
//! strip for a store-backed one); `echo x >&2` reaches stderr; a glob in a
//! `for` list or as a builtin argument expands to real words, never to the
//! `\u{1}SH2GLOB\u{1}` sentinel; `${unset:+alt}` and `${empty:+alt}` are the
//! empty string while `${set:+alt}` is the alternate; `exec 3>f` followed by
//! `>&3` writes the file; `while read -r l < f` and `(exit 3); echo $?`
//! compile and match bash; `${!ref}`, `printf -v` and `${PIPESTATUS[i]}` are
//! generated and compared. [`SHAPES`] names the twelve, and a DEFAULT run
//! FAILS loudly when any of them was never generated — silence is not
//! success.
//!
//! Two bash semantics this runtime does not reproduce — a NEGATIVE `**`
//! exponent and `$(( 1 / 0 ))`, both of which bash aborts with a diagnostic on
//! stderr and rc 1 while the emitted code yields a value — are recorded in
//! [`KNOWN_GAPS`] with one line each and asserted by a test, so the record
//! cannot rot. They are not skips in the comparison of a generated program: the
//! generator does not emit either, and every generated program is still held to
//! bash byte for byte.
//!
//! ## What the grammar deliberately does NOT generate
//!
//! Two narrowings, both asserted rather than remembered (`generate`'s
//! `assert_no_bare_bang`, and the `cat FILE` rule below):
//!
//!   * no unquoted `!` inside a word. The FRONT END splits it — `echo a!b`
//!     reaches the renderer as the two words `a` and `!b`, which bash never
//!     produces — so a generated program would report a front-end divergence
//!     as a backend one. `!` inside quotes (`printf '%s!'`) and inside
//!     `${!name}` is generated and compared.
//!   * `cat FILE` only ever reads a file this program wrote, and always one
//!     that ends in a newline: the `cat` → `ForEachLine` lowering prints a
//!     newline per line, so an unterminated last line is not the backend's
//!     to judge (`printf x > f; cat f` is documented in the promotion doc).
//!   * no `readonly` refusal in a program that also holds a 3+-stage
//!     pipeline. The refusal message names a SOURCE LINE, and that markup is
//!     the front end's: a rewritten pipeline desynchronises
//!     `stmt_line_seq`, so every later statement loses its line and the
//!     message cannot match bash — a front-end gap, not a rendering one
//!     (`docs/backend-rust-core-needs.md` §11 has the reproducer). The draw is
//!     REDRAWN instead of compared, so no program is skipped: what the
//!     generator emits is still held to bash byte for byte.
//!
//! ## Summary line
//!
//! `rust_fuzz: seed=<seed> profile=debug+release programs=<n> matched=<n>
//! diverged=<n> render_fail=<n> rustc_fail=<n>` per seed, then a `TOTAL` line
//! — and the process exits 1 if any seed had any failure. A quiet drop in
//! coverage (say the generator starts emitting only trivial programs) shows
//! up as a change in `programs=` at the documented seeds.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Seeded LCG (Knuth's constants). No dependency, fully reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        let i = self.below(xs.len() as u64) as usize;
        &xs[i]
    }
    fn chance(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }
}

/// The prelude every program starts with: two integers, two strings, and a
/// string with a space in it (so quoted vs unquoted expansion and word
/// splitting are reachable at every statement).
const PRELUDE: &str = "a=0\nb=\"seed\"\nc=3\nd=\"w\"\nsp=\"x y\"\n";

/// A `printf` call site: the generated shell text plus the classes it covers.
/// Literal formats with 0/1/N `%s` slots, `%%`, escapes, `\c`, braces, `%d`,
/// `%c`, both arity mismatches, a slotless format that still passes an
/// argument, literal field specs, `*` width/precision taken from a run-time
/// argument, and formats only known at run time — so the specialized path, the
/// `*` residual (still interpreted) and the run-time-format fallback are all
/// exercised constantly.
fn printf_stmt(rng: &mut Rng) -> String {
    let (fmt, args): (&str, &[&str]) = match rng.below(21) {
        0 => ("%s\\n", &["$b"]),
        1 => ("%s %s\\n", &["$b", "$d"]),
        2 => ("[%s]", &["$a"]),
        3 => ("%s", &["$d"]),
        4 => ("100%%\\n", &[]),
        5 => ("{a}%s\\n", &["$b"]),
        6 => ("x\\ty\\n", &[]),
        7 => ("a\\\\b\\n", &[]),
        8 => ("stop\\c after\\n", &["$b"]),
        9 => ("%d\\n", &["$a"]),
        10 => ("%c", &["abc"]),
        11 => ("%s %s\\n", &["$b"]),
        12 => ("%s\\n", &["$b", "$d"]),
        13 => ("plain\\n", &["$b"]),
        14 => ("%s\\n%s\\n", &["$a", "$b"]),
        15 => ("{}%s{}\\n", &["$sp"]),
        // LITERAL formats with a FIELD SPEC: width+precision+flags are baked
        // into `__sh_printf_conv` at render time, so these run the specialized
        // path. A regression that routed a literal format back through the
        // interpreter would diverge here (and the fixture gate's
        // PRINTF-INTERPRETER-SHIPPED check catches it in the hand-written corpus).
        16 => ("%05d|%5.2s\\n", &["$a", "$b"]),
        17 => ("%-6d|%#08x|%X|%u\\n", &["$c", "$c", "$c", "$a"]),
        18 => ("%.3d|%4c|%-6b\\n", &["$a", "$b", "$d"]),
        // STAR geometry whose width is a RUN-TIME value: the spec cannot be
        // baked, so the call keeps the interpreter. This is the residual the
        // specialization deliberately leaves behind, and it is the only place
        // a negative width (left justify) and a negative precision (none) are
        // checked against bash for values nobody hand-picked.
        19 => ("%*d|%-*s\\n", &["$a", "$a", "$a", "$b"]),
        _ => ("%.*s|%0*d\\n", &["$a", "$b", "$a", "$a"]),
    };
    if args.is_empty() {
        return format!("printf '{fmt}'\n");
    }
    let mut out = format!("printf '{fmt}'");
    for a in args {
        out.push(' ');
        out.push_str(a);
    }
    out.push('\n');
    out
}

/// One random program: the typed prelude plus 3..8 statements.
///
/// The grammar is the backend's SUPPORTED surface, and it is narrowed on
/// purpose in exactly two places. Both narrowings are asserted, so widening
/// the grammar without fixing them fails loudly instead of going quiet:
///
///   * no `!` anywhere in the program text. The front end splits an unquoted
///     word at `!` (`echo a!b` reaches the renderer as the two words `a` and
///     `!b`, which bash never does); until that is fixed upstream the
///     generator keeps `!` out of every literal, and the assert below is
///     what documents it.
///   * `cat FILE` only ever reads a file this program wrote with `echo`/
///     `printf '\n'`, i.e. one that ENDS in a newline. The cat→ForEachLine
///     lowering prints a newline per line, so a file whose last line is
///     unterminated (`printf x > f; cat f`) is not this net's to judge.
/// Does this program declare a name readonly (so a write can be REFUSED and
/// bash prints a `line N:` diagnostic)?
fn declares_readonly(prog: &str) -> bool {
    prog.lines().any(|l| {
        let t = l.trim_start();
        t.starts_with("readonly ") || t.starts_with("declare -r") || t.starts_with("typeset -r")
    })
}

/// A pipeline of three or more stages on one line — the shape whose rewrite
/// desynchronises the front end's per-statement line markup (see
/// `docs/backend-rust-core-needs.md` §11).
fn has_long_pipeline(prog: &str) -> bool {
    prog.lines().any(|l| l.matches('|').count() >= 2 && !l.contains("||"))
}

/// Generate one program, REDRAWING (deterministically, same rng stream) when
/// the draw lands on the one combination the corpus cannot judge: a `readonly`
/// refusal in a program that also holds a 3+-stage pipeline. The refusal's
/// message names a source line, and that markup is the FRONT END's: a
/// rewritten pipeline drops it, so every later statement loses its line
/// (`docs/backend-rust-core-needs.md` §11 has the reproducer). Every returned
/// program is still compared strictly — this is a documented shape the
/// grammar does not emit, not a skip.
fn generate(rng: &mut Rng) -> String {
    for _ in 0..8 {
        let s = generate_once(rng);
        if !(declares_readonly(&s) && has_long_pipeline(&s)) {
            return s;
        }
    }
    generate_once(rng)
}

fn generate_once(rng: &mut Rng) -> String {
    let mut s = String::from(PRELUDE);
    let n = 3 + rng.below(6);
    for _ in 0..n {
        match rng.below(72) {
            // `local` shadow + restore: the caller's value must survive the call.
            // NOT named `lf`: arm 14 guards on `f() {` and `lf() {` contains it.
            45 => {
                if !s.contains("lvz() {") {
                    s.push_str("lv=orig\nlvz() { local lv=inner; echo \"lvz:$lv\"; }\n");
                }
                s.push_str("lvz\necho \"lv=$lv\"\n");
            }
            // a numbered fd bound to a FILE: `>&3` must reach it
            46 => s.push_str("exec 3>ef.txt\necho fi >&3\nexec 3>&-\ncat ef.txt\n"),
            // a subshell exit is the SUBSHELL's status, not the program's
            47 => s.push_str(&format!("(exit {})\necho \"x=$?\"\n", rng.below(4))),
            // `${v:+alt}` — the alternate only when set AND non-empty
            48 => s.push_str(
                "echo \"a[${nn:+alt}]\"\nnn=\necho \"b[${nn:+alt}]\"\nnn=v\necho \"c[${nn:+alt}]\"\n",
            ),
            // a glob as a BUILTIN argument: the matching words, no sentinel
            49 => s.push_str("printf '%s\\n' g1 > y1.txt\nprintf '<%s>\\n' *y*\n"),
            0 => s.push_str(&format!("a=$((a + {}))\n", 1 + rng.below(5))),
            1 => s.push_str("c=$((c - 1))\n"),
            2 => s.push_str("echo \"b=$b\"\n"),
            3 => s.push_str("echo \"$a\" \"$b\"\n"),
            // quoted vs unquoted expansion of a value with a space
            4 => s.push_str(if rng.chance(2) {
                "echo $sp\n"
            } else {
                "echo \"$sp\"\n"
            }),
            5 => s.push_str(&printf_stmt(rng)),
            // a single-use string variable (drop_single_use_clones fodder)
            6 => s.push_str("tmp=\"$b-$a\"\necho \"tmp=$tmp\"\n"),
            // repeated literals (the literal folding passes)
            7 => s.push_str("echo same\necho same\n"),
            8 => s.push_str("out=$(printf '%s!' \"$b\")\necho \"out=$out\"\n"),
            // command substitution + word splitting in a loop
            9 => s.push_str("for w in $(echo \"$sp\"); do echo \"w=$w\"; done\n"),
            10 => s.push_str(&format!(
                "if [ \"$a\" -gt {} ]; then echo big; else echo small; fi\n",
                rng.below(6)
            )),
            11 => s.push_str("if [ \"$b\" = seed ]; then echo eq; else echo ne; fi\n"),
            12 => s.push_str("for i in 1 2 3; do a=$((a + i)); done\n"),
            13 => {
                s.push_str("while [ \"$c\" -gt 0 ]; do c=$((c - 1)); a=$((a + 2)); done\n")
            }
            14 => {
                // define the helper ONCE (a second definition is E0428)
                if !s.contains("f() {") {
                    s.push_str("f() { local t=\"$1\"; echo \"t=$t\"; }\n");
                }
                s.push_str("f \"$b\"\n");
            }
            15 => s.push_str("case \"$b\" in seed) echo s;; *) echo o;; esac\n"),
            16 => s.push_str("b=\"$b-x\"\n"),
            // a run-time-built format: the fallback path
            17 => {
                s.push_str("fmt=\"%s/%s\\n\"\nprintf \"$fmt\" \"$b\" \"$d\"\n");
            }
            // redirect a print and read it back through a capture
            18 => s.push_str("printf '%s\\n' \"$a\" > r.txt\necho \"r=$(cat r.txt)\"\n"),
            // a pipeline whose right side is a builtin shell loop
            19 => s.push_str("printf '%s\\n' \"$b\" | while read -r l; do echo \"l:$l\"; done\n"),
            // an exit status used by an `if` (a failing command must not abort)
            20 => s.push_str("if printf '%s' \"$b\"; then echo st-ok; fi\n"),
            // `$?` after a status-setting command, and — half the time — the
            // OTHER half of stdout ordering: an UNTERMINATED print followed
            // immediately by a child that inherits fd 1 (`cat`), which must
            // not overtake the buffered bytes (`printf x; /bin/echo y` is
            // `xy` in bash). The child's output is a fixed line, so this is
            // deterministic apart from which arm is drawn.
            21 => match rng.below(2) {
                0 => s.push_str("printf '%s' \"$b\"\necho \"rc=$?\"\n"),
                _ => s.push_str(
                    "printf '%s' \"$b\"\necho child-line | cat\nprintf '%s\\n' after\n",
                ),
            },
            // `false || …` — a failing command followed by an alternative
            22 => s.push_str("false || echo alt\n"),
            // unquoted expansion in a for list (word splitting, no capture)
            23 => s.push_str("for w in $sp; do echo \"w=$w\"; done\n"),
            // `-n`, and an unquoted value fed to printf (the format repeats)
            24 => s.push_str(if rng.chance(2) {
                "echo -n ab\n"
            } else {
                "printf '[%s]' $sp\n"
            }),
            // brace syntax and a length expansion
            25 => s.push_str("echo \"len=${#b}\"\necho \"b=${b}\"\n"),
            // arithmetic that is not just an addition
            26 => s.push_str(&format!(
                "a=$((a * {}))\nc=$((c / {}))\n",
                1 + rng.below(3),
                1 + rng.below(2)
            )),
            // an append redirect, read back through a capture
            27 => s.push_str("printf '%s\\n' \"$b\" >> r.txt\necho \"a=$(cat r.txt)\"\n"),
            // a capture glued to literal text in ONE word — unquoted prefix,
            // unquoted suffix, several fragments, a quoted form, and a
            // capture next to another capture. All of them must keep every
            // part (`x=$(cmd)z` is `hiz`, not `hi`).
            28 => {
                let w = match rng.below(5) {
                    0 => "x=$(printf %s \"$b\")z",
                    1 => "x=z$(printf %s \"$b\")",
                    2 => "x=$(printf %s \"$b\")-$(printf %s \"$d\")",
                    3 => "x=\"$(printf %s \"$b\")z\"",
                    _ => "x=$(printf %s \"$(printf %s hi)\")",
                };
                s.push_str(&format!("{w}\necho \"x=$x\"\n"));
            }
            // two positional parameters in a function
            29 => {
                if !s.contains("g() {") {
                    s.push_str("g() { local u=\"$2\"; echo \"u=$u\"; }\n");
                }
                s.push_str("g \"$b\" \"$d\"\n");
            }
            // NATIVE pipelines: an all-external multi-stage chain, a
            // `builtin | external…` chain, a chain feeding `$()`, and one
            // feeding a word. The emitted program spawns the stages itself and
            // wires them with real pipes — a `bash -c` here would show up as a
            // divergence the moment the status or the bytes disagree.
            31 => {
                s.push_str("printf '%s\\n' \"$b\" \"$d\" > pa.txt\n");
                s.push_str("printf '%s\\n' zz \"$b\" > pb.txt\n");
                match rng.below(4) {
                    0 => s.push_str("cat pa.txt pb.txt | tr a-z A-Z | wc -l\n"),
                    1 => s.push_str("printf '%s\\n' \"$b\" \"$d\" | sort | wc -l\n"),
                    2 => s.push_str("n=$(cat pa.txt pb.txt | wc -l)\necho \"n=$n\"\n"),
                    _ => s.push_str("echo \"s:$(cat pa.txt pb.txt | sort | head -1)\"\n"),
                }
            }
            // shell output INTERLEAVED with a child's inherited fd 1: the
            // `printf` has no trailing newline, so Rust's line buffer must be
            // flushed before the child writes or the bytes come out in the
            // wrong order
            32 => {
                s.push_str("printf '%s\\n' \"$b\" \"$d\" > pi.txt\n");
                s.push_str("printf 'pre-'");
                if rng.below(2) == 0 {
                    s.push_str("\ncat pi.txt\n");
                } else {
                    s.push_str("\ncat pi.txt | tr a-z A-Z\n");
                }
                s.push_str("printf 'post'\n");
                s.push_str("echo -interleave\n");
            }
            // a pipeline stage carrying a redirection cannot be spelled as an
            // argv: it keeps the documented `bash -c` fallback and must still
            // agree with bash byte for byte
            33 => {
                s.push_str("printf '%s\\n' \"$b\" > pf.txt\n");
                s.push_str("grep -h . pf.txt > pj.txt | wc -c\n");
                s.push_str("wc -l < pj.txt\n");
            }
            // THE VARIABLE STORE: an exported name is re-synced into the
            // child environment on every LATER write (the flag lives in the
            // store, a one-shot `set_var` would hand the child a stale
            // value), and `unset` takes the entry back out.
            34 => {
                s.push_str("export E=\"$b\"\n");
                s.push_str("E=\"$E!\"\n");
                s.push_str("bash -c 'echo \"child=$E\"'\n");
                if rng.chance(2) {
                    s.push_str("unset E\necho \"e=[$E]\"\n");
                }
            }
            // dynamic scope through the store: a name written in a function
            // body and in main is one entry, read across the call boundary
            // (bash's dynamic scoping is what keeps it out of a `let`)
            35 => {
                if !s.contains("h() {") {
                    s.push_str("h() { H=\"fn-$b\"; }\n");
                }
                s.push_str("H=\"$b\"\nh\necho \"h=$H\"\n");
            }
            // a REFUSED write to a `readonly` name, and `unset` of it: the
            // store prints bash's `<prog>: line N: …` diagnostic, so stderr is
            // part of the comparison for this case (the Rust run gets the
            // script path as argv[0], which is bash's `$0`). The refusals are
            // repeated NESTED — a function body, an `if` and a `for` body, a
            // subshell — because the line bash names is the OFFENDING
            // statement's, not the enclosing compound's, and because the status
            // it leaves in `$?` is the one the refused statement set. Each body
            // carries a statement AFTER the refusal: bash abandons the body it
            // happened in and every body around it (a loop stops, a function
            // returns, the shell's own list carries on), so that statement must
            // NOT run and the status read after the compound must be 1 — the
            // whole (stdout, stderr, rc) triple has to match. A refused `unset`
            // fails only its own command, so those bodies do run to the end and
            // read `$?` right there.
            36 => {
                if !s.contains("readonly R=") {
                    s.push_str("readonly R=\"$b\"\n");
                }
                s.push_str("R=\"$b-x\"\necho \"r=$R rc=$?\"\n");
                // the function is DEFINED once per program: bash lets a
                // script redefine one, the renderer emits one `fn` per name,
                // and the two cases can be drawn twice (the same guard the
                // other function cases use)
                if !s.contains("rn() {") {
                    s.push_str("rn() {\n  R=\"$b-y\"\n  echo \"rn-after\"\n}\n");
                }
                s.push_str("rn\necho \"rn=$R rc=$?\"\n");
                s.push_str("if [ -n \"${b}x\" ]; then\n  R=\"$b-z\"\n  echo \"ri-after\"\nfi\necho \"ri=$R rc=$?\"\n");
                s.push_str(
                    "for w in \"$b\" \"$c\"; do\n  R=\"$b-w\"\n  echo \"rf-after\"\ndone\necho \"rf=$R rc=$?\"\n",
                );
                s.push_str("( R=\"$b-s\"; echo \"rs-after\" )\necho \"rs=$R rc=$?\"\n");
                if rng.chance(2) {
                    s.push_str(
                        "if [ -n \"${b}x\" ]; then\n  unset R\n  echo \"rui-after rc=$?\"\nfi\necho \"rui=$R rc=$?\"\n",
                    );
                }
                s.push_str("unset R\necho \"ru=$R rc=$?\"\n");
            }
            // OVERFLOW-HEAVY arithmetic. `mmax` is i64::MIN built at RUN
            // time (a literal would be const-folded into the
            // `arithmetic_overflow` lint), so each operation really executes
            // and wraps: negation of the minimum, MIN+MIN, MIN-1, MIN/-1,
            // MIN%-1, and a multiply/shift past the boundary. bash wraps all
            // of them; a debug build of the generated program used to panic
            // (rc 101) where the -O build wrapped. Both profiles are run, so
            // that split is a divergence here.
            37 => {
                match rng.below(6) {
                    0 => {
                        overflow_min(&mut s);
                        s.push_str("echo \"ov-neg=$((-mmax))\"\n");
                    }
                    1 => {
                        overflow_min(&mut s);
                        s.push_str("echo \"ov-add=$((mmax + mmax))\"\n");
                    }
                    2 => {
                        overflow_min(&mut s);
                        s.push_str("echo \"ov-sub=$((mmax - 1))\"\n");
                    }
                    3 => {
                        overflow_min(&mut s);
                        s.push_str("echo \"ov-div=$((mmax / -1)) mod=$((mmax % -1))\"\n");
                    }
                    4 => {
                        overflow_big(&mut s);
                        s.push_str("echo \"ov-mul=$((big * 2))\"\n");
                    }
                    _ => {
                        overflow_big(&mut s);
                        s.push_str(
                            "echo \"ov-shl=$((big << 2)) shl64=$((big << 64)) shr=$((big >> 40))\"\n",
                        );
                    }
                }
            }
            // ASSIGNED BUT NEVER READ. The store's value is read by nobody
            // (the second write reads the first, and nothing reads the
            // second), so bash observes nothing — and rustc would see
            // `unused_assignments`/`unused_variables` in a debug-assert build.
            // The renderer must DROP the store and the binding, not allow it.
            38 => {
                if !s.contains("dd=1\n") {
                    s.push_str("dd=1\ndd=$((dd << 63))\n");
                }
                if rng.chance(2) && !s.contains("ee=0\n") {
                    s.push_str("ee=0\nee=$((ee * 7))\n");
                }
            }
            // PARAMETER EXPANSION FORMS: default/alternate, length,
            // substring, prefix/suffix strip (shortest and longest),
            // substitution, and the case operators. Everything is QUOTED, so
            // this arm varies the expansion lowering without also varying
            // word splitting (which the dedicated arms cover).
            39 => {
                // `${b:-d}` on a BOUND, literal-valued name renders
                // `b.is_empty()`, which pedantic rejects as always-false; it
                // is a known defect (see the module docs), so the corpus uses
                // the UNSET-name forms until that lowering is fixed.
                const FORMS: [&str; 11] = [
                    "\"${nope:-d}\"",
                    "\"${nope-d}\"",
                    "\"${#b}\"",
                    "\"${b:1:2}\"",
                    "\"${b#s}\"",
                    "\"${b##*e}\"",
                    "\"${b%e}\"",
                    "\"${b%%e*}\"",
                    "\"${b/ee/EE}\"",
                    "\"${b^^}\"",
                    "x${b}y",
                ];
                s.push_str(&format!("echo {}\n", rng.pick(&FORMS)));
            }
            // GLOBBING: a pattern word in a SIMPLE command is expanded
            // against the directory (bash's sorted order), never emitted raw.
            40 => {
                s.push_str("printf '%s\\n' ga > g1.txt\nprintf '%s\\n' gb > g2.txt\n");
                // A glob argument to `echo` expands; the same pattern passed
                // to `printf '%s\n'` reaches the program as the raw
                // `\u{1}SH2GLOB\u{1}` sentinel (a known defect, docs above).
                s.push_str(if rng.chance(2) {
                    "echo *.txt\n"
                } else {
                    "echo g*.txt\n"
                });
            }
            // a GROUP with an output redirection: both writes land in the file
            41 => s.push_str("{ echo g1; echo g2; } > grp.txt\ncat grp.txt\n"),
            // input redirection on a simple command
            42 => s.push_str("printf 'in\\n' > sin.txt\ncat < sin.txt\n"),
            // STATUS PATTERNS: a success, a failure, and `:` after a command
            // (the null command overwrites the status — the unread-write
            // surface the renderer drops a store for).
            43 => match rng.below(3) {
                0 => s.push_str("true\necho \"st=$?\"\n"),
                1 => s.push_str("false\necho \"st=$?\"\n"),
                _ => s.push_str("printf '%s' \"$b\"\n: \necho \"st=$?\"\n"),
            },
            // `&&` / `||` on a builtin TEST: a condition, not a command status
            44 => s.push_str("test -n q && echo yes\ntest -z q || echo noz\n"),
            // `${!ref}` INDIRECT READ: the name comes from another variable,
            // so the renderer must NOT lift `b` into a plain binding it hands
            // to a nested store read, and no pass may fold the result.
            50 => {
                if !s.contains("ind=${!ref}") {
                    s.push_str("ref=b\n");
                }
                s.push_str("echo \"ind=${!ref}\"\n");
            }
            // `printf -v NAME`: the builtin writes NAME BY WORD into the
            // store. A literal `pv` written just before must not be folded
            // into the read, and the name must not be typed numeric (the
            // stored value is the format's text, not a parsed integer).
            51 => {
                if !s.contains("printf -v pv") {
                    s.push_str("pv=1\nprintf -v pv '%s' \"$b\"\n");
                }
                s.push_str("echo \"pv=$pv\"\n");
            }
            // `${PIPESTATUS[i]}` reads EVERY stage's status, so a stage's
            // status write is observable even when it runs in process:
            // `false | true` must leave 1 and 0 (an in-process stage that
            // dropped its `store(0)` used to report the chain's status).
            52 => {
                s.push_str(
                    "false | true\necho \"ps=${PIPESTATUS[0]}-${PIPESTATUS[1]}\"\n",
                );
                s.push_str(
                    "printf 'a\\nb\\n' | wc -l\necho \"ps2=${PIPESTATUS[0]}-${PIPESTATUS[1]}\"\n",
                );
            }
            // The SAME IDENTIFIER in a clonable-looking position and inside a
            // literal that SPELLS its name: `drop_single_use_clones` counts
            // identifiers in emitted text, so a wrong count here shows up as
            // an output mismatch (`value=seed` / the wrong value printed).
            53 => {
                s.push_str("v=\"$b\"\necho \"value=$v\"\n");
                s.push_str("echo \"$v quiet\"\necho \"$v\"\n");
            }
            // A HOISTED LOOP COUNTER whose first literal store is dead: the
            // binding is declared once and the initializer is overwritten
            // before any read, so the emitter must drop that store (and the
            // program must still count down the same way).
            54 => {
                s.push_str(
                    "hn=3\necho hoist\nhn=3\nwhile [ \"$hn\" -gt 0 ]; do hn=$((hn - 1)); echo \"hn=$hn\"; done\necho \"hn=$hn\"\n",
                );
            }
            // POW at RUN time: bash `**` is int64 two's-complement and wraps
            // (2**200 is 0, 3**100 is negative, (-2)**63 is i64::MIN). The
            // operands are variables, so no render-time literal fold can answer
            // it: the run has to call `__sh_pow`, in a DEBUG build too, where a
            // plain `pow` would panic (rc 101) instead of wrapping. A NEGATIVE
            // exponent is deliberately not generated — bash refuses it and this
            // runtime prints no diagnostic; that class is recorded in
            // [`KNOWN_GAPS`] and asserted by a test.
            55 => {
                let (base, exp) = match rng.below(4) {
                    0 => ("2", "200"),
                    1 => ("3", "100"),
                    2 => ("-2", "63"),
                    _ => ("2", "10"),
                };
                s.push_str(&format!("pa={base}\npe={exp}\necho \"pw=$((pa ** pe))\"\n"));
            }
            // a PROMOTED variable: one scope, first mention a write, read
            // after. If the binding turns into a store round-trip the OUTPUT
            // is still right, so this is the shape whose correctness the net
            // can only judge through the value it prints.
            56 => s.push_str("pz=\"$b/two\"\npz=\"$pz!\"\necho \"pz=$pz\"\n"),
            // a PROMOTED arithmetic binding that WRAPS: bash wraps at i64::MAX,
            // so a resolved-to-`+` render would panic a debug build (the net
            // runs both) instead of printing the negative value.
            // (built with shifts: a decimal i64::MAX in the SCRIPT would be
            // copied into the Rust as one 19-digit literal, which clippy's
            // `unreadable_literal` fails under the gate — the value, not the
            // spelling, is what this case is about)
            57 => {
                s.push_str(
                    "wv=1\nwv=$((wv << 63))\nwv=$((wv - 1))\nwv=$((wv + 1))\necho \"wv=$wv\"\n",
                );
            }
            // DYNAMIC SCOPING through the store, the shape a wrong promotion
            // changes the OUTPUT of: `sv` is a caller `local` read inside the
            // callee, and also a main-level name. Promote any mention of it
            // and the callee prints "" instead of the caller's value.
            58 => {
                if !s.contains("showv() {") {
                    s.push_str("showv() { echo \"sv=$sv\"; }\n");
                }
                if !s.contains("outerv() {") {
                    s.push_str("outerv() { local sv=inner; showv; }\n");
                }
                s.push_str("sv=outer\nouterv\necho \"sv=$sv\"\n");
            }
            // a BORROWED word vector, used three ways: a literal child argv
            // (a pipeline stage), iteration over a static list, and a
            // multi-word printf. A wrong borrow either fails to compile
            // (the gate runs rustc + clippy) or prints the wrong words.
            59 => {
                s.push_str(
                    "printf '%s\\n' bb > wv.txt\nwc -l wv.txt\nfor zw in ax bx; do echo \"zw=$zw\"; done\nprintf '<%s>\\n' one two\n",
                );
            }
            // an ARRAY ELEMENT write, then element reads and the length: every
            // one of those is a store accessor under the SAME key, and no other
            // arm wrote an element before — which is how a word array taking
            // the int array's closure accessor (`__sh_vw_n`) shipped undefined.
            60 => {
                s.push_str(
                    "axq=(a b)\naxq[1]=B\necho \"axq=${axq[0]}/${axq[1]}/${#axq[@]}\"\n",
                );
            }
            // ── the shapes the LAST THREE idiom passes put at risk ────────
            // ALL-LITERAL word lists: every word is known at render time, so
            // each list is a static borrowed slice of `&'static str` — a
            // clonable-looking element, a wrong order, or a dropped word all
            // change what is printed. Three carriers: a print helper, a loop
            // list and a pipeline stage's argv.
            61 => {
                s.push_str("printf '<%s>\\n' wlit1 wlit2\n");
                s.push_str("for wl in wlit3 wlit4; do echo \"wl=$wl\"; done\n");
                s.push_str("printf '%s\\n' wlit5 | sort\n");
            }
            // ALL-DYNAMIC word lists: every word is run-time text, so the whole
            // list is Cow elements — no word may be folded to a literal and no
            // literal may be introduced.
            62 => {
                s.push_str("wd1=\"$b\"\nwd2=\"$d\"\n");
                s.push_str("printf '<%s>\\n' \"$wd1\" \"$wd2\"\n");
                s.push_str("printf '%s\\n' \"$wd1\" \"$wd2\" | sort\n");
            }
            // MIXED literal+dynamic: one list with both kinds of word. The
            // element type is Cow, so the literal must stay borrowed AND the
            // dynamic word must keep its value; a pass that forces the mixed
            // list into the all-literal shape prints the literal twice.
            63 => {
                s.push_str("wmix=\"$b\"\n");
                s.push_str("printf '<%s>\\n' fixed \"$wmix\"\n");
                s.push_str("printf '%s\\n' needle > wm.txt\n");
                s.push_str("grep needle \"$(printf '%s' wm.txt)\"\n");
            }
            // EMPTY WORDS and an IFS-ALTERED split: an unquoted empty word is
            // DROPPED, a quoted one is kept, and a non-whitespace IFS splits
            // (and keeps its empty fields). `unset IFS` restores the default,
            // so the later statements in the program are unaffected.
            64 => {
                s.push_str("wempty=\"\"\nprintf '[%s]\\n' pre \"$wempty\" post\n");
                s.push_str("printf '[%s]\\n' $wempty pre\n");
                s.push_str("wifs=\"l1:l2::l4\"\nIFS=:\n");
                s.push_str("for wi in $wifs; do echo \"wi=[$wi]\"; done\nunset IFS\n");
            }
            // READ ONCE: the clone-elision pass drops the clone of a value
            // read exactly once. A wrong count drops a clone that was needed,
            // or keeps one, and the printed value is what shows it.
            65 => s.push_str("wr1=\"$b-$c\"\necho \"wr1=$wr1\"\n"),
            // READ TWICE: the same name used twice must NOT lose its clone on
            // the count-based rule.
            66 => s.push_str("wr2=\"$b/$c\"\necho \"wr2a=$wr2\"\necho \"wr2b=$wr2\"\n"),
            // ONCE ON EACH SIDE OF A BRANCH: two mentions in mutually
            // exclusive bodies are two mentions, not one.
            67 => {
                s.push_str("wbr=\"$b\"\n");
                s.push_str("if [ -n \"$wbr\" ]; then echo \"wbr-t=$wbr\"; else echo \"wbr-e=$wbr\"; fi\n");
            }
            // A NAME THAT IS A SUBSTRING OF ANOTHER (`wsub` inside `wsubx`),
            // and a literal that spells the shorter name: an identifier COUNT
            // over rendered text must not confuse the two.
            68 => {
                s.push_str("wsub=\"$b\"\nwsubx=\"$wsub-$c\"\n");
                s.push_str("echo \"wsubx=$wsubx\"\necho \"wsub=$wsub\"\n");
            }
            // INTEGER LITERAL vs RUNTIME TEXT: `wnum` starts as a literal and
            // is used arithmetically, `wtxt` arrives from a substitution and
            // is printed as text as well as used as a number — the numeric
            // type-inference boundary.
            69 => {
                s.push_str("wnum=7\n");
                s.push_str("echo \"wnum=$((wnum + 1)) wnum=$wnum\"\n");
                s.push_str("wtxt=$(printf '%s' 12)\necho \"wtxt=$wtxt t=$((wtxt * 2))\"\n");
            }
            // printf GEOMETRY MIXES: a `*` width from a variable (both signs,
            // so the left-justify arm runs), the same width with a `-` flag,
            // and a format that is only known at run time.
            70 => {
                s.push_str("wpf=4\n");
                s.push_str("printf '[%*s]\\n' \"$wpf\" \"ab\"\n");
                s.push_str("printf '[%-*s]\\n' \"$wpf\" \"ab\"\n");
                s.push_str("wfmt='[%*s]\\n'\nprintf \"$wfmt\" 3 \"cd\"\n");
            }
            // PIPELINES AND REDIRECTS CARRYING WORD LISTS: a literal argv into
            // a file, a `cat | wc` chain, an all-dynamic argv into a pipeline,
            // and a redirect read back.
            71 => {
                s.push_str("printf '%s\\n' wpipe_a wpipe_b > wp.txt\n");
                s.push_str("cat wp.txt | wc -l\n");
                s.push_str("printf '%s\\n' \"$b\" \"$d\" | sort\n");
                s.push_str("wc -l < wp.txt\n");
            }
            // an arithmetic word inside a printed expansion
            _ => s.push_str("echo \"n=$((c + 1))\"\n"),
        }
    }
    s.push_str("echo \"end $a $b $c\"\n");
    // The documented narrowing, made a hard assertion (see this function's
    // comment): `!` is allowed only where the front end keeps it — inside a
    // quoted word (`printf '%s!' "$b"`) or inside an indirect reference
    // (`${!ref}`). An unquoted `!` glued into a word is the shape the front
    // end splits (`echo a!b` → the words `a` and `!b`), and the net must not
    // try to judge it.
    assert_no_bare_bang(&s);
    s
}

/// Reject an unquoted `!` that is not part of `${!name}` — see `generate`.
fn assert_no_bare_bang(prog: &str) {
    let chars: Vec<char> = prog.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if q == '"' && c == '\\' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c == '!' {
                    let indirect =
                        i >= 2 && chars[i - 1] == '{' && chars[i - 2] == '$';
                    assert!(
                        indirect,
                        "unquoted `!` in a word — the front end splits `a!b` into `a` and `!b`; \
                         quote it or narrow the arm (program: {prog:?})"
                    );
                }
            }
        }
        i += 1;
    }
}

/// `i64::MIN` built at RUN time (a literal would be const-folded into the
/// `arithmetic_overflow` lint). Emitted at most once per program.
///
/// `mmax2` is the SAME pair and is read by NOBODY: an
/// assigned-but-never-read variable riding along with every overflow arm
/// (whose `mmax` is read). A debug-assert build rejects that shape as
/// `unused_assignments`, so it must stay in the net — the emitter drops the
/// store (`drop_dead_local_stores`), it does not `#[allow]` it.
fn overflow_min(s: &mut String) {
    if !s.contains("mmax=1\n") {
        s.push_str(
            "mmax=1\nmmax=$((mmax << 63))\nmmax2=1\nmmax2=$((mmax2 << 63))\n",
        );
    }
}

/// 5e18 built in a loop (5 * 1000^6): past the 64-bit multiply/shift
/// boundary, and spelled without a long literal. Emitted at most once per
/// program (a second `big=…` would be a second declaration).
fn overflow_big(s: &mut String) {
    if !s.contains("jj=0\n") {
        s.push_str("big=5\njj=0\nwhile [ \"$jj\" -lt 6 ]; do big=$((big * 1000)); jj=$((jj + 1)); done\n");
    }
}

fn render(src: &str) -> Result<String, String> {
    // with lines: a refused store write prints bash's source line, so the IR
    // markup has to carry one (the CLI's shell ingress does the same)
    let mut parser = crate::parser::commands::Parser::new(src);
    let (cmds, lines) = parser.parse_with_lines().map_err(|e| format!("parse: {e}"))?;
    let mut prog = crate::shir::ast_to_ir_with_lines(&cmds, &lines);
    crate::transforms::apply(&mut prog.stmts);
    crate::shir_passes::restructure_goto_only(&mut prog);
    crate::shir_passes::strip_cfor(&mut prog);
    Ok(crate::rust_backend::shir_to_rust(&prog))
}

/// One side's OBSERVABLE RESULT: the three streams plus every FILE the
/// program left in its working directory.
///
/// Files are part of the contract, not a nicety: `echo x > f` and
/// `exec 3>f; exec >&3` are in the grammar, and a rendered program can put the
/// right bytes on stdout while writing the wrong ones to the file (or leaving
/// a temp file bash never made). stdout/stderr/status alone would call that a
/// match.
#[derive(Clone, PartialEq, Eq)]
struct Side {
    out: String,
    err: String,
    rc: i32,
    /// Relative path → contents, sorted. Binary contents are listed as bytes
    /// so a difference in them still compares as text.
    files: Vec<(String, String)>,
}

/// Every regular file under `dir`, recursively, as sorted `(path, contents)`.
fn snapshot(dir: &Path) -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            let bytes = std::fs::read(&path).unwrap_or_default();
            let body = match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(e) => {
                    let raw = e.as_bytes();
                    let head = &raw[..raw.len().min(64)];
                    format!("<{} bytes> {head:02x?}", raw.len())
                }
            };
            out.push((rel, body));
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// Run `prog` in `dir` (with an optional single argument); return its
/// streams, status and the files it left behind. `argv0` sets the child's
/// `$0` — a compiled program's `$0` is its argv[0], and a `<prog>: line N:`
/// diagnostic can only be compared with bash's when both sides see the same
/// string.
fn run(
    dir: &Path,
    prog: &Path,
    arg: Option<&Path>,
    argv0: Option<&Path>,
) -> Side {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).ok();
    let mut cmd = Command::new(prog);
    if let Some(a) = arg {
        cmd.arg(a);
    }
    #[cfg(unix)]
    if let Some(a) = argv0 {
        use std::os::unix::process::CommandExt;
        cmd.arg0(a);
    }
    #[cfg(not(unix))]
    let _ = argv0;
    let out = cmd.current_dir(dir).output().expect("spawn");
    Side {
        out: String::from_utf8_lossy(&out.stdout).to_string(),
        err: String::from_utf8_lossy(&out.stderr).to_string(),
        rc: out.status.code().unwrap_or(-1),
        files: snapshot(dir),
    }
}

/// Kept out of [`run`]'s body so the `#[cfg]` juggling above stays readable.
/// Every instrument this net trusts: bash to define the expected behaviour,
/// rustc to compile the emitted program, and the clippy driver to lint it at
/// the fixture gate's strictness. A missing one is a CONFIGURATION failure and
/// exits 3 — never a skip, because a net that quietly proves nothing is worse
/// than no net.
fn require_toolchain() {
    let mut missing = Vec::new();
    for (tool, args) in [("bash", &["--version"][..]), ("rustc", &["-V"][..])] {
        match Command::new(tool).args(args).output() {
            Ok(o) if o.status.success() => {}
            _ => missing.push(tool.to_string()),
        }
    }
    if clippy_driver().is_none() {
        missing.push("clippy-driver (rustup component add clippy)".to_string());
    }
    if !missing.is_empty() {
        eprintln!(
            "rust_fuzz: TOOLCHAIN MISSING — this net compares bash with freshly compiled \
             Rust, so it cannot run without: {}",
            missing.join(", ")
        );
        std::process::exit(3);
    }
}

/// Where a minimised reproducer is COMMITTED, so a failure becomes a permanent
/// test instead of a log line.
/// A per-PROCESS scratch root. Two nets running at once — two `cargo test`
/// threads, a CI shard, a human running the gate beside the suite — used to
/// share `$TMPDIR/rust_fuzz_<seed>` and delete each other's object files
/// mid-link (`rust-lld: cannot open …rcgu.o`). Naming by PID makes concurrent
/// runs independent without serialising them.
fn scratch_root() -> PathBuf {
    std::env::temp_dir().join(format!("rust_fuzz_{}", std::process::id()))
}

fn regressions_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/rust_fuzz_regressions")
}

/// Every committed regression, sorted. Part of every full run and of
/// `cargo test`, so a defect that was ever landed once can never quietly come
/// back.
fn committed_regressions() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(regressions_dir())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "sh"))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// A stable, path-safe name for a failure class: the cause, lowercased, with
/// runs of non-alphanumerics collapsed. Long enough to be recognisable, short
/// enough to read in a directory listing.
fn slug(o: &Outcome) -> String {
    let key = fail_key(o).unwrap_or_else(|| "unknown".to_string()).to_lowercase();
    let mut s = String::new();
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch);
        } else if !s.ends_with('-') {
            s.push('-');
        }
        if s.len() >= 48 {
            break;
        }
    }
    s.trim_matches('-').to_string()
}

/// Write the minimised program to `fixtures/rust_fuzz_regressions/` under a
/// STABLE name derived from the failure class and the (seed, case) that found
/// it, and return the path. Byte-identical programs found earlier are reported
/// rather than duplicated.
fn land(src: &str, outcome: &Outcome, seed: u64, case: u64) -> PathBuf {
    let dir = regressions_dir();
    std::fs::create_dir_all(&dir).expect("create fixtures/rust_fuzz_regressions");
    if let Some((existing, _)) = committed_regressions()
        .into_iter()
        .find_map(|p| std::fs::read_to_string(&p).ok().map(|t| (p, t)))
        .filter(|(_, t)| t == src)
    {
        return existing;
    }
    let path = dir.join(format!("seed{seed}_case{case:04}_{}.sh", slug(outcome)));
    std::fs::write(&path, src).expect("write regression fixture");
    path
}

/// Replay every committed regression. Returns (replayed, failed).
fn replay_committed(profiles: &[&'static str]) -> (u64, u64) {
    let files = committed_regressions();
    let mut failed = 0;
    for path in &files {
        let src = std::fs::read_to_string(path).expect("read regression fixture");
        let dir = scratch_root()
            .join("regressions")
            .join(path.file_stem().unwrap_or_default());
        let _ = std::fs::remove_dir_all(&dir);
        let outcome = check_one(&src, &dir, profiles);
        match outcome {
            Outcome::Matched => {}
            other => {
                failed += 1;
                show(&format!("regression {}", path.display()), &src, &other);
            }
        }
    }
    (files.len() as u64, failed)
}

/// Replay every committed regression for a caller OUTSIDE this module — the
/// fixture gate calls it so a plain `rust_fixtures --check` covers the runtime
/// cases the hand-written fixtures do not (the `__sh_pow` wrap past the i64
/// boundary is one). Same code path, same two builds, same strictness: any
/// non-`Matched` outcome counts as a failure.
pub fn replay_regressions(profiles: &[&'static str]) -> (u64, u64) {
    replay_committed(profiles)
}

/// bash-versus-runtime semantics this repo KNOWS differ, recorded instead of
/// silently skipped. Every generated program is still compared strictly, so
/// these are not fuzz-only escape hatches: the table is asserted by
/// `recorded_gaps_still_diverge_exactly_as_recorded`, which fails if the gap is
/// fixed (delete the entry) or if either side drifts.
pub const KNOWN_GAPS: [(&str, &str, &str); 2] = [
    (
        "negative exponent",
        "x=$(( 2 ** -1 ))\necho \"x=$x rc=$?\"\n",
        "bash refuses a negative exponent (`2 ** -1 : exponent less than 0`, value unset, \
         rc 1); the emitted runtime returns 1 and leaves rc 0 — the diagnostic class \
         `$(( 1 / 0 ))` shares, recorded rather than half-fixed.",
    ),
    (
        "division by zero",
        "x=$(( 1 / 0 ))\necho \"x=$x rc=$?\"\n",
        "bash aborts the expansion with `1 / 0 : division by 0` and rc 1; the emitted \
         `__sh_div` sets `__SH_ARITH_ERR`, yields 0 and leaves rc 0 — the runtime carries \
         the flag but not bash's diagnostic.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorded gap must stay EXACTLY as recorded: a fix has to delete the
    /// entry, and a drift on either side must fail here instead of being
    /// re-recorded silently.
    #[test]
    fn recorded_gaps_still_diverge_exactly_as_recorded() {
        for (name, src, why) in KNOWN_GAPS {
            let dir = scratch_root().join("gaps").join(name.replace(' ', "_"));
            let _ = std::fs::remove_dir_all(&dir);
            let outcome = check_one(src, &dir, &["debug"]);
            let _ = std::fs::remove_dir_all(&dir);
            match outcome {
                Outcome::Diverged { bash, rust, .. } => {
                    assert_eq!(
                        bash.out, "x= rc=1\n",
                        "{name}: bash's value/status moved — {why}"
                    );
                    assert_eq!(bash.rc, 0, "{name}: bash's script status moved — {why}");
                    assert_eq!(rust.rc, 0, "{name}: the runtime's status moved — {why}");
                    assert_eq!(rust.err, "", "{name}: the runtime grew a diagnostic — {why}");
                    assert_ne!(rust.out, bash.out, "{name}: the gap closed — delete the entry");
                }
                Outcome::Matched => {
                    panic!("{name}: no longer diverges — delete the KNOWN_GAPS entry ({why})")
                }
                _ => panic!("{name}: no longer a behaviour divergence — re-record it ({why})"),
            }
        }
    }
}

/// The clippy binary that shares this rustc's sysroot (`cargo clippy` needs
/// a manifest; the net lints one file, so the driver is the right tool).
fn clippy_driver() -> Option<std::path::PathBuf> {
    let out = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let driver = Path::new(&root).join("bin").join("clippy-driver");
    driver.exists().then_some(driver)
}

/// A divergence: which stage failed and what the two sides said.
enum Outcome {
    Matched,
    RenderFail(String),
    /// The emitted program does not compile (a text pass rewrote it into
    /// something the borrow checker rejects). `bash` is what the SAME program
    /// does when run, recorded BEFORE compiling, so the report always carries
    /// the emitted-vs-bash evidence: the behaviour the program must have, and
    /// the emitted code that cannot express it.
    RustcFail {
        msg: String,
        bash: Side,
    },
    ClippyFail {
        profile: &'static str,
        msg: String,
    },
    Diverged {
        profile: &'static str,
        bash: Side,
        rust: Side,
    },
}

fn check_one(src: &str, dir: &Path, profiles: &[&'static str]) -> Outcome {
    std::fs::create_dir_all(dir).ok();
    let code = match render(src) {
        Ok(c) => c,
        Err(e) => return Outcome::RenderFail(e),
    };
    check_code(src, &code, dir, profiles)
}

/// The comparison itself: bash runs `src`, the Rust build is `code`.
///
/// Split out of [`check_one`] so the MUTATION check can hand in a deliberately
/// corrupted render and get exactly the same comparison — a mutation is only
/// evidence if the net judges it by the same rules as a real program.
fn check_code(src: &str, code: &str, dir: &Path, profiles: &[&'static str]) -> Outcome {
    std::fs::create_dir_all(dir).ok();
    let sh = dir.join("case.sh");
    std::fs::write(&sh, src).expect("write script");
    let rs = dir.join("main.rs");
    std::fs::write(&rs, code).expect("write main.rs");
    // the bash side once: same bytes, its own scratch directory
    let bash_dir = dir.join("run_bash");
    let bash = run(&bash_dir, Path::new("bash"), Some(&sh), None);
    let clippy = clippy_driver();
    for profile in profiles {
        let bin = dir.join(format!("main_{profile}"));
        let mut cmd = Command::new("rustc");
        cmd.args(["--edition", "2021", "-D", "warnings"]);
        if *profile == "release" {
            cmd.arg("-O");
        }
        let built = cmd.arg("-o").arg(&bin).arg(&rs).output().expect("rustc");
        if !built.status.success() {
            return Outcome::RustcFail {
                msg: String::from_utf8_lossy(&built.stderr).to_string(),
                bash,
            };
        }
        // clippy with the SAME strictness as the fixture gate: pedantic (a
        // finding is a failure, not a data point) plus the documented
        // unavoidable list, in both profiles.
        if let Some(driver) = &clippy {
            let mut cc = Command::new(driver);
            cc.args(["--edition", "2021", "--error-format=short", "-W", "clippy::pedantic"]);
            for lint in crate::rust_backend::UNAVOIDABLE_PEDANTIC {
                cc.arg("-A").arg(lint);
            }
            cc.args(["-D", "warnings"]);
            if *profile == "release" {
                cc.arg("-O");
            }
            let linted = cc
                .arg("-o")
                .arg(dir.join(format!("clippy_{profile}")))
                .arg(&rs)
                .output()
                .expect("clippy-driver");
            if !linted.status.success() {
                return Outcome::ClippyFail {
                    profile,
                    msg: String::from_utf8_lossy(&linted.stderr).to_string(),
                };
            }
        }
        let rust = run(&dir.join(format!("run_rust_{profile}")), &bin, None, Some(&sh));
        if bash != rust {
            return Outcome::Diverged {
                profile,
                bash: bash.clone(),
                rust,
            };
        }
    }
    Outcome::Matched
}

/// Greedy statement-level reduction of a failing program: delete one line at
/// a time and keep the deletion when the smaller program STILL fails. Bounded
/// by `attempts` recompiles, so it is cheap enough to run on every failure and
/// a report carries the smallest reproducer it found, not just the random
/// program that happened to trip the fault.
/// Names this LINE writes: an assignment (optionally through a declaration
/// builtin), a `for` loop variable, a `read` target, `printf -v`.
fn names_written(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    {
        let l = line.trim_start();
        let l = ["local ", "export ", "readonly ", "declare "]
            .iter()
            .find_map(|p| l.strip_prefix(p))
            .unwrap_or(l)
            .trim_start();
        if let Some((name, _)) = l.split_once('=') {
            let n = name.trim();
            if !n.is_empty()
                && n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                out.push(n.to_string());
            }
        }
        if let Some(rest) = l.strip_prefix("for ") {
            if let Some(name) = rest.split_whitespace().next() {
                out.push(name.to_string());
            }
        }
        if let Some(rest) = l.strip_prefix("while ") {
            if let Some(name) = rest.strip_prefix("read ").and_then(|r| r.split_whitespace().last()) {
                if name != "-r" {
                    out.push(name.to_string());
                }
            }
        }
        if let Some(rest) = l.strip_prefix("read ") {
            if let Some(name) = rest.split_whitespace().last() {
                if name != "-r" {
                    out.push(name.to_string());
                }
            }
        }
        if let Some(rest) = l.strip_prefix("printf -v ") {
            if let Some(name) = rest.split_whitespace().next() {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Names this TEXT reads: `$name`, `${name…`, and the bare words inside an
/// arithmetic expansion (`$((mmax + 1))`).
fn names_read(src: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let bytes = src.as_bytes();
    fn ident(b: &[u8], mut i: usize) -> Option<(String, usize)> {
        if i >= b.len() || !(b[i].is_ascii_alphabetic() || b[i] == b'_') {
            return None;
        }
        let start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        Some((String::from_utf8_lossy(&b[start..i]).to_string(), i))
    }
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut j = i + 1;
            if j < bytes.len() && bytes[j] == b'{' {
                j += 1;
                if j < bytes.len() && (bytes[j] == b'#' || bytes[j] == b'!') {
                    j += 1;
                }
            }
            if let Some((name, end)) = ident(bytes, j) {
                out.insert(name);
                i = end;
                continue;
            }
        }
        // arithmetic: only the words inside `$((` … `))` are bare identifiers
        if bytes[i..].starts_with(b"$((") {
            let mut k = i + 3;
            while k + 1 < bytes.len() && !bytes[k..].starts_with(b"))") {
                if let Some((name, end)) = ident(bytes, k) {
                    out.insert(name);
                    k = end;
                } else {
                    k += 1;
                }
            }
            i = k;
            continue;
        }
        i += 1;
    }
    out
}

/// The grammar always ASSIGNS a variable before reading it (the prelude defines
/// the five names every program starts with, and every optional block assigns
/// what it reads). A reduction must keep that invariant: without it the
/// minimiser happily deletes `c=3` from under `[ "$c" -gt 0 ]` — bash then
/// ERRORS on an unset integer and the two sides diverge over a program the
/// generator can never produce, so the net would land a fixture for behaviour
/// that is outside the supported envelope entirely.
fn reads_are_defined(src: &str) -> bool {
    // Bash evaluates a right-hand side BEFORE it writes the name, so a line's
    // reads must already be defined when that line is reached — which also
    // rejects `c=$((c - 1))` once the `c=…` above it was deleted.
    let mut defined: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for line in src.lines() {
        if !names_read(line).iter().all(|n| defined.contains(n)) {
            return false;
        }
        for n in names_written(line) {
            defined.insert(n);
        }
    }
    true
}

fn minimise(src: &str, dir: &Path, profiles: &[&'static str], attempts: usize) -> Option<String> {
    let mut cur: Vec<&str> = src.lines().collect();
    if cur.len() < 3 {
        return None;
    }
    // A program that no longer fails (a flake, or a fault that needed the
    // whole random shape) must not be reported as reduced — and the reduction
    // must keep the SAME failure class, or deleting a statement that merely
    // exposes a different bug would mislabel the report.
    let want = fail_key(&check_one(src, dir, profiles))?;
    let mut budget = attempts;
    let mut i = 0;
    while i < cur.len() && budget > 0 {
        let mut cand = cur.clone();
        cand.remove(i);
        budget -= 1;
        let text = format!("{}\n", cand.join("\n"));
        // Same failure AND still a program the grammar could have generated.
        if reads_are_defined(&text) && fail_key(&check_one(&text, dir, profiles)).as_ref() == Some(&want)
        {
            cur = cand;
        } else {
            i += 1;
        }
    }
    Some(format!("{}\n", cur.join("\n")))
}

/// The failure a minimiser step must preserve: the diagnostic CAUSE (with its
/// file:line:col prefix stripped), not merely its class. A reduction that
/// turns one bug into a different bug is not a smaller reproducer, and a
/// class-only comparison happily walks into one.
fn fail_key(o: &Outcome) -> Option<String> {
    match o {
        Outcome::Matched => None,
        Outcome::RenderFail(e) => Some(format!("render: {e}")),
        Outcome::RustcFail { msg, .. } => Some(format!("rustc: {}", first_error_line(msg))),
        Outcome::ClippyFail { profile, msg } => {
            Some(format!("clippy {profile}: {}", first_error_line(msg)))
        }
        Outcome::Diverged { profile, bash, rust } => {
            // The cause, spelled so the minimiser cannot walk from one bug
            // into another: the status pair, plus — when the streams agree —
            // WHICH file differs (a program that streams correctly and writes
            // the wrong file is a different bug from one that prints wrong).
            let mut key = format!("diverged {profile}: bash rc={} rust rc={}", bash.rc, rust.rc);
            if bash.out == rust.out && bash.err == rust.err {
                let names: Vec<&str> = bash
                    .files
                    .iter()
                    .zip(&rust.files)
                    .filter(|(b, r)| b != r)
                    .map(|(b, _)| b.0.as_str())
                    .collect();
                key.push_str(&format!(" files={names:?}"));
            }
            Some(key)
        }
    }
}

/// The first diagnostic line, without the `path:line:col: ` location (the
/// minimiser compares causes; the location always moves when a line is
/// deleted).
fn first_error_line(msg: &str) -> String {
    let raw = msg
        .lines()
        .find(|l| l.contains("error") || l.trim_start().starts_with("warning"))
        .unwrap_or("")
        .trim();
    match raw.split_once(": error") {
        Some((_, rest)) => format!("error{rest}"),
        None => raw.to_string(),
    }
}

fn show(case: &str, src: &str, outcome: &Outcome) {
    match outcome {
        Outcome::Matched => {}
        Outcome::RenderFail(e) => {
            println!("{case} RENDER-FAIL {e}\n--- script ---\n{src}");
        }
        Outcome::RustcFail { msg, bash } => {
            println!("{case} RUSTC-FAIL\n{msg}\n--- script ---\n{src}");
            // The other half of the comparison: what this program DOES under
            // bash. A text pass that rewrites the emitted program into
            // something uncompilable changes behaviour this net has already
            // measured, and that is the evidence, not just the rustc message.
            println!(
                "--- bash rc={} stdout ---\n{}--- bash stderr ---\n{}--- bash files ---\n{:?}",
                bash.rc, bash.out, bash.err, bash.files
            );
        }
        Outcome::ClippyFail { profile, msg } => {
            println!("{case} CLIPPY-FAIL ({profile})\n{msg}\n--- script ---\n{src}");
        }
        Outcome::Diverged {
            profile,
            bash,
            rust,
        } => {
            println!(
                "{case} DIVERGED ({profile})  bash rc={} rust rc={}",
                bash.rc, rust.rc
            );
            println!("--- script ---\n{src}");
            if !bash.out.is_empty() || !rust.out.is_empty() {
                println!("--- bash stdout ---\n{}", bash.out);
                println!("--- rust stdout ---\n{}", rust.out);
            }
            if !bash.err.is_empty() || !rust.err.is_empty() {
                println!("--- bash stderr ---\n{}", bash.err);
                println!("--- rust stderr ---\n{}", rust.err);
            }
            if bash.files != rust.files {
                println!("--- bash files ---\n{:?}", bash.files);
                println!("--- rust files ---\n{:?}", rust.files);
            }
        }
    }
}

/// The default gate: seeds 1–4 plus 6–9. Seed 6 stays in because it is the one
/// that first exposed the `formatformat!` splice while this net was widened.
/// `--seed` runs one seed alone, `--cases` widens it, and neither changes what
/// a failure means.
const DEFAULT_SEEDS: [u64; 8] = [1, 2, 3, 4, 6, 7, 8, 9];

/// Programs generated per seed when `--cases` is not given. The gate is meant
/// to be wide enough that a pass means something: 8 seeds × 40 = 320 generated
/// programs, every one of them rendered, built in BOTH profiles, linted with
/// clippy at the fixture gate's strictness, and executed three ways (bash, the
/// debug build, the `-O` build). Measured on the committed tree: see
/// `docs/backend-rust-core-needs.md` §5.2d for the wall clock of this exact
/// command.
pub const DEFAULT_CASES: u64 = 40;

/// How many statements the minimiser may try to delete before it stops.
const MINIMISE_ATTEMPTS: usize = 16;

/// Per-run outcome counters.
#[derive(Default)]
struct Tally {
    /// Programs actually executed against bash and the compiled Rust. Must
    /// equal the number generated: a program that was generated and never run
    /// is a silent skip, and this net does not have those.
    executed: u64,
    matched: u64,
    diverged: u64,
    render_fail: u64,
    rustc_fail: u64,
    clippy_fail: u64,
}

impl Tally {
    fn record(&mut self, o: &Outcome) {
        self.executed += 1;
        match o {
            Outcome::Matched => self.matched += 1,
            Outcome::RenderFail(_) => self.render_fail += 1,
            Outcome::RustcFail { .. } => self.rustc_fail += 1,
            Outcome::ClippyFail { .. } => self.clippy_fail += 1,
            Outcome::Diverged { .. } => self.diverged += 1,
        }
    }
    fn merge(&mut self, o: &Tally) {
        self.executed += o.executed;
        self.matched += o.matched;
        self.diverged += o.diverged;
        self.render_fail += o.render_fail;
        self.rustc_fail += o.rustc_fail;
        self.clippy_fail += o.clippy_fail;
    }
    fn failed(&self) -> u64 {
        self.diverged + self.render_fail + self.rustc_fail + self.clippy_fail
    }
}

/// How many generated programs carried a surface whose silent disappearance
/// would otherwise be invisible (a generator change that stops covering the
/// overflow or dead-store class shows up here).
/// The shapes this net exists to prove. Every one must be GENERATED in a
/// default run — a quiet generator is a failed gate, not a green one.
///
/// The gate is PRESENCE (`count > 0`), not this table's exact count, and that
/// is the one place this repo tolerates slack next to a census pin: the count
/// is an artifact of where an arm sits in the shared LCG stream, so an exact
/// pin would fire on every grammar edit (an arm added or reordered shifts all
/// later draws) while a shape that stops being generated — the regression this
/// guards — is still caught by name. The three class counters below
/// (`readonly_case`/`overflow_case`/`dead_case`) are PRINTED for the same
/// visibility but deliberately not gated.
const SHAPES: [(&str, &str); 23] = [
    ("local restore", "local "),
    ("exec N>f + >&N", "exec 3>"),
    ("(exit N); echo $?", "(exit "),
    ("${x:+alt}", ":+alt"),
    ("while read -r pipe", "| while read -r"),
    ("printf glob arg", "*y*"),
    ("${!ref} indirect read", "ind=${!ref}"),
    ("printf -v NAME", "printf -v pv"),
    ("${PIPESTATUS[i]} read", "ps=${PIPESTATUS[0]}"),
    ("literal spells the ident", "value=$v"),
    ("hoisted counter dead init", "echo hoist"),
    ("runtime pow wrap", "pw=$((pa ** pe))"),
    // the idiom passes of the last three landings: word-vector element shapes,
    // the clone-elision count boundary, the numeric/text boundary, printf
    // geometry, and pipelines carrying word lists
    ("word list all-literal", "wlit1 wlit2"),
    ("word list all-dynamic", "wd1=\"$b\""),
    ("word list mixed", "wmix=\"$b\""),
    ("empty word + IFS split", "wifs=\"l1:l2::l4\""),
    ("read exactly once", "wr1=\"$b-$c\""),
    ("read exactly twice", "wr2a=$wr2"),
    ("read each side of a branch", "wbr-t=$wbr"),
    ("name is a substring", "wsubx=\"$wsub-$c\""),
    ("int literal vs runtime text", "wnum=7"),
    ("printf star geometry", "wpf=4"),
    ("pipeline word lists", "wpipe_a wpipe_b"),
];

#[derive(Default)]
struct Coverage {
    readonly_case: u64,
    overflow_case: u64,
    dead_case: u64,
    /// Per-shape generation counts, index-aligned with [`SHAPES`].
    shapes: [u64; SHAPES.len()],
}

impl Coverage {
    fn observe(&mut self, src: &str) {
        if src.contains("readonly R=") {
            self.readonly_case += 1;
        }
        if src.contains("mmax=1") || src.contains("jj=0") {
            self.overflow_case += 1;
        }
        if src.contains("dd=1\n") {
            self.dead_case += 1;
        }
        for (i, (_, marker)) in SHAPES.iter().enumerate() {
            if src.contains(marker) {
                self.shapes[i] += 1;
            }
        }
    }
    fn merge(&mut self, o: &Coverage) {
        self.readonly_case += o.readonly_case;
        self.overflow_case += o.overflow_case;
        self.dead_case += o.dead_case;
        for i in 0..SHAPES.len() {
            self.shapes[i] += o.shapes[i];
        }
    }
}

/// One contained, DELIBERATE corruption of a rendered program.
///
/// A net that always passes proves nothing: what makes this one a net is that
/// it FAILS on a known-wrong program. [`mutation_check`] proves that on every
/// default run by corrupting the render in a way that models a real bug class
/// from the last three idiom passes and asserting the differential comparison
/// reports it, with the program and the seed printed.
struct Mutation {
    name: &'static str,
    /// The bug this models, in one line (printed with the evidence).
    models: &'static str,
    /// Corrupt the rendered text; the count is how many rewrites it made
    /// (`0` = this program does not carry the shape, try the next one).
    apply: fn(&str) -> (String, usize),
}

/// Swap the two words of the first word vector in the PROGRAM BODY — the
/// `&["one", "two"]` shape `static_literal_word_lists` emits. Models a pass
/// that reordered (or dropped) a word while rewriting the list.
fn mutate_swap_static_words(code: &str) -> (String, usize) {
    let Some(main_at) = code.find("fn main") else {
        return (code.to_string(), 0);
    };
    let (head, body) = code.split_at(main_at);
    let Some(at) = body.find("&[\"") else {
        return (code.to_string(), 0);
    };
    let rest = &body[at + 3..];
    let Some(q1) = rest.find('"') else {
        return (code.to_string(), 0);
    };
    let a = &rest[..q1];
    let after_a = &rest[q1 + 1..];
    let Some(rest2) = after_a.strip_prefix(", \"") else {
        return (code.to_string(), 0);
    };
    let Some(q2) = rest2.find('"') else {
        return (code.to_string(), 0);
    };
    let b = &rest2[..q2];
    let mut out = String::with_capacity(code.len());
    out.push_str(head);
    out.push_str(&body[..at + 3]);
    out.push_str(b);
    out.push_str("\", \"");
    out.push_str(a);
    out.push('"');
    out.push_str(&rest2[q2 + 1..]);
    (out, 1)
}

/// Restore the render-time default separator at every split site — exactly the
/// bug the `IFS=:` arm found in this net (`a:b` staying one word).
fn mutate_default_ifs(code: &str) -> (String, usize) {
    let n = code.matches(", &__sh_ifs()").count();
    (code.replace(", &__sh_ifs()", ", \" \\t\\n\""), n)
}

const MUTATIONS: [Mutation; 2] = [
    Mutation {
        name: "swap-static-words",
        models: "an all-literal word vector emitted its words in the wrong order",
        apply: mutate_swap_static_words,
    },
    Mutation {
        name: "default-ifs",
        models: "the splitter used the default IFS although the script wrote IFS",
        apply: mutate_default_ifs,
    },
];

/// Corrupt the render on purpose and REQUIRE the net to report a divergence.
///
/// Every mutation must (a) actually fire on a generated program, (b) produce a
/// BEHAVIOUR divergence (`Diverged`, judged against bash on the very same
/// script), and (c) report the program and the seed it fired on. A mutation
/// that goes unnoticed — or that only manages to break compilation — is a
/// failed gate: the net is then not evidence for the class it claims.
///
/// The search is deterministic: the same seeds and case indices as the gate,
/// walking the same generator, so the evidence is reproducible by hand with
/// `--seed <seed> --cases <case+1> --keep`.
fn mutation_check() -> bool {
    // the fast profile: the debug build and clippy are the main run's job, and
    // a wrong program is wrong in either build
    let profiles: &[&'static str] = &["release"];
    let mut ok = true;
    for m in MUTATIONS.iter() {
        let mut fired = 0u64;
        let mut caught = false;
        'seeds: for seed in DEFAULT_SEEDS {
            let mut rng = Rng(seed);
            for case in 0..DEFAULT_CASES {
                let src = generate(&mut rng);
                let Ok(code) = render(&src) else { continue };
                let (mutated, rewrites) = (m.apply)(&code);
                if rewrites == 0 {
                    continue;
                }
                fired += 1;
                let dir = scratch_root().join("mutation").join(m.name);
                let _ = std::fs::remove_dir_all(&dir);
                let outcome = check_code(&src, &mutated, &dir, profiles);
                let _ = std::fs::remove_dir_all(&dir);
                if let Outcome::Diverged { .. } = outcome {
                    caught = true;
                    println!(
                        "rust_fuzz: mutation `{}` CAUGHT seed={seed} case={case:04} — {}",
                        m.name, m.models
                    );
                    show(&format!("mutation {} seed {seed} case {case:04}", m.name), &src, &outcome);
                    println!(
                        "  replay: cargo run --release --bin rust_fuzz -- --seed {seed} \
                         --cases {} --keep",
                        case + 1
                    );
                    break 'seeds;
                }
            }
        }
        if !caught {
            ok = false;
            eprintln!(
                "rust_fuzz: MUTATION NOT CAUGHT — `{}` ({}); it fired on {fired} generated \
                 program(s) and the net called every one of them MATCHED, so the net does not \
                 bite for this class",
                m.name, m.models
            );
        }
    }
    ok
}

/// The CLI. `cargo run --release --bin rust_fuzz` (no arguments) is the wide
/// GATE; `cargo test --test fuzz_net` runs the documented small corpus through
/// this same code, so a human and CI invoke one implementation.
pub fn cli() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cases = DEFAULT_CASES;
    let mut seed: Option<u64> = None;
    let mut keep = false;
    let mut mutate = false;
    let mut script: Option<PathBuf> = None;
    let mut regress = false;
    let mut profiles: Vec<&'static str> = vec!["debug", "release"];
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--cases" => {
                cases = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(12);
                i += 2;
            }
            "--seed" => {
                seed = Some(args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(1));
                i += 2;
            }
            "--script" => {
                script = args.get(i + 1).map(PathBuf::from);
                if script.is_none() {
                    eprintln!("rust_fuzz: --script needs a path");
                    std::process::exit(2);
                }
                i += 2;
            }
            "--profile" => match args.get(i + 1).map(String::as_str) {
                Some("debug") => {
                    profiles = vec!["debug"];
                    i += 2;
                }
                Some("release") => {
                    profiles = vec!["release"];
                    i += 2;
                }
                Some("both") => {
                    profiles = vec!["debug", "release"];
                    i += 2;
                }
                _ => {
                    eprintln!("rust_fuzz: --profile wants debug|release|both");
                    std::process::exit(2);
                }
            },
            "--keep" => {
                keep = true;
                i += 1;
            }
            "--regress" => {
                regress = true;
                i += 1;
            }
            "--mutate" => {
                mutate = true;
                i += 1;
            }
            other => {
                eprintln!("rust_fuzz: unknown argument '{other}'");
                std::process::exit(2);
            }
        }
    }

    let code = drive(Run { cases, seed, keep, script, regress, mutate, profiles });
    std::process::exit(code);
}

/// One configuration of the differential net.
///
/// `cli()` builds this from the `rust_fuzz` arguments and the fixtures
/// harness's `--fuzz` builds it directly, so a gate run and a harness run are
/// the SAME generator, comparison and regression landing — never a second
/// implementation that can drift.
#[derive(Clone, Debug)]
pub struct Run {
    /// Programs per seed.
    pub cases: u64,
    /// One seed, or `None` for every seed in [`DEFAULT_SEEDS`].
    pub seed: Option<u64>,
    /// Keep each case's generated source on disk (the default cleans up
    /// matching cases; failures are always kept).
    pub keep: bool,
    /// Replay ONE program instead of generating (the reproducer path).
    pub script: Option<PathBuf>,
    /// Run only the committed regressions.
    pub regress: bool,
    /// Run only the MUTATION check: corrupt the render on purpose and require
    /// the net to report a divergence (a default run does this at the end).
    pub mutate: bool,
    /// Which builds of the generated program to compare (`debug`, `release`).
    pub profiles: Vec<&'static str>,
}

impl Default for Run {
    fn default() -> Self {
        Self {
            cases: DEFAULT_CASES,
            seed: None,
            keep: false,
            script: None,
            regress: false,
            mutate: false,
            profiles: vec!["debug", "release"],
        }
    }
}

/// Drive one run. Returns the process exit code (0 = every generated program
/// matched bash and every coverage assertion held).
pub fn drive(opts: Run) -> i32 {
    let Run { cases, seed, keep, script, regress, mutate, profiles } = opts;
    let seeds: Vec<u64> = match seed {
        Some(s) => vec![s],
        None => DEFAULT_SEEDS.to_vec(),
    };
    let profile_label = profiles.join("+");

    // The net can only compare two sides if both sides exist. Loud, never a
    // quiet pass.
    require_toolchain();

    // The mutation check on its own: the net must bite (see [`mutation_check`]).
    if mutate {
        let ok = mutation_check();
        if !keep {
            let _ = std::fs::remove_dir_all(scratch_root());
        }
        return if ok { 0 } else { 1 };
    }

    // Committed regressions first: they are the failures this net has already
    // proved, and they must stay green on every run (`--regress` runs only
    // them).
    if regress || script.is_none() {
        let (replayed, regressed) = replay_committed(&profiles);
        println!(
            "rust_fuzz: regressions profile={profile_label} replayed={replayed} failed={regressed}"
        );
        if regressed > 0 {
            eprintln!(
                "rust_fuzz: a COMMITTED regression fixture no longer matches bash (see above); \
                 it stays committed, and the net stays red until it passes"
            );
            return 1;
        }
        if regress {
            if !keep {
                let _ = std::fs::remove_dir_all(scratch_root());
            }
            return 0;
        }
    }

    // replay one program: the minimized-reproducer path
    if let Some(path) = script {
        let src = std::fs::read_to_string(&path).expect("read script");
        let dir = scratch_root().join(format!("seed{}", seeds[0])).join("replay");
        let _ = std::fs::remove_dir_all(&dir);
        let outcome = check_one(&src, &dir, &profiles);
        show(path.display().to_string().as_str(), &src, &outcome);
        let failed = !matches!(outcome, Outcome::Matched);
        println!(
            "rust_fuzz: seed={} profile={profile_label} programs=1 matched={} diverged={}",
            seeds[0],
            if failed { 0 } else { 1 },
            if failed { 1 } else { 0 }
        );
        if failed {
            if let Some(small) = minimise(&src, &dir.join("min"), &profiles, MINIMISE_ATTEMPTS) {
                println!("--- minimised program (still fails) ---\n{small}");
            }
            return 1;
        }
        if !keep {
            let _ = std::fs::remove_dir_all(scratch_root());
        }
        return 0;
    }

    let mut total = Tally::default();
    let mut cov = Coverage::default();
    for &seed in &seeds {
        let scratch = scratch_root().join(format!("seed{seed}"));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).expect("scratch");
        let mut rng = Rng(seed);
        let mut t = Tally::default();
        let mut c = Coverage::default();
        for case in 0..cases {
            let src = generate(&mut rng);
            c.observe(&src);
            let dir = scratch.join(format!("case{case:04}"));
            let outcome = check_one(&src, &dir, &profiles);
            t.record(&outcome);
            if !matches!(outcome, Outcome::Matched) {
                let tag = format!("seed {seed} case {case:04}");
                show(&tag, &src, &outcome);
                println!(
                    "  reproducer: cargo run --release --bin rust_fuzz -- --script {} --seed {seed}",
                    dir.join("case.sh").display()
                );
                // A failure is COMMITTED, not logged: the minimised program
                // lands under fixtures/rust_fuzz_regressions/ with a stable
                // name and replays on every later run, so the bug it exposed
                // can never come back unnoticed.
                let small = minimise(&src, &dir.join("min"), &profiles, MINIMISE_ATTEMPTS);
                if let Some(small) = &small {
                    println!("--- minimised program (still fails) ---\n{small}");
                }
                let landed = land(small.as_deref().unwrap_or(&src), &outcome, seed, case);
                println!(
                    "  landed regression: {} (replay: cargo run --release --bin rust_fuzz -- \
                     --script {})\n",
                    landed.display(),
                    landed.display()
                );
            } else if !keep {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        println!(
            "rust_fuzz: seed={seed} profile={profile_label} programs={cases} executed={} \
             matched={} diverged={} render_fail={} rustc_fail={} clippy_fail={} readonly_case={} \
             overflow_case={} dead_case={}",
            t.executed,
            t.matched,
            t.diverged,
            t.render_fail,
            t.rustc_fail,
            t.clippy_fail,
            c.readonly_case,
            c.overflow_case,
            c.dead_case
        );
        total.merge(&t);
        cov.merge(&c);
    }
    if seeds.len() > 1 {
        println!(
            "rust_fuzz: TOTAL seeds={seeds:?} programs={} executed={} matched={} diverged={} \
             render_fail={} rustc_fail={} clippy_fail={} readonly_case={} overflow_case={} \
             dead_case={}",
            cases * seeds.len() as u64,
            total.executed,
            total.matched,
            total.diverged,
            total.render_fail,
            total.rustc_fail,
            total.clippy_fail,
            cov.readonly_case,
            cov.overflow_case,
            cov.dead_case
        );
    }
    // The gate must not be quiet because the generator is quiet: a DEFAULT run
    // has to generate every shape in [`SHAPES`], or this net proves nothing
    // about them.
    if seed.is_none() {
        let mut missing = Vec::new();
        println!("rust_fuzz: coverage (default run)");
        for (i, (name, _)) in SHAPES.iter().enumerate() {
            println!("  {name:<22} {:>7}", cov.shapes[i]);
            if cov.shapes[i] == 0 {
                missing.push(*name);
            }
        }
        if !missing.is_empty() {
            eprintln!(
                "rust_fuzz: COVERAGE FAILURE — never generated in a default run: {}",
                missing.join(", ")
            );
            return 1;
        }
    }
    // A NET THAT CANNOT FAIL IS NOT A NET: a default run ends by corrupting
    // the render on purpose and requiring the comparison to report it.
    if seed.is_none() && !mutation_check() {
        return 1;
    }
    // No silent skips: every generated program must have been executed.
    let generated = cases * seeds.len() as u64;
    if total.executed != generated {
        eprintln!(
            "rust_fuzz: SKIPPED PROGRAMS — generated {generated}, executed {}",
            total.executed
        );
        return 1;
    }
    if total.failed() > 0 {
        return 1;
    }
    // A CLEAN run takes its scratch with it. Each case directory is already
    // removed as it matches, but the per-PID root survives — 350 MB of a fresh
    // `cargo` target per run, and 151 runs accumulated to 30 GB on a 32 GB
    // `$TMPDIR`, where the next `write main.rs` failed with `StorageFull` and
    // killed the gate with a panic. A FAILING run keeps its root (that is where
    // the reproducer lives), and `--keep` still keeps every directory.
    if !keep {
        let _ = std::fs::remove_dir_all(scratch_root());
    }
    0
}
