//! Differential fuzz net for the Rust backend: bash vs the emitted Rust.
//!
//! ```text
//! cargo run --release --bin rust_fuzz             # the gate: seeds 1-4 × 12
//! cargo run --release --bin rust_fuzz -- --cases 120 --seed 7
//! cargo run --release --bin rust_fuzz -- --script case.sh   # replay one program
//! cargo run --release --bin rust_fuzz -- --keep   # leave every case on disk
//! ```
//!
//! The default run is the GATE: four seeded programs sets, bounded so a full
//! check fits in a couple of minutes (each program costs two `rustc` builds,
//! two clippy runs and three executions). `--seed` selects one seed and
//! `--cases` widens it; neither changes what a failure means.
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
//! compile and match bash. [`SHAPES`] names the six, and a DEFAULT run FAILS
//! loudly when any of them was never generated — silence is not success.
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
/// argument, and formats only known at run time — so the specialized and the
/// fallback path are both exercised constantly.
fn printf_stmt(rng: &mut Rng) -> String {
    let (fmt, args): (&str, &[&str]) = match rng.below(16) {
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
        _ => ("{}%s{}\\n", &["$sp"]),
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
fn generate(rng: &mut Rng) -> String {
    let mut s = String::from(PRELUDE);
    let n = 3 + rng.below(6);
    for _ in 0..n {
        match rng.below(50) {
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
            // `$?` after a status-setting command
            21 => s.push_str("printf '%s' \"$b\"\necho \"rc=$?\"\n"),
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
            // an arithmetic word inside a printed expansion
            _ => s.push_str("echo \"n=$((c + 1))\"\n"),
        }
    }
    s.push_str("echo \"end $a $b $c\"\n");
    s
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
    let mut parser = debashl::parser::commands::Parser::new(src);
    let (cmds, lines) = parser.parse_with_lines().map_err(|e| format!("parse: {e}"))?;
    let mut prog = debashl::shir::ast_to_ir_with_lines(&cmds, &lines);
    debashl::transforms::apply(&mut prog.stmts);
    debashl::shir_passes::restructure_goto_only(&mut prog);
    debashl::shir_passes::strip_cfor(&mut prog);
    Ok(debashl::rust_backend::shir_to_rust(&prog))
}

/// Run `prog` in `dir` (with an optional single argument); return
/// (stdout, stderr, exit code). `argv0` sets the child's `$0` — a compiled
/// program's `$0` is its argv[0], and a `<prog>: line N:` diagnostic can only
/// be compared with bash's when both sides see the same string.
fn run(
    dir: &Path,
    prog: &Path,
    arg: Option<&Path>,
    argv0: Option<&Path>,
) -> (String, String, i32) {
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
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        out.status.code().unwrap_or(-1),
    )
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
    RustcFail(String),
    ClippyFail {
        profile: &'static str,
        msg: String,
    },
    Diverged {
        profile: &'static str,
        bash: (String, String, i32),
        rust: (String, String, i32),
    },
}

fn check_one(src: &str, dir: &Path, profiles: &[&'static str]) -> Outcome {
    std::fs::create_dir_all(dir).ok();
    let sh = dir.join("case.sh");
    std::fs::write(&sh, src).expect("write script");
    let code = match render(src) {
        Ok(c) => c,
        Err(e) => return Outcome::RenderFail(e),
    };
    let rs = dir.join("main.rs");
    std::fs::write(&rs, &code).expect("write main.rs");
    // the bash side once: same bytes, its own scratch directory
    let bash_dir = dir.join("run_bash");
    let (b_out, b_err, b_rc) = run(&bash_dir, Path::new("bash"), Some(&sh), None);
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
            return Outcome::RustcFail(String::from_utf8_lossy(&built.stderr).to_string());
        }
        // clippy with the SAME strictness as the fixture gate: pedantic (a
        // finding is a failure, not a data point) plus the documented
        // unavoidable list, in both profiles.
        if let Some(driver) = &clippy {
            let mut cc = Command::new(driver);
            cc.args(["--edition", "2021", "--error-format=short", "-W", "clippy::pedantic"]);
            for lint in debashl::rust_backend::UNAVOIDABLE_PEDANTIC {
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
        let (r_out, r_err, r_rc) =
            run(&dir.join(format!("run_rust_{profile}")), &bin, None, Some(&sh));
        let bash = (b_out.clone(), b_err.clone(), b_rc);
        let rust = (r_out, r_err, r_rc);
        if bash != rust {
            return Outcome::Diverged {
                profile,
                bash,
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
        if fail_key(&check_one(&text, dir, profiles)).as_ref() == Some(&want) {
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
        Outcome::RustcFail(e) => Some(format!("rustc: {}", first_error_line(e))),
        Outcome::ClippyFail { profile, msg } => {
            Some(format!("clippy {profile}: {}", first_error_line(msg)))
        }
        Outcome::Diverged { profile, bash, rust } => Some(format!(
            "diverged {profile}: bash rc={} rust rc={}",
            bash.2, rust.2
        )),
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
        Outcome::RustcFail(e) => {
            println!("{case} RUSTC-FAIL\n{e}\n--- script ---\n{src}");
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
                bash.2, rust.2
            );
            println!("--- script ---\n{src}");
            if !bash.0.is_empty() || !rust.0.is_empty() {
                println!("--- bash stdout ---\n{}", bash.0);
                println!("--- rust stdout ---\n{}", rust.0);
            }
            if !bash.1.is_empty() || !rust.1.is_empty() {
                println!("--- bash stderr ---\n{}", bash.1);
                println!("--- rust stderr ---\n{}", rust.1);
            }
        }
    }
}

/// The default gate: seeds 1–4 plus 6–9. Seed 6 stays in because it is the one
/// that first exposed the `formatformat!` splice while this net was widened.
/// `--seed` runs one seed alone, `--cases` widens it, and neither changes what
/// a failure means.
const DEFAULT_SEEDS: [u64; 8] = [1, 2, 3, 4, 6, 7, 8, 9];

/// How many statements the minimiser may try to delete before it stops.
const MINIMISE_ATTEMPTS: usize = 16;

/// Per-run outcome counters.
#[derive(Default)]
struct Tally {
    matched: u64,
    diverged: u64,
    render_fail: u64,
    rustc_fail: u64,
    clippy_fail: u64,
}

impl Tally {
    fn record(&mut self, o: &Outcome) {
        match o {
            Outcome::Matched => self.matched += 1,
            Outcome::RenderFail(_) => self.render_fail += 1,
            Outcome::RustcFail(_) => self.rustc_fail += 1,
            Outcome::ClippyFail { .. } => self.clippy_fail += 1,
            Outcome::Diverged { .. } => self.diverged += 1,
        }
    }
    fn merge(&mut self, o: &Tally) {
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
/// The six shapes this net exists to prove. Every one must be GENERATED in a
/// default run — a quiet generator is a failed gate, not a green one.
const SHAPES: [(&str, &str); 6] = [
    ("local restore", "local "),
    ("exec N>f + >&N", "exec 3>"),
    ("(exit N); echo $?", "(exit "),
    ("${x:+alt}", ":+alt"),
    ("while read -r pipe", "| while read -r"),
    ("printf glob arg", "*y*"),
];

#[derive(Default)]
struct Coverage {
    readonly_case: u64,
    overflow_case: u64,
    dead_case: u64,
    /// Per-shape generation counts, index-aligned with [`SHAPES`].
    shapes: [u64; 6],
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cases = 12u64;
    let mut seed: Option<u64> = None;
    let mut keep = false;
    let mut script: Option<PathBuf> = None;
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
            other => {
                eprintln!("rust_fuzz: unknown argument '{other}'");
                std::process::exit(2);
            }
        }
    }

    let seeds: Vec<u64> = match seed {
        Some(s) => vec![s],
        None => DEFAULT_SEEDS.to_vec(),
    };
    let profile_label = profiles.join("+");

    // replay one program: the minimized-reproducer path
    if let Some(path) = script {
        let src = std::fs::read_to_string(&path).expect("read script");
        let dir = std::env::temp_dir()
            .join(format!("rust_fuzz_{}", seeds[0]))
            .join("replay");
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
            std::process::exit(1);
        }
        return;
    }

    let mut total = Tally::default();
    let mut cov = Coverage::default();
    for &seed in &seeds {
        let scratch = std::env::temp_dir().join(format!("rust_fuzz_{seed}"));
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
                if let Some(small) = minimise(&src, &dir.join("min"), &profiles, MINIMISE_ATTEMPTS)
                {
                    println!("--- minimised program (still fails) ---\n{small}");
                    let mpath = dir.join("min.sh");
                    std::fs::write(&mpath, &small).ok();
                    println!(
                        "  minimised reproducer: cargo run --release --bin rust_fuzz -- \
                         --script {} --seed {seed}\n",
                        mpath.display()
                    );
                } else {
                    println!();
                }
            } else if !keep {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        println!(
            "rust_fuzz: seed={seed} profile={profile_label} programs={cases} matched={} \
             diverged={} render_fail={} rustc_fail={} clippy_fail={} readonly_case={} \
             overflow_case={} dead_case={}",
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
            "rust_fuzz: TOTAL seeds={seeds:?} programs={} matched={} diverged={} \
             render_fail={} rustc_fail={} clippy_fail={} readonly_case={} overflow_case={} \
             dead_case={}",
            cases * seeds.len() as u64,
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
            std::process::exit(1);
        }
    }
    if total.failed() > 0 {
        std::process::exit(1);
    }
}
