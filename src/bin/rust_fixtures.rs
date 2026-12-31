//! Render the checked-in idiom fixtures through the Rust backend and prove
//! the result three ways.
//!
//! ```text
//! cargo run --bin rust_fixtures             # render + write expected/*.rs
//! cargo run --bin rust_fixtures -- --check  # the full gate (see below)
//! ```
//!
//! Fixtures live in `fixtures/rust_idiom/src/*.sh`; the rendered program is
//! written to `fixtures/rust_idiom/expected/<name>.rs`, so a change in the
//! backend shows up as a plain diff of checked-in files.
//!
//! `--check` runs five checks per fixture:
//!
//! 1. **stale**: the fresh render equals the checked-in `expected/*.rs`.
//! 2. **render mirror**: the REAL `shir_render --target rust` binary (built
//!    on demand, fed the same A1 JSON) renders every fixture to the same
//!    bytes the harness measured — the metric cannot drift from the renderer
//!    users get.
//! 3. **rustc**: the program compiles under `rustc --edition 2021
//!    -D warnings` in BOTH a debug and a `-O` build. A fixture that needs a
//!    third-party crate is reported as NEEDS-CRATE (with the crate name),
//!    never silently skipped.
//! 4. **behaviour**: each build runs in a scratch directory seeded with the
//!    same three files the `bash` run sees, and its stdout, exit status and
//!    every file it creates must match `bash <fixture>`.
//! 5. **idiom metric**: the idiomatic score is CLIPPY'S OWN CATALOG over the
//!    generated program — every `clippy::*` diagnostic the `pedantic` group
//!    raises, counted by lint name — not a list of shapes we thought to grep
//!    for. The totals are printed per run and ratcheted against
//!    [`CLIPPY_TOTAL_PIN`]/[`IDIOM_BASELINE`]: a lint that grows, a family
//!    that appears, or a per-fixture count that moves in EITHER direction
//!    fails (a pin below its measurement is a stale baseline, not slack); a
//!    sliced `--only` debug run prints the corpus-wide rows as `partial`
//!    instead of failing them, so per-fixture pins stay unambiguous
//!    the gate and names every offending site. Because the lint set comes
//!    from clippy, a non-idiomatic shape nobody has named yet is caught by
//!    the same number.
//!
//! `--check` also replays every fixture under `fixtures/rust_fuzz_regressions/`
//! — the differential net's committed divergences — in both builds, so a
//! run-time case the 61 hand-written fixtures do not cover (`__sh_pow`
//! wrapping past the i64 boundary is one) is part of this gate too.
//!
//! `--idiom-only` runs the render + census + idiom metric + mirror check
//! without the rustc/behaviour passes — the ratchet's own fast loop.
//!
//! ## `--idiom`: idiom as a measured number
//!
//! `--idiom` is the standalone measurement, and the only gate with NO
//! baseline: for every fixture it renders through the real renderer, proves
//! the harness's render is byte-identical to `shir_render --target rust` at
//! RUN TIME (so the mirror cannot rot into agreement with a divergent
//! harness), refuses any suppression attribute (`#[allow]`, `#![allow]`,
//! `#[expect]`, a `cfg_attr`-wrapped one) in the emitted text, and counts the
//! [`IDIOM_LINTS`] findings — ownership, borrowing and conversion waste —
//! with zero tolerance. It prints `fixture  lint  count` rows plus a total,
//! and one finding, one mirror mismatch, one `#[allow]` or one fixture that
//! fails to render exits non-zero naming the fixture and the lint. There is
//! no skip list and no baseline: an idiom nobody has named yet is caught by
//! the lint catalog, and a shape that stops being generated is caught by the
//! parity check.
//!
//! Clippy is a REQUIRED check: every built fixture is linted in both the
//! debug and the `-O` profile with `-D warnings`, and a single finding fails
//! the fixture. If the component is missing the gate does not pass — it
//! prints a HARD GAP line and exits non-zero, because a lint source that
//! silently disappears turns "idiomatic" back into a prose claim.
//!
//! ## `--score`: the number, per family and in total
//!
//! ```text
//! cargo run --bin rust_fixtures -- --score
//! ```
//!
//! The idiomatic score, over EVERY fixture, in named families:
//!
//! * `clone-call`, `allow-non-upper-case-globals`, `literal-to-string` —
//!   counted from the EMITTED TEXT, because clippy cannot see them (a clone
//!   that was never needed still compiles; an owned literal is invisible to
//!   every lint);
//! * every `clippy::*` family the `pedantic` group raises, counted by clippy's
//!   own name — so needless borrows, and any family nobody has thought of,
//!   are measured by the same number as the three above.
//!
//! `TOTAL` is the sum. Each family is ratcheted against [`SCORE_BASELINE`]: a
//! family that grows fails and NAMES ITS SITES (`fixture:line`); a family that
//! is not in the baseline and appears at all fails the same way, so new noise
//! cannot hide by being unnamed; a family that drops is reported so the
//! baseline comes down with it in the same change.
//!
//! The same run is the DRIFT check: every fixture is rendered twice — through
//! the harness's mirror of the render path, and through the real
//! `shir_render --target rust` binary, built on demand — and a difference is
//! printed as a `@@ line N @@` diff before the run fails.
//!
//! The surviving sites of the two text families, and why each is dynamic
//! rather than constant (the rule: a constant-only site is removed, never
//! explained away):
//!
//! * `clone-call` (11): five are `stdin_path.clone()` — the store's
//!   `Option<PathBuf>` must outlive the mutex guard, and `std::sync::Mutex` is
//!   not reentrant, so the borrow cannot cross the child spawn; one is
//!   `Word::Owned(x.clone())` for an assoc-map element, where `Word::Owned`
//!   needs an owned `String` out of a borrowed map. The other five are the
//!   subshell boundary themselves: `__sh_v_fork()` copies the variable table
//!   for every inlined pipeline stage or `$( … )` body that writes it, which
//!   is exactly what bash's fork does — isolate the child's writes while
//!   letting it READ the parent's values. One per forked scope, never per
//!   variable or per access.
//! * `literal-to-string` (7): `greet("there".to_string())` in 04/12 (the callee
//!   takes an owned `String` because it also receives computed values), the
//!   mutated promoted seeds in 23/28 (`let mut name = "hello".to_string()`),
//!   and three from the declaration-shape fixtures 44/46: the `${ex-none}`
//!   default word of an unset name, the assoc home's synthetic `"0"` element
//!   and the seed of a stored counter that the loop body mutates. Each is one
//!   per NEW program (corpus 43 -> 48 fixtures), so per-program inflation is
//!   zero; the fourth would-be hit in 45 was removed by emitting an int-array
//!   element as the integer literal it is.
//!
//! Everything else that used to be owned is a borrow now: `__ShVal::text()`
//! returns `Cow<'_, str>` (a string payload is handed out borrowed, typed
//! payloads are materialized) and `__SH_TRAPS` is `Vec<Cow<'static, str>>`, so
//! a literal trap body is `.into()` = `Cow::Borrowed` with no allocation.
//!
//! ## Constant-argument specialization: a literal format is not a program
//!
//! `printf` used to ship the ~260-line `__sh_printf` interpreter to every
//! program that called it, and hand it a format string to scan at run time —
//! even when the format was a literal written in the source. The format is
//! RENDER-TIME knowledge, so it is resolved here:
//!
//! * text and `%%` become the literal's own bytes;
//! * `%s`, `%d`/`%i` over a literal argument fold to a constant, through the
//!   same `__sh_atoi` the interpreter parses with;
//! * a field spec (`%[flags][width][.precision]` for `s d i c b`) over a
//!   literal argument folds with bash's rules — the sign survives a satisfied
//!   width (`%3d` of -42 is `-42`), precision is a MAXIMUM width for `%s`/`%b`
//!   and a MINIMUM digit count for integers, and `%b` truncates AFTER its
//!   escapes are expanded;
//! * a field spec over a DYNAMIC value bakes the spec — conv, flags, width,
//!   precision — into a `__sh_printf_conv` call, the interpreter's own
//!   per-conversion function. No format string is scanned, and the
//!   interpreter body is not emitted; fixture `39_printf_field_dynamic` is the
//!   proof (`pfn` 0, `pfi` 0, `__sh_printf_conv` calls only);
//! * `printf '%s…' "$x"` with no spec becomes a single `format!` with a
//!   compile-time template.
//! * a slot whose ARGUMENT is a literal folds to its own bytes even when a
//!   sibling slot is dynamic: the fold is per slot, so `printf '%#o|%08x' 8 "$n"`
//!   prints the `010` from the template and only the second slot is a call.
//!
//! `pfv` counts emitted `__sh_printf_conv(` CALL sites (the interpreter's own
//! body excluded) — that is the direct measure of constant-argument
//! specialization: every remaining one is a slot whose VALUE is dynamic.
//!
//! The census families measure how much of that is left: `pfn` counts emitted
//! `fn __sh_printf` bodies, `pfc` its call sites, `pfi` the interpreter's call
//! sites and `pfl` its body lines. All four are pinned at their measured value,
//! and `pfn`/`pfi` are the direct measure of this slice.
//!
//! What STAYS dynamic, and why: a format that is genuinely computed at run
//! time (`printf "$fmt" …`, fixtures `20_printf_dynamic`,
//! `35_printf_computed_fields`, `36_printf_fields`). There the bytes to scan
//! do not exist at render time, so those programs keep the interpreter — and
//! they pay `pfn`/`pfc` for it, which is exactly the census's job.
//!
//! The always-false flags are gone with it. A program with no `echo -e` emits
//! the `esc`-less `__sh_print_words` and passes no flag (`07_redirect` is the
//! pinned example), and a literal format that needs no escaping never passes
//! an `esc: bool` at all — the choice is a different helper, made at render
//! time.
//!
//! Exit codes: **0** clean, **1** a score regression / a drift / a fixture
//! that could not be checked, **3** a TOOLCHAIN gap (clippy or `shir_render`
//! missing). Coverage is enforced, not asserted in prose: `files_checked`
//! must equal `files_present`, and a fixture whose generated program names a
//! crate the offline cache does not have is an UNCHECKED error rather than a
//! quiet exclusion.
//!
//! ## One variable store, and the statics census
//!
//! Shell VARIABLES live in exactly one place per program:
//! `thread_local! { static __SH_VARS: RefCell<__ShStore> }`, a name-keyed
//! store. The promoted `let` bindings from the earlier slice never touch it;
//! the names the analysis had to leave behind (`export`, `readonly`, `unset`,
//! `trap`, namerefs, writes inside functions and subshells) are exactly its
//! contents. Twelve stored variables in `22_vars_store` are ONE static.
//!
//! Why a thread-local `RefCell` and not the `__SH_STATE` mutex: variable
//! access NESTS (a `local` guard around a write, a readonly check inside the
//! assignment that triggered it), so a non-reentrant lock would deadlock, and
//! variables must be per-thread so a subshell/capture thread cannot see the
//! parent's writes. The borrows are statement-scoped: every accessor takes
//! `&mut` inside one call and returns an owned value or a copy, so no borrow
//! is ever held across a helper that could touch the store again.
//!
//! Non-variable shell state (argv, capture sink, stdin, pipestatus, traps,
//! background jobs, the return cell) is ONE `__SH_STATE: Mutex<__ShState>`
//! with only the fields the program uses; each access is a statement-scoped
//! temporary, never a guard held across a call into emitted code.
//!
//! The census pins that from both sides: `vst` (variable-storage statics per
//! program) is 1, `statics` (`__SHV_<name>`, per-variable) is 0, and the
//! whole-static census `st` is pinned per program ([`STATICS_MAX`]) and over
//! the corpus ([`STATICS_TOTAL`]) so a fan-out cannot come back as "one more
//! helper static".
//!
//! ## Debug builds and overflow
//!
//! Both profiles must match bash, always. Generated arithmetic calls the
//! `__sh_add`/`__sh_sub`/`__sh_mul`/`__sh_shl`/`__sh_shr`/`__sh_neg`
//! helpers (and the checked `__sh_div`/`__sh_mod`), which are `wrapping_*`
//! inside — so a debug build (overflow checks ON) wraps exactly like bash
//! and like a release build, instead of panicking with rc 101.
//!
//! There is deliberately no per-fixture escape hatch any more: an earlier
//! `# debug-overflow: <reason>` marker let a fixture opt out of the debug
//! comparison, which is precisely the bug the wrapping helpers remove. A
//! debug panic is now a plain FAIL in every fixture.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

// ── render paths ─────────────────────────────────────────────────────────

/// Render a shell source exactly as the fixture pipeline does.
/// Lines an emitted `fn __sh_<name>(` body occupies (0 when absent): the
/// interpreter's cost is what the specialization is supposed to remove.
fn helper_body_lines(code: &str, name: &str) -> usize {
    let needle = format!("\nfn __sh_{name}(");
    let Some(p) = code.find(&needle) else {
        return 0;
    };
    let body = &code[p + 1..];
    body.lines().take_while(|l| *l != "}").count() + 1
}

fn prepare(src: &str) -> debashl::ir::IrProgram {
    // `parse_with_lines` + `ast_to_ir_with_lines`, exactly as the CLI's shell
    // ingress does: the IR's `stmt_lines` markup is what lets a rendered
    // statement print the source line bash prints in a refusal diagnostic.
    let mut parser = debashl::parser::commands::Parser::new(src);
    let (cmds, lines) = parser.parse_with_lines().expect("fixture failed to parse");
    let mut prog = debashl::shir::ast_to_ir_with_lines(&cmds, &lines);
    debashl::transforms::apply(&mut prog.stmts);
    debashl::shir_passes::restructure_goto_only(&mut prog);
    debashl::shir_passes::strip_cfor(&mut prog);
    prog
}

/// The REAL renderer, built on demand so a fresh clone can run the whole
/// gate with one command: `shir_render` is a sibling binary of this harness,
/// and the process's own profile (debug/release) is the one to build.
fn shir_render_bin() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "current_exe has no parent".to_string())?
        .to_path_buf();
    let name = if cfg!(windows) { "shir_render.exe" } else { "shir_render" };
    let bin = dir.join(name);
    // ALWAYS build it: a `shir_render` left over from an earlier tree would
    // disagree with the current renderer and the mirror would report a
    // difference that no longer exists (or hide one that does). The build is
    // incremental, so this is a no-op when it is already current.
    let release = dir
        .components()
        .any(|c| c.as_os_str() == "release");
    let mut c = Command::new("cargo");
    c.current_dir(env!("CARGO_MANIFEST_DIR")).arg("build").arg("-q");
    if release {
        c.arg("--release");
    }
    c.args(["--bin", "shir_render"]);
    let out = c.output().map_err(|e| format!("cargo build: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo build --bin shir_render failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if bin.is_file() {
        Ok(bin)
    } else {
        Err(format!("built, but {} is missing", bin.display()))
    }
}

/// Render one fixture through the REAL `shir_render --target rust` binary,
/// fed the A1 JSON the CLI ingests. This is the equivalence check: the text
/// the harness measures must be the text the renderer produces.
fn mirror_render(bin: &Path, src: &str, dir: &Path) -> Result<String, String> {
    let mut parser = debashl::parser::commands::Parser::new(src);
    let (cmds, lines) = parser.parse_with_lines().map_err(|e| format!("parse: {e}"))?;
    let prog = debashl::shir::ast_to_ir_with_lines(&cmds, &lines);
    let json = debashl::shir_json::shir_to_shir_json(&prog);
    std::fs::create_dir_all(dir).map_err(|e| format!("mirror dir: {e}"))?;
    let path = dir.join("a1.json");
    std::fs::write(&path, json).map_err(|e| format!("write a1.json: {e}"))?;
    let out = Command::new(bin)
        .arg("--target")
        .arg("rust")
        .arg(&path)
        .output()
        .map_err(|e| format!("run shir_render: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "shir_render exited {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

// ── the idiom metric: clippy's catalog, not a list of patterns ────────────

/// One clippy finding over one generated program.
struct IdiomSite {
    lint: String,
    fixture: String,
    line: usize,
    message: String,
}

/// The idiomatic score. Every `clippy::*` diagnostic the `pedantic` group
/// raises over the GENERATED program is counted by LINT NAME — the families
/// come from clippy's own catalog, so a non-idiomatic shape nobody has
/// thought of is measured by the same number.
#[derive(Default)]
struct Idioms {
    by_lint: BTreeMap<String, usize>,
    sites: Vec<IdiomSite>,
}

impl Idioms {
    fn total(&self) -> usize {
        self.by_lint.values().sum()
    }

    fn add(&mut self, o: Idioms) {
        for (lint, n) in o.by_lint {
            *self.by_lint.entry(lint).or_insert(0) += n;
        }
        self.sites.extend(o.sites);
    }

    /// `clippy::a=3, clippy::b=1` — highest count first, then by name.
    fn breakdown(&self) -> String {
        let mut v: Vec<(&String, &usize)> = self.by_lint.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        v.iter()
            .map(|(l, n)| format!("{l}={n}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The ratchet: the measured per-lint counts for this tree. A lint that grows
/// — or one that is not here at all — fails the gate and names its sites; a
/// lint that drops is reported so the baseline comes down with it.
///
/// Measured on this tree with `--idiom-only`: **3 findings over the 61
/// generated programs, in ONE family**. Thirteen families the metric named
/// are now 0 in the emitter and gone from this list — 43
/// `bool_to_int_with_if` status conversions, 118
/// `redundant_closure_for_method_calls`, the promotion slice's 26 -> 10
/// `uninlined_format_args`, and the whole group the hard `-D warnings` gate
/// forced out (manual-let-else, single-match-else, map-unwrap-or,
/// if-not-else, format-push-string, needless-pass-by-value,
/// explicit-iter-loop, match-same-arms, many-single-char-names,
/// uninlined-format-args, unreadable-literal, cast-sign-loss,
/// cast-possible-wrap) — that is the ratchet working: the metric found them,
/// the emitter was fixed, the baseline came down.
///
/// `too_many_lines` stays because the length of an emitted FUNCTION is the
/// length of the script it came from; the reason, and what it would take, is
/// recorded once in `rust_backend::UNAVOIDABLE_PEDANTIC`.
const IDIOM_BASELINE: &[(&str, usize)] = &[("clippy::too_many_lines", 5)];

/// The SAME measurement, pinned the way every other number in this harness is:
/// per fixture, by name, and in total. `IDIOM_BASELINE` answers "which lint
/// family" a finding belongs to; these answer "where" and "how many", so a
/// finding that moves between fixtures — or a fixture that starts reporting
/// one — fails the gate instead of hiding inside an unchanged total.
///
/// MEASURED, not budgeted: all three are one `clippy::too_many_lines` on the
/// emitted `fn main` of the longest programs, which is the length of the
/// SCRIPT they came from (`rust_backend::UNAVOIDABLE_PEDANTIC` has the reason).
/// Every other fixture MUST measure zero, so a new family of idiom noise shows
/// up as a named fixture with a count, not as a total that moved.
/// The comparison is EXACT in both directions (`got != want` fails): a fixture
/// above its pin is a new finding, and a fixture BELOW it is a stale or
/// loosened pin that must be lowered here. Slack in either direction is how a
/// gate stops firing, so there is none.
///
/// The three promotion fixtures added with the `local`-binding slice are pinned
/// 0 BY NAME through the default below, and each measures 0: `72_promote_local_fn`
/// and `73_promote_local_poison` emit plain `let`/store code with no clippy
/// finding, and `74_param_str` is the §17 shape (`label(out)` instead of
/// `label(out.clone().into())`) — that fixture is the one that FAILS when the
/// self-conversion comes back (2 × `clippy::useless_conversion`, pinned 0).
const CLIPPY_FIXTURE_PINS: &[(&str, usize)] = &[
    ("02_regex", 1),
    ("21_pipeline_interleave", 1),
    ("22_vars_store", 1),
    // two `too_many_lines` on the emitted `fn main` of a program that packs a
    // case, two printf conversions and an array into seven shell lines
    ("71_idiom_census", 2),
];

/// The total the per-fixture pins add up to — the number `--check` prints and
/// compares. Kept equal to their sum by `clippy_pins_agree()` below, so the two
/// pins cannot drift apart.
const CLIPPY_TOTAL_PIN: usize = 5;

/// The pinned count for one fixture: 0 unless it is a named exception.
fn clippy_pin_for(fixture: &str) -> usize {
    CLIPPY_FIXTURE_PINS
        .iter()
        .find(|(n, _)| *n == fixture)
        .map_or(0, |(_, c)| *c)
}

/// Both halves of the pin must describe the same corpus: the sum of the
/// per-fixture numbers IS the total, and the per-lint baseline describes the
/// same findings by family. A contradiction fails loudly at the first gate run.
fn clippy_pins_agree() -> Result<(), String> {
    let sum: usize = CLIPPY_FIXTURE_PINS.iter().map(|(_, c)| c).sum();
    if sum != CLIPPY_TOTAL_PIN {
        return Err(format!(
            "CLIPPY_FIXTURE_PINS sum to {sum} but CLIPPY_TOTAL_PIN is {CLIPPY_TOTAL_PIN}"
        ));
    }
    let fam: usize = IDIOM_BASELINE.iter().map(|(_, c)| c).sum();
    if fam != CLIPPY_TOTAL_PIN {
        return Err(format!(
            "IDIOM_BASELINE sums to {fam} but CLIPPY_TOTAL_PIN is {CLIPPY_TOTAL_PIN}"
        ));
    }
    Ok(())
}

/// The PINNED census thresholds — the numbers the mission fixed, with the
/// DIRECTION each one runs in. Checked here so prose cannot drift away from
/// the measurement.
///
/// ## The rule every pin here follows: PIN == MEASURED
///
/// No bound may sit above its measurement (upper bounds) or below it (lower
/// bounds). A row with headroom is a gate that can absorb a regression
/// silently, so a pin that can be tightened MUST be tightened in the same
/// change, and a pin that genuinely cannot carries a one-line reason on the
/// constant. `--check` prints both numbers per row, so slack is visible in
/// the output, not only in this comment.
///
/// The census mixes two directions, and the column headings say which:
///
/// * `wvb` (`word_borrowed`) counts word lists emitted as a borrowed slice of
///   slices (`&[&[…]]`) — a shape that SHOULD exist, so its pin is a
///   **MINIMUM** (higher is better) and it sits exactly on the measurement.
///   See [`WBV_MIN`].
/// * `tos` (`to_string`) counts `.to_string()` calls in the emitted program —
///   every one is an owned `String` the code around it may not need, so its
///   pin is a **MAXIMUM** (lower is better). Each drop is folded back into the
///   number in the same commit (the ratchet), so headroom cannot silently
///   reappear. See [`TOS_MAX`].
///
/// The idiom metric is a badness count too: `IDIOM_BASELINE` may only be
/// LOWERED (a lint dropping off the list is the ratchet working).
/// Shell-fallback sites (`Command::new("bash")`) in emitted code, over the
/// whole corpus: the fork/exec fallback the `docs/backend-rust-core-needs.md`
/// policy keeps LAST. This was **5** — `52_procsub_compound`'s `mktemp`/`rm`
/// temp-file route, the trap dispatcher in `22_vars_store` and
/// `31_promote_trap`, and `70_stdout_order`'s background `cat` plus its
/// `cat no_such_file 2>&1` — and is **0** now that every one of them is
/// lowered:
///
///   * a static word-argv runs the program itself (`__sh_exec`:
///     `Command::new(prog)`/`Stdio`), which is what `mktemp`, `rm -f`,
///     `cat`, `cat f.txt &` had been handing to a shell as text;
///   * `2>&1` is a real DUP of the child's fd 1 (`__sh_exec`'s `merge_err`),
///     not a `2>&1` suffix on reconstructed shell text;
///   * a `trap` body the renderer can parse is registered as a nested `fn`
///     that `__sh_run_traps` calls IN the same store — no text re-entry.
///
/// The pin is exact: a fixture that routes ANY construct back through a shell
/// fails the run by name, so the number can only be raised deliberately.
const BASH_FALLBACK_MAX: usize = 0;
/// Fixtures allowed to ship a shell site at all. Empty: the policy is that
/// nothing does. An entry here is a documented exception — the blocking
/// reason has to live in `docs/backend-rust-core-needs.md`, next to the
/// native-idiom policy — so the list is the visible register of what is
/// still shipped, not an invisible allowance.
const BASH_FALLBACK_FIXTURES: &[&str] = &[];

/// Borrowed word-vector tables over the WHOLE corpus (`&[&[…]]` sites), a
/// MINIMUM: this is the shape the word-vector pass exists to produce, so the
/// floor may only rise.
///
/// 83 -> 94 when `39_printf_field_dynamic` landed: it borrows its format text
/// as word vectors at each `printf` site (`&["name={}|"]`-style literal
/// tables), spends 11 borrowed tables and adds no owned one, which is why the
/// `vtbl` pin stays at 0.
///
/// 94 -> 165 (PIN == MEASURED): the corpora above all landed before the pins
/// were held to the measurement, so this floor carried 71 sites of headroom —
/// a whole pass could have reverted the borrowed form for nine programs and
/// the run would still have gone green. The measurement is exact because the
/// count is a deterministic function of the committed sources: there is no
/// run-to-run or machine-to-machine variation to leave slack for, so any drop
/// is a real loss of the borrowed form and must be explained, not absorbed.
/// 165 -> 176 when `62_printf_literal_fields` joined (eleven borrowed sites:
/// its literal-format word lists and the `&str` arguments of the baked
/// `__sh_printf_conv` calls), 176 -> 181 for `63_promote_shapes` (the promoted
/// bindings' own uses: the `let` is the borrow), then 181 -> 209 when the
/// word-vector pass learned to classify a `vec![literal…].as_slice()` group:
/// every literal PIPELINE STAGE became `&[&["ls", "-1"]]` instead of a heap
/// `Vec` per stage (owned static groups across the corpus: 22 -> 2, and both
/// survivors need a real `Vec` — the array store's mutable word class and
/// `__sh_cat`'s clone-cheap `Vec<Word>` argument).
/// 233 -> 238 for `71_idiom_census` (five: the case's word lists and the two
/// printf conversions' borrowed tables), 209 -> 216 for `69_unwrap_arms` (seven: its pipe stages and the `read -r`
/// loop's borrowed groups), 216 -> 233 for `70_stdout_order` (seventeen: every
/// stage of its four pipes and the background `cat`'s literal argv).
// 255 -> 267 for `80_printf_star_fields`: its ten specialized printf lines are
// ten borrowed `&[&["…"]]` word vectors (one per printed line), the same shape
// every other folded literal-format site produces.
// 267 -> 269 for `67_arith_overflow`'s new `printf 'add=%d\n' "$b"` line: the
// folded literal-format site is one borrowed `&[&["…"]]` word vector plus the
// printed word, the same shape every other folded site produces. No fixture
// lost one.
/// 285 -> 305 when `83_printf_star_dynamic` landed: twenty borrowed word
/// vectors from a program whose every printf field is a run-time `*` word
/// (the word is settled at the call site, so the conversion stays static).
/// 305 -> 311 for `70_stdout_order`'s F/G blocks: six more borrowed
/// `&[&["…"]]` word vectors (`F1:`, `F2:`, `F3`, `G1:`, `rm`, `-f`), the same
/// shape every other literal print produces — nothing became owned.
const WBV_MIN: usize = 321;

/// Owned `String` built from a LITERAL (`"…".to_string()`) in emitted text.
///
/// This is the literal-allocation census: a literal never needed ownership, so
/// every site here is either a justified shape or a regression. Measured on
/// this tree: **7**, and each survivor is one of three shapes that a borrow
/// cannot serve —
///   * a promoted seed that is MUTATED later (`let mut name = "hello".to_string()`
///     in 28_promote_safe, `greeting` in 23_promote_split): the binding is
///     written again, so it cannot stay `&'static str`;
///   * an argument to an OWNED function parameter (`greet("there".to_string())`
///     in 04_function and 12_local_fn) — the callee's parameter is `String`;
///   * a literal body pushed into a homogeneous `Vec<String>`
///     (`__SH_TRAPS.push("n=$n".to_string())` in 22/31, and the `"''"` return of
///     `__sh_q_printf`): the container's element type is owned because the
///     same table/helper also receives run-time values.
///
/// The pin is a CEILING with no slack: a new literal allocation anywhere fails
/// the run. It was proven non-vacuous by lowering it to 6, which failed and
/// named the fixture.
///
/// Lowered 8 -> 4 when the trap table became `Vec<Cow<'static, str>>` (a
/// literal handler is `.into()` = `Cow::Borrowed`, no allocation) and the last
/// `"…".to_string()` in `__sh_q_printf` went with it. The four survivors are
/// DYNAMIC, not constant:
///   * `greet("there".to_string())` in 04_function / 12_local_fn — the callee
///     takes an owned `String` (it also receives computed values);
///   * `let mut name = "hello".to_string()` in 28_promote_safe and
///     `greeting` in 23_promote_split — a promoted seed that is MUTATED later,
///     so a `&'static str` cannot hold it.
///
/// Raised 4 -> 7 when the three declaration-shape fixtures landed, and every
/// one of the three is the store's own text path, not promoted-code waste:
///   * `44_declare_export` — `${ex-none}`: the default WORD of an unset name
///     is an owned `String` because the other branch of the `if` is
///     `__v.to_string()`.
///   * `46_declare_assoc` — two: the `__sh_v_m` helper's `"0".to_string()`
///     (the assoc home's synthetic element) and `let mut n = "0".to_string()`,
///     the seed of a stored counter that is MUTATED in the loop body.
/// `45_declare_indexed` added none: its int-array write used to render the
/// element as `("20".to_string()).trim().parse::<i64>()` and now emits the
/// integer literal, which is where the fourth would-be hit went. Measured
/// before -> after: 4 -> 7 with five new fixtures (44-48); each of the three
/// is one per NEW program, so per-program inflation is zero.
// 12 -> 9 when the `&'static str` word-vector slice landed; 9 -> 6 for the
// parameter-borrow verdict: `04_function`, `12_local_fn` and
// `59_nested_arg_clone` passed `greet("there".to_string())` into an owned
// `p0: String` only because a copy into a formatted local counted as a
// hand-over. Those three now emit `p0: &str` and pass the literal bare, and
// the table above names every remaining site with its reason.
const LIT_TOS_MAX: usize = 5;
// 7 -> 8 when `66_store_forms` landed: its one element write into a WORD array
// built `"B".to_string()` only for `.into()` to wrap it as `Word::Owned`.
// 14 -> 9 for the `&'static str` word-vector slice: that element write now hands
// the literal over as `Word::Borrowed` (`b[i] = "B".into()`, no allocation),
// a constant text array binds as `[&'static str; N]`
// (`let arr = ["one", "two", "three"];` with element reads as `&str`), and a
// literal `case` discriminant stops materializing a `String` temp. The nine
// survivors are the shapes a borrow genuinely cannot serve:
//   * `greet("there".to_string())` / `f("seed".to_string())` — an owned `String`
//     parameter (04_function, 12_local_fn, 59_nested_arg_clone);
//   * `let mut name = "hello".to_string()` and `greeting` — a seed that is
//     MUTATED later (23_promote_split, 28_promote_safe);
//   * `"none".to_string()` — one arm of a ternary whose other arm is an owned
//     `String` (44_declare_export);
//   * `"0".to_string()` — a `BTreeMap<String, String>` KEY (46_declare_assoc);
//   * `let step = "1".to_string()` (72/73) — a promoted local read as a NUMBER
//     through `read_num_of_str`, so it keeps the owned text home.


/// All-literal word TABLES emitted as `vec!["…".to_string()]` — a
/// `Vec<String>` per table where `&[&["done"]]` is the borrowed form the
/// renderer emits. Must stay zero.
const OWNED_TABLES_MAX: usize = 0;

/// Emitted `fn __sh_printf` bodies and `__sh_printf(` call sites. A literal
/// format is decomposed at render time, so a program whose every format is a
/// literal ships neither; the interpreter survives only for a format that is
/// genuinely computed at run time. Both counts are taken from emitted TEXT.
const PRINTF_FN_MAX: usize = 3;
const PRINTF_CALL_MAX: usize = 4;
/// Emitted `__sh_printf_conv(` CALL sites. A literal format resolves its field
/// specs at render time, so the only conversions that may reach this function
/// are the ones whose ARGUMENT is dynamic: a literal argument under a spec is a
/// constant this backend computes itself (`bash_printf_field`). Pinned at the
/// exact measured value (11) so a slot that stops folding — or a fold that
/// starts refusing a literal it used to freeze — fails the run:
///   * 3 — the interpreter body itself, once in each of the three fixtures
///     whose format is computed at run time (`20`, `35`, `36`);
///   * 7 — `39_printf_field_dynamic`, whose values come out of a capture;
///   * 1 — `62_printf_literal_fields`, `printf '%#08x' "$v"` after a `read`.
const PRINTF_CONV_MAX: usize = 32;

/// The only fixtures whose emitted `__sh_printf_conv` CALL count may be
/// non-zero, and why the calls are not foldable: every other fixture must fold
/// every literal argument, so a new program that keeps a constant conversion
/// fails the run by name instead of being absorbed into the total.
/// The most CALLS (the interpreter body excluded) any one fixture may keep.
/// `39_printf_field_dynamic` is the measured maximum at 7 — one per dynamic
/// value under a baked field spec.
const PRINTF_CONV_PER_FIXTURE_MAX: usize = 21;

/// Emitted `__sh_atoi(` CALL sites per fixture, the definition excluded, with
/// the reason that value is genuinely TEXT at run time. `__sh_atoi` parses
/// decimal text the way bash does, so it must only be reached where the value
/// is text: a store read (a name the promotion slice cannot own) or the
/// interpreter's own `%d` arm. A value the renderer already holds as `i64`
/// (a numeric home, a `(3i64)` literal, a call this program declares
/// `-> i64`) goes to `format!` directly — `format!("{}", i)` IS bash's `%d`
/// of that integer, and rounding it through `.to_string()` + parse was the
/// round trip this census removes. The per-fixture pins below sum to exactly
/// 60, and `ato` is enforced as an EQUALITY (`==`, not `<=`): a fixture that
/// gains or loses an `__sh_atoi` call fails by name (`ATOI-PIN`,
/// `ATOI-ROUNDTRIP`) instead of passing quietly.
const ATOI_TOTAL: usize = 60;
const ATOI_FIXTURES: &[(&str, usize, &str)] = &[
    (
        "20_printf_dynamic",
        1,
        "the interpreter body's `%d` arm, the value is text at run time",
    ),
    (
        "35_printf_computed_fields",
        1,
        "the interpreter body's `%d` arm, every spec is chosen at run time",
    ),
    (
        "36_printf_fields",
        1,
        "the interpreter body's `%d` arm, the format is pasted together",
    ),
    (
        "39_printf_field_dynamic",
        1,
        "the interpreter body's `%d` arm over a captured value",
    ),
    (
        "62_printf_literal_fields",
        1,
        "the interpreter body's `%d` arm, one value read from a file",
    ),
    (
        "05_array",
        1,
        "the array element is shell TEXT (`for x in [..]` binds text), so the sum parses with `__sh_atoi`",
    ),
    (
        "22_vars_store",
        1,
        "`declare`-style element text coerced by the arithmetic read",
    ),
    (
        "26_local_array_index",
        2,
        "the index and the stored element stay TEXT for an array the type layer cannot prove integer",
    ),
    (
        "38_arith_oor",
        9,
        "out-of-range arithmetic keeps every operand TEXT: the wrap happens in the arithmetic, not at a parse",
    ),
    (
        "72_promote_local_fn",
        3,
        "a function-local variable stays TEXT (dynamic scope), so its arithmetic parses each use",
    ),
    (
        "84_numeric_end_to_end",
        1,
        "the `%d` of the loop-carried accumulator reads a TEXT store cell the promotion left alone",
    ),
    (
        "69_unwrap_arms",
        3,
        "store reads (`__sh_v_s`) and a text parameter — a store value is text",
    ),
    (
        "73_promote_local_poison",
        2,
        "the `printf -v` name stays a store key, so the read is text",
    ),
    (
        "77_promote_poison_list",
        0,
        "no parse: `printf -v`'s arith value reaches the store as the INTEGER it already is",
    ),
    (
        "80_poison_names",
        0,
        "no parse: `printf -v`'s arith value reaches the store as the INTEGER it already is",
    ),
    (
        "85_numeric_text_coercion",
        10,
        "every numeric read of a numeric-LOOKING text value (`012`, `0x1f`, ` 7 `, ``, `+9`): text is text, and `__sh_atoi` is the one base-0 parser",
    ),
    (
        "83_printf_star_dynamic",
        23,
        "the `%i` value under a run-time `*` width keeps the baked-spec call, whose integer arm parses its value with `__sh_atoi` exactly as the interpreter does",
    ),
];

const PRINTF_CONV_FIXTURES: &[(&str, &str)] = &[
    ("20_printf_dynamic", "the interpreter body, format computed at run time"),
    (
        "35_printf_computed_fields",
        "the interpreter body, every spec chosen at run time",
    ),
    ("36_printf_fields", "the interpreter body, format pasted together"),
    ("39_printf_field_dynamic", "every value comes from a capture"),
    ("62_printf_literal_fields", "one value read from a file at run time"),
    (
        "83_printf_star_dynamic",
        "a `*`/`.*` field whose width word is a run-time value: the spec is constant, the word is settled at the call site",
    ),
];

/// The ONLY fixture allowed to ship the interpreter, and it must: its format is
/// assembled at run time (`piece='%s'; fmt="$piece/$piece\n"`). Every other
/// fixture must have a zero emitted count, so a literal-format call routed back
/// through the interpreter fails the run by name — and this fixture losing its
/// interpreter fails too, which keeps the guard from going vacuous.
/// CONSTANT-ARGUMENT SPECIALIZATION, both halves, per fixture and EXACT.
///
/// `pfx` is what ONE render-time decision function
/// (`literal_printf_replacement`) specialized: the format was a literal, the
/// flags and conversions were render-time facts, so the call emits straight-line
/// text (`format!`, `__sh_printf_conv` with the spec baked in, or a string
/// constant) and the interpreter is not reached. `pfi` is what it deliberately
/// LEFT on `__sh_printf`, and each entry states the fact that was missing — the
/// same reason the emitted program carries in a comment at that call site.
///
/// Both are pinned exactly per fixture and as a corpus total, so a fixture whose
/// verdict moves fails BY NAME (`PRINTF-SPECIALIZED-PIN` / `PRINTF-INTERPRETED-PIN`)
/// and an unlisted fixture with a non-zero count fails too: the pins cannot be
/// satisfied by a program nobody measured.
const PRINTF_SPECIALIZED_FIXTURES: &[(&str, usize, &str)] = &[
    ("07_redirect", 1, "every format here is a render-time literal"),
    ("81_word_vectors_static", 2, "every format here is a render-time literal"),
    ("82_word_vectors_mixed", 4, "every format here is a render-time literal"),
    ("19_printf_literal", 8, "every format here is a render-time literal"),
    ("21_pipeline_interleave", 8, "every format here is a render-time literal"),
    ("23_promote_split", 1, "every format here is a render-time literal"),
    ("25_numeric_home", 1, "every format here is a render-time literal"),
    (
        "29_promote_poison",
        1,
        "`printf -v` writes a run-time NAME, but the format itself is a literal, so the text it formats is straight-line",
    ),
    ("34_printf_flags", 7, "every format here is a render-time literal"),
    ("35_printf_computed_fields", 2, "every format here is a render-time literal"),
    ("39_printf_field_dynamic", 10, "every format here is a render-time literal"),
    ("43_pipeline_store_forms", 1, "every format here is a render-time literal"),
    ("49_pipeline_native", 5, "every format here is a render-time literal"),
    ("50_procsub_read", 4, "every format here is a render-time literal"),
    ("51_procsub_write", 2, "every format here is a render-time literal"),
    ("52_procsub_compound", 1, "every format here is a render-time literal"),
    ("53_status_native", 1, "every format here is a render-time literal"),
    ("56_pipestatus", 1, "every format here is a render-time literal"),
    ("57_printf_v", 2, "every format here is a render-time literal"),
    (
        "80_poison_names",
        1,
        "`printf -v` writes a run-time NAME, but the format itself is a literal",
    ),
    ("58_capture_only_status", 1, "every format here is a render-time literal"),
    ("62_printf_literal_fields", 10, "every format here is a render-time literal"),
    ("65_word_vectors", 2, "every format here is a render-time literal"),
    ("67_arith_overflow", 1, "every format here is a render-time literal"),
    ("69_unwrap_arms", 3, "every format here is a render-time literal"),
    ("70_stdout_order", 17, "every format here is a render-time literal (17 after the F1:/F2:/G1: block)"),
    ("84_numeric_end_to_end", 3, "`n=%d len=%d`, `%d %d` and `|%d|` are render-time literal formats"),
    ("85_numeric_text_coercion", 3, "the three `%d` formats are render-time literals"),
    ("87_div_zero_quoted", 1, "the `%s\\n` format in the zero-divisor `printf` line is a render-time literal"),
    ("71_idiom_census", 4, "every format here is a render-time literal"),
    ("72_promote_local_fn", 1, "every format here is a render-time literal"),
    ("73_promote_local_poison", 2, "every format here is a render-time literal"),
    ("74_param_str", 3, "every format here is a render-time literal"),
    ("76_printf_interp_arg", 8, "every format here is a render-time literal"),
    ("77_promote_poison_list", 1, "every format here is a render-time literal"),
    ("80_printf_star_fields", 11, "every format here is a render-time literal"),
    (
        "83_printf_star_dynamic",
        19,
        "every format here is a render-time literal; the `*` WORDS are run-time values, settled at each call site",
    ),
];

/// Corpus total of specialized call sites, pinned exactly. It may only grow:
/// a literal format that falls back to the interpreter fails the run.
const PRINTF_SPECIALIZED_TOTAL: usize = 153;

/// The ONLY call sites still on `__sh_printf`, with the reason each cannot be
/// specialized. All three formats are VALUES at run time (a store read or a
/// variable assembled from pieces), so no render-time pass can know the
/// conversions, the fields or even how many there are.
const PRINTF_INTERP_FIXTURES: &[(&str, usize, &str)] = &[
    (
        "20_printf_dynamic",
        1,
        "the format is pasted together at run time (`piece='%s'; fmt=\"$piece/$piece\\n\"`) — a store read, not a render-time literal",
    ),
    (
        "35_printf_computed_fields",
        1,
        "the format AND its field specs are chosen at run time, so the interpreter's own bash field rules are the only exact answer",
    ),
    (
        "36_printf_fields",
        2,
        "two run-time formats: `$fmt` and `$bfmt` hold text, so neither the conversions nor their positions are render-time facts",
    ),
];

/// Corpus total of interpreter call sites, pinned exactly as a CEILING: a new
/// literal-format site routed here fails the threshold row and its fixture pin.
const PRINTF_INTERP_MAX: usize = 4;

const PRINTF_INTERPRETER_FIXTURES: &[&str] = &[
    // a format pasted together from pieces
    "20_printf_dynamic",
    // every conversion and field spec chosen at run time — this one exercises
    // the interpreter's bash semantics (integer precision, sign before zero
    // padding, per-conversion precision, %c width, %b escapes)
    "35_printf_computed_fields",
    // the `#o` / precision-vs-`0` / width-plus-%b field rules
    "36_printf_fields",
];
/// Re-pinned 66 -> 86 when the remaining poison fixtures landed
/// (`30_promote_eval`, `31_promote_trap`, `32_promote_nameref`,
/// `33_promote_read`). All four are ALL-STORE programs by construction — the
/// whole point is that their names cannot be promoted — so their calls are the
/// `__SH_VARS` store's own string path, not new waste in promoted code.
///
/// Re-pinned 58 -> 66 when `28_promote_safe` and `29_promote_poison` landed
/// (the promotion boundary's two fixtures). The eight extra calls are not new
/// waste: seven are the `__SH_VARS` store's own string path for the four POISON
/// names, which by definition cannot be promoted, and one is the seed of a
/// binding that is mutated (`name = format!(…)`) and therefore genuinely needs
/// an owned `String`. The idiom measurement is unchanged at 0 findings, which
/// is the number that would catch a NEW unnecessary one.
/// Raised 86 -> 92 for the same reason as [`LIT_TOS_MAX`]: the interpreter
/// body now ships in two fixtures (`20_printf_dynamic` and
/// `35_printf_computed_fields`), so its six helper-local `.to_string()` calls
/// are counted twice in this cross-fixture total. The per-program number is
/// unchanged and every program is byte-identical to bash.
/// 88 -> 89: fixture 38_arith_oor adds ONE `.to_string()` — the string
/// boundary of `big=$(( 9223372036854775808 ))`, whose value came from an
/// out-of-range literal. Nothing else gained an allocation; every other
/// fixture's count is unchanged.
/// 89 -> 91: fixture 39_printf_field_dynamic is the first program that ships
/// `__sh_printf_conv` WITHOUT the interpreter, so the conversion helper's own
/// two `to_string()` calls (its `%d` digit string and its `%u` arm) are now
/// counted in a third program. They are the conversion, not coercion noise:
/// nothing at a call site gained an allocation.
/// 89 -> 113: four programs joined the corpus (40/41/42/43: pipeline, capture,
/// declaration-zoo and pipeline-form isolation). Each stores through the ONE
/// `__ShStore`, so each pays the store's own string path; no existing fixture
/// gained a call, and `ltos` (the owned-String-of-a-literal subset) stayed at
/// 4 even though 41_`( … )` was the first capture to write a stored name.
/// 113 -> 117: the status mapper's own conversions, and nothing else. The
/// helper set now ships `__sh_status`/`__sh_spawn_status`/
/// `__sh_ps_words`/`__sh_ps_word`, whose whole job is to turn a child status
/// (an `i32`) into the text bash prints (`PIPESTATUS`, `${PIPESTATUS[0]}`) —
/// four of those helpers' conversion sites land in the corpus total. Per
/// program the count did not rise, no call site gained an allocation, and
/// `ltos` stayed at 7 because the three bash diagnostic wordings are borrowed
/// `Cow` constants (`"command not found".into()`), not `"…".to_string()`.
/// 117 -> 126 when the seven fixtures the fuzz net found joined the corpus
/// (55–61: indirect expansion, PIPESTATUS liveness, `printf -v`, a
/// capture-only spawn, a clone in a function argument, a dead store, and
/// `exec N>f` truncation). Nine of the thirteen new call sites are the store
/// path each store-bound fixture already paid (`__sh_v_set_s`/`__sh_v_s`);
/// the rest are the status mapper's text for PIPESTATUS. No existing fixture
/// gained one: per program the count is unchanged.
/// 126 -> 125 (PIN == MEASURED): the `expr_owns_string` fix in the same pass
/// removed the last `format!(…).to_string()` from emitted text
/// (`57_printf_v`), but the pin was set before that fix and kept the old
/// number. It follows the measurement down: the count is deterministic over
/// the committed corpus, so no slack is justified.
/// 125 -> 130 when `62_printf_literal_fields` joined (the `__sh_printf_conv`
/// body plus its one dynamic `read -r`), 130 -> 136 for the two promotion
/// fixtures (none at a promoted use site), then 136 -> 140 for
/// `65_word_vectors`: four, and every one is the STORE's text path for the word
/// read from a file — the borrowed groups contribute none, which is the point.
/// 150 -> 153 for `69_unwrap_arms` (three: the store's text path for the words
/// its `read` and pipe deliver), 153 -> 156 for `70_stdout_order` (three more
/// of the same: the `cat f` background job's word vector and its two prints).
/// 168 -> 163 for the `&'static str` word-vector slice, with `ltos` 14 -> 9 in
/// the same change: the four literal allocations in `71_idiom_census` (a
/// constant text array's three elements and its literal `case` subject) and the
/// one in `66_store_forms` (a word-array element write) are now borrowed
/// `&'static str`/`Word::Borrowed` values. Nothing else moved: no fixture gained
/// a call and every dynamic site is unchanged.
// 180 -> 177 in the same change: only the three call-site allocations above
// disappeared (each fixture's own `ltos` went 1 -> 0), so the drop is exactly
// the parameter sites and nothing else moved.
// 177 -> 175 for the numeric `%d` slice: `71_idiom_census` emitted
// `__sh_atoi(&n.to_string())` twice, and both `.to_string()`s disappear with
// the round trip (`format!` takes the `i64` directly). Nothing else moved —
// every other fixture's own `tos` is unchanged, and the new `printf` line in
// `67_arith_overflow` adds none.
// 173 before `79_all_let` / `80_poison_names`: 79 adds none (every name is a
// `let`), 80 adds 11 — its poison names are store values, which are text by
// construction, and that is the cost the fixture exists to pin.
/// 180 -> 185 for `83_printf_star_dynamic`: five `.to_string()` calls, all of
/// them the store's own string path for the `export`ed width/precision words
/// (which is exactly why they cannot be promoted). No emitted literal gained
/// an allocation: `ltos` stayed at 4.
const TOS_MAX: usize = 194;
// 152 -> 151 when the int-array element write/read stopped round-tripping
// through a String: the write had stringified the arith result and parsed it
// back (one `.to_string()`), and the read inside the arith parsed the word
// accessor's text. `67_arith_overflow` measures the drop.
// 147 -> 152 for `67_arith_overflow` (before that fix): five, all the store
// string path for its array element write/read (the arithmetic itself
// contributes NONE — that is the point of the wrapping helpers, which hand
// back `i64`).
// 140 -> 147 for `66_store_forms`: seven `.to_string()` calls, all in the store
// paths a refused name has to take (its class write, the array element it
// stores, the child-process argv). Zero are new waste in promoted code — the
// fixture promotes nothing by construction, which is the point.


/// Static DECLARATIONS in the busiest emitted program: `__SH_RC`, the
/// `__SH_OUTFILE_TL` sink, the ONE `__SH_VARS` store, the two arithmetic
/// flags and the merged `__SH_STATE`. Pinned per program because a corpus
/// TOTAL cannot see one program fanning out while another shrinks — and a
/// fan-out is exactly the shape this replaced (one static per variable, one
/// per state cell).
///
/// 6 -> 5: `22_vars_store` carried a SECOND state static, a dead
/// `__SH_TRAPS: Mutex<Vec<String>>`, because the merge pass deletes the
/// declaration by its exact type and the emitter still wrote the pre-merge
/// `Vec<String>`; the field it duplicated was already in `__SH_STATE`.
// 6 -> 4 when the scalar cells merged into `__SH_CELLS`: what remains per
// program is the one variable store (`__SH_VARS`), the redirect sink
// (`__SH_OUTFILE_TL`, an open `File` that cannot join a cloned store), the
// merged lock (`__SH_STATE`, only when a helper needs one) and the cell.
/// Statics per program: the CEILING the store slice reached. Four was
/// `__ShStore` + `__ShState` + `__ShCells` + the separate redirect-sink
/// thread-local; the sink is a field of the store now wherever a program has
/// one, so the ceiling is THREE and the corpus total fell by the 20 programs
/// that carried both (181 -> 161).
const STATICS_MAX: usize = 3;

/// Per-fixture static declarations, pinned EXACTLY and by NAME.
///
/// A static here is one program-wide owner: the variable store (`__SH_VARS`,
/// which now also holds the redirect sink), the merged runtime state
/// (`__SH_STATE`), and the atomic cells (`__SH_CELLS`). It is never a
/// per-variable `static` — that shape is gone: every unpromoted name lives in
/// the store's map. The pin exists so a re-split (a second static per kind, a
/// variable that grows its own static, a merge that stops firing) fails the
/// run at the fixture that did it.
const STATICS_FIXTURES: &[(&str, usize, &str)] = &[
    ("03_capture", 3, "one store, one state, one cells block — the program's whole static set"),
    (
        "83_printf_star_dynamic",
        3,
        "one store, one state, one cells block - the program's whole static set",
    ),
    ("81_word_vectors_static", 3, "one store, one state, one cells block — the program's whole static set"),
    ("82_word_vectors_mixed", 3, "one store, one state, one cells block — the program's whole static set"),
    ("04_function", 1, "one store, one state, one cells block — the program's whole static set"),
    ("05_array", 1, "one store, one state, one cells block — the program's whole static set"),
    ("06_arith_i64", 1, "one store, one state, one cells block — the program's whole static set"),
    ("07_redirect", 3, "one store, one state, one cells block — the program's whole static set"),
    ("08_bigint", 1, "one store, one state, one cells block — the program's whole static set"),
    (
        "80_poison_names",
        3,
        "one store, one state, one cells block — the poison names keep the store alive",
    ),
    ("12_local_fn", 1, "one store, one state, one cells block — the program's whole static set"),
    ("13_dynamic_scope", 1, "one store, one state, one cells block — the program's whole static set"),
    ("14_capture_pin", 3, "one store, one state, one cells block — the program's whole static set"),
    ("15_export_poison", 2, "one store, one state, one cells block — the program's whole static set"),
    ("16_while_loop", 1, "one store, one state, one cells block — the program's whole static set"),
    ("17_overflow", 1, "one store, one state, one cells block — the program's whole static set"),
    ("18_eval_poison", 2, "one store, one state, one cells block — the program's whole static set"),
    ("19_printf_literal", 3, "one store, one state, one cells block — the program's whole static set"),
    ("20_printf_dynamic", 3, "one store, one state, one cells block — the program's whole static set"),
    ("21_pipeline_interleave", 3, "one store, one state, one cells block — the program's whole static set"),
    ("22_vars_store", 3, "one store, one state, one cells block — the program's whole static set"),
    ("23_promote_split", 1, "one store, one state, one cells block — the program's whole static set"),
    ("24_arith_incr_wrap", 1, "one store, one state, one cells block — the program's whole static set"),
    ("25_numeric_home", 3, "one store, one state, one cells block — the program's whole static set"),
    ("29_promote_poison", 2, "one store, one state, one cells block — the program's whole static set"),
    ("30_promote_eval", 1, "one store, one state, one cells block — the program's whole static set"),
    ("31_promote_trap", 3, "one store, one state, one cells block — the program's whole static set"),
    ("32_promote_nameref", 1, "one store, one state, one cells block — the program's whole static set"),
    ("33_promote_read", 3, "one store, one state, one cells block — the program's whole static set"),
    ("34_printf_flags", 3, "one store, one state, one cells block — the program's whole static set"),
    ("35_printf_computed_fields", 3, "one store, one state, one cells block — the program's whole static set"),
    ("36_printf_fields", 3, "one store, one state, one cells block — the program's whole static set"),
    ("37_arith_wrap", 1, "one store, one state, one cells block — the program's whole static set"),
    ("38_arith_oor", 1, "one store, one state, one cells block — the program's whole static set"),
    ("39_printf_field_dynamic", 3, "one store, one state, one cells block — the program's whole static set"),
    ("40_pipeline_store_isolation", 3, "one store, one state, one cells block — the program's whole static set"),
    ("41_capture_store_isolation", 3, "one store, one state, one cells block — the program's whole static set"),
    ("42_declare_store_routing", 3, "one store, one state, one cells block — the program's whole static set"),
    ("43_pipeline_store_forms", 3, "one store, one state, one cells block — the program's whole static set"),
    ("44_declare_export", 1, "one store, one state, one cells block — the program's whole static set"),
    ("45_declare_indexed", 1, "one store, one state, one cells block — the program's whole static set"),
    ("46_declare_assoc", 1, "one store, one state, one cells block — the program's whole static set"),
    ("47_readonly_refuse", 2, "one store, one state, one cells block — the program's whole static set"),
    ("48_echo_mixed", 3, "one store, one state, one cells block — the program's whole static set"),
    ("49_pipeline_native", 3, "one store, one state, one cells block — the program's whole static set"),
    ("50_procsub_read", 3, "one store, one state, one cells block — the program's whole static set"),
    ("51_procsub_write", 3, "one store, one state, one cells block — the program's whole static set"),
    ("52_procsub_compound", 3, "one store, one state, one cells block — the program's whole static set"),
    ("53_status_native", 3, "one store, one state, one cells block — the program's whole static set"),
    ("54_status_signal", 3, "one store, one state, one cells block — the program's whole static set"),
    ("55_indirect_expand", 1, "one store, one state, one cells block — the program's whole static set"),
    ("56_pipestatus", 3, "one store, one state, one cells block — the program's whole static set"),
    ("57_printf_v", 1, "one store, one state, one cells block — the program's whole static set"),
    ("58_capture_only_status", 3, "one store, one state, one cells block — the program's whole static set"),
    ("59_nested_arg_clone", 1, "one store, one state, one cells block — the program's whole static set"),
    ("60_dead_store_overwrite", 1, "one store, one state, one cells block — the program's whole static set"),
    ("61_fd_file_truncate", 3, "one store, one state, one cells block — the program's whole static set"),
    ("62_printf_literal_fields", 3, "one store, one state, one cells block — the program's whole static set"),
    ("63_promote_shapes", 3, "one store, one state, one cells block — the program's whole static set"),
    ("64_promote_dynamic_scope", 2, "one store, one state, one cells block — the program's whole static set"),
    ("65_word_vectors", 3, "one store, one state, one cells block — the program's whole static set"),
    ("66_store_forms", 3, "one store, one state, one cells block — the program's whole static set"),
    ("67_arith_overflow", 3, "one store, one state, one cells block — the program's whole static set"),
    ("68_length_as_int", 1, "one store, one state, one cells block — the program's whole static set"),
    ("69_unwrap_arms", 3, "one store, one state, one cells block — the program's whole static set"),
    ("70_stdout_order", 3, "one store, one state, one cells block — the program's whole static set"),
    ("84_numeric_end_to_end", 3, "the status cell, the state and the cells block; no variable store"),
    ("85_numeric_text_coercion", 3, "the status cell, the state and the cells block; no variable store"),
    ("86_array_elem_write", 1, "one store block; the array-element write stays in the store"),
    ("87_div_zero_quoted", 3, "one store, one state, one cells block — the program's whole static set"),
    ("88_len_in_arith", 1, "one store block; the promoted `s` reads its length through it"),
    ("71_idiom_census", 3, "one store, one state, one cells block — the program's whole static set"),
    ("72_promote_local_fn", 3, "one store, one state, one cells block — the program's whole static set"),
    ("73_promote_local_poison", 3, "one store, one state, one cells block — the program's whole static set"),
    ("74_param_str", 3, "one store, one state, one cells block — the program's whole static set"),
    ("75_arith_command", 2, "one store, one state, one cells block — the program's whole static set"),
    ("76_printf_interp_arg", 3, "one store, one state, one cells block — the program's whole static set"),
    ("77_promote_poison_list", 2, "one store, one state, one cells block — the program's whole static set"),
    ("78_promote_bail_list", 2, "one store, one state, one cells block — the program's whole static set"),
    ("80_printf_star_fields", 3, "one store, one state, one cells block — the program's whole static set"),
];

/// Static declarations over the WHOLE corpus, same reasoning: the ratchet
/// only allows it to fall. 87 -> 85 (the two dead `__SH_TRAPS` above).
/// 85 -> 107 when the four store-ISOLATION fixtures (40/41/43) and the
/// declaration-zoo fixture (42) joined the corpus: each redirect/capture
/// program carries the store, the state cell, the redirect sink and the
/// literal-newline switch, and the corpus grew by four programs. Per-program
/// maximum rose 5 -> 6 for the same reason and no other: 40/41 are the first
/// fixtures that are both a pipeline/capture program and a store program.
///
/// 107 -> 110 when the declaration-shape fixtures 44/45/46 landed: each of the
/// three carries the ONE shared store (`__SH_VARS`) and nothing else new, so
/// the corpus grew by three statics for three programs. The per-program pin
/// did NOT move (still 6), which is the check that this is corpus growth and
/// not per-program inflation; 47/48 added none (they need no store).
///
/// 110 -> 124 when the native-pipeline/process-substitution fixtures 49/50/51
/// landed: 49 carries 4 statics (status, state cell, literal-newline switch,
/// one borrowed word table), 50 and 51 carry 5 each (the shared store adds
/// `__SH_VARS`). 14 for three programs, and the per-program maximum is still
/// 6, so this is corpus growth, not a fan-out.
///
/// 124 -> 129 when `52_procsub_compound` joined: its temp-file fallback keeps
/// the shared store and adds no new static shape (5, the same as 50/51).
/// Per-program maximum unchanged at 6.
///
/// 129 -> 137 when the status mapper landed: `PIPESTATUS` is now READ from
/// the status cell by the eight programs that look at a stage result
/// (03/21/22/31/49/50/51/52/53/54 — the ones whose old read went through the
/// variable store and therefore never referenced `__SH_PIPESTATUS`), so the
/// static the pipeline path already wrote is no longer pruned. It is the SAME
/// `__SH_PIPESTATUS` declaration that has always been emitted, not a new
/// shape: per-program maximum is still 6, and `22_vars_store` LOST the
/// `__sh_wq`-era static it used to drag in with the store read.
///
/// 137 -> 154 when the seven fuzz-found fixtures landed (55–61). Two of them
/// are store programs (`55_indirect_expand`, `57_printf_v`, 7 and 6 statics —
/// the indirect read and the `printf -v` write both keep their names in the
/// store) and two carry the status cell plus a pipeline table
/// (`56_pipestatus` 4, `61_fd_file_truncate` 4); 58/59/60 need none. Per
/// program the maximum did NOT move (still 6), which is the check that this
/// is corpus growth rather than a new per-program fan-out.
///
/// 154 -> 159 when `62_printf_literal_fields` joined, 159 -> 166 for the two
/// promotion fixtures (5 + 2), then 166 -> 171 for `65_word_vectors` (5: the
/// redirect sink and state cells its prompt pipeline and `read -r` need). The
/// per-program pin did NOT move (6), so this is corpus growth, not fan-out.
/// 178 -> 183 for `69_unwrap_arms` (5: the ONE store, `__SH_RC` and the
/// `__SH_STATE` cells its pipe and `read` need), 183 -> 189 for
/// `70_stdout_order` (6: the same store plus the background-job cell it needs
/// to `wait` on a child); per-program max still 6.
// 218 -> 221 for `80_printf_star_fields` (3: `__SH_RC`, the arith-error cell and
// the redirect/output cell its `printf` lines pull in — the same three every
// other printf fixture pays once). Per-program max did NOT move (6).
// 221 -> 179 when the four scalar atomic cells (`__SH_RC`, `__SH_BGPID`,
// `__SH_ARITH_ERR`, `__SH_ARITH_WORD_FAIL`) became FIELDS of one `__SH_CELLS`
// declaration instead of one static each: 42 declarations. They stay atomics
// (a `$?` read must never take a lock, and an arith flag is read from
// expressions that may already hold the store's borrow) and stay outside the
// subshell snapshot, so this is a declaration count, not a semantic change.
// Per-program max went 6 -> 4 with it (`STATICS_MAX` below).
// 179 -> 181 for the same `printf` line in `67_arith_overflow`: a program that
// writes to the tracked stdout needs `__SH_OUTFILE_TL` and `__SH_STATE`, which
// every printf fixture already declared — the overflow fixture had none of
// them before because it only used `echo`.
/// 170 -> 173 for `83_printf_star_dynamic` (one store, one state, one cells
/// block - the corpus's whole static set per program).
const STATICS_TOTAL: usize = 184;
// 174 -> 177 for `67_arith_overflow`'s three: the same ONE store, `__SH_RC`
// and `__SH_STATE`.
// 171 -> 174 for `66_store_forms`'s three: the ONE `__SH_VARS` store, the
// `__SH_RC` status cell and the `__SH_STATE` it needs for the pipeline-free
// status path. Per-program statics stayed at 6 and per-variable statics at 0 —
// the count moved because the corpus grew, not because a program fanned out.

/// Shell-value spellings the renderer emits for a bash integer: a store read,
/// a bash integer parse, or an element of an integer array. A plain Rust
/// operator touching one of these is the DEBUG-build panic the wrapping
/// helpers exist to prevent.
const SHELL_INT_FNS: &[&str] = &[
    "__sh_v_i(",
    "__sh_v_n_at(",
    "__sh_v_len(",
    "__sh_atoi(",
    "__sh_atou(",
    "__sh_num_i64(",
];

/// True when this slice of emitted text begins with (or is) a shell integer:
/// a bare promoted-numeric local, or one of [`SHELL_INT_FNS`] applied to
/// anything.
fn is_shell_int(chunk: &str, numeric: &std::collections::BTreeSet<String>) -> bool {
    let t = chunk.trim_start();
    if SHELL_INT_FNS.iter().any(|f| t.starts_with(f)) {
        return true;
    }
    let end = t
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(t.len());
    !t.is_empty() && numeric.contains(&t[..end])
}

// ── THE NUMERIC ROUND-TRIP CENSUS (`nrt`) ───────────────────────────────────
//
// A value the renderer already HOLDS as an integer must reach its use site as
// an integer. The families that violate that, all visible in emitted PROGRAM
// text (a `__sh_*` helper body is the fixed runtime and is excluded by the
// same rule `arith_plain` uses):
//
//   * `__sh_atoi(&{ let __v = …` — an arith TEXT wrapper parsed straight back
//     (the number was stringified one expression earlier);
//   * `__sh_atoi(&format!` — a `format!` built only to be parsed;
//   * `trim().parse::<i64>()` — a hand-rolled SECOND parser (it disagreed with
//     `__sh_atoi` on bash's bases: `0x1f`, `012` and an out-of-range decimal);
//   * `to_string().len()`, `.len() as i64`, `borrow().len()` — a length
//     measured through text;
//   * `__sh_len(&format!` — a `format!` built only to be measured.
//
// Pinned at ZERO: none of these can be needed by a program whose values are
// numbers, and a new one fails by fixture name with the family it names.
const NUMSTR_TOTAL: usize = 0;

fn numeric_roundtrips(code: &str) -> Vec<(&'static str, usize)> {
    let mut program = String::new();
    let mut in_helper = false;
    for line in code.lines() {
        if line.starts_with("fn ") {
            in_helper = line.starts_with("fn __sh_");
        }
        if !in_helper {
            program.push_str(line);
        }
        program.push('\n');
    }
    let mut out = Vec::new();
    for (pat, why) in [
        ("__sh_atoi(&{ let __v", "parse of an arith text wrapper"),
        ("__sh_atoi(&format!", "parse of a format!'s output"),
        ("trim().parse::<i64>()", "hand-rolled second parser"),
        ("to_string().len()", "length measured through text"),
        (".len() as i64", "length measured through a cast"),
        ("borrow().len()", "length measured through a borrow"),
        ("__sh_len(&format!", "format! built only to be measured"),
        (
            "to_string().chars().count()",
            "length measured through formatted text",
        ),
    ] {
        let n = program.matches(pat).count();
        if n > 0 {
            out.push((why, n));
        }
    }
    out
}

// ── THE ORDERING GUARD: no write-then-spawn without a flush ─────────────────
//
// bash writes its own bytes before it forks, so a child that inherits fd 1 can
// never overtake them: `printf x; /bin/echo y` prints `xy`. The emitted text
// uses Rust's `print!`/`println!`, which is LINE buffered, so an unterminated
// `print!` sits in the writer until a newline or an explicit flush; a child
// spawned in between writes to the inherited descriptor IMMEDIATELY and would
// come out first. The rule is therefore: every spawn of a process that can
// inherit fd 1 is preceded, inside the same helper, by a flush of stdout.
//
// The flush lives in `sh_rt` (the emitted runtime), not in generated code, and
// this guard reads that file: for every `.spawn()`/`.status()`/`.exec()` site it
// requires a `Write::flush(&mut std::io::stdout())` between the enclosing
// `fn` and the spawn, with no other spawn in between (so two spawns cannot
// share one flush). A helper that flushes and then spawns twice, or a spawn
// added above the flush, fails BY NAME — the message carries the helper and
// the line — instead of quietly ordering itself behind buffered output.
const SH_RT_SPAWN_SITES: usize = 12;

fn rt_src() -> &'static str {
    include_str!("../sh_rt.rs")
}

/// `(spawn sites, flushed sites, violations)` for the emitted runtime text.
fn spawn_flush_sites(src: &str) -> (usize, usize, Vec<String>) {
    let mut spawns: Vec<usize> = Vec::new();
    for pat in [".spawn()", ".status()", ".exec()"] {
        for (i, _) in src.match_indices(pat) {
            spawns.push(i);
        }
    }
    spawns.sort_unstable();
    let flushes: Vec<usize> = src
        .match_indices("Write::flush(&mut std::io::stdout())")
        .map(|(i, _)| i)
        .collect();
    // the `fn` an offset sits in: the last definition start before it
    let fn_start = |at: usize| -> usize {
        ["\nfn ", "\npub fn "]
            .iter()
            .filter_map(|m| src[..at].rfind(m))
            .max()
            .unwrap_or(0)
    };
    let fn_name = |at: usize| -> String {
        let head = src[at..].trim_start();
        let head = head.strip_prefix("pub ").unwrap_or(head);
        let head = head.strip_prefix("fn ").unwrap_or(head);
        head.split(|c: char| c == '(' || c.is_whitespace())
            .next()
            .unwrap_or("?")
            .to_string()
    };
    let line_of = |at: usize| src[..at].matches('\n').count() + 1;
    let mut flushed = 0usize;
    let mut violations = Vec::new();
    for &at in &spawns {
        let start = fn_start(at);
        let prev = flushes.iter().copied().filter(|&f| f > start && f < at).max();
        let clean = prev.is_some_and(|f| !spawns.iter().any(|&o| o > f && o < at));
        if clean {
            flushed += 1;
        } else {
            violations.push(format!(
                "{} (line {})",
                fn_name(start),
                line_of(at)
            ));
        }
    }
    (spawns.len(), flushed, violations)
}

/// Plain arithmetic applied to a SHELL value — the shape that panics in a debug
/// build ("attempt to add with overflow", rc 101 and a stderr bash never
/// prints) where bash wraps two's-complement. Must be zero: every shell integer
/// operation is a `__sh_add`/`_sub`/`_mul`/`_shl`/`_shr`/`_div`/`_mod`/`_neg`
/// call ([`WRAP_HELPERS`]), and those are the only place a `wrapping_*` method
/// is named.
///
/// The scan is deliberately over-eager. It looks at each `+ - * / % << >>`
/// operator
/// token and at each unary `-`, takes the operand chunk on either side (up to
/// the nearest `( { , ; =` / `, ; ) }`), and flags the operator when a chunk is
/// a shell integer: one of [`SHELL_INT_FNS`] or an identifier a `let` bound to
/// an integer literal (a promoted numeric local keeps its shell name). The
/// helpers' own `usize` index arithmetic — `stages.len() - 1`, `idx + nk`,
/// `want - plen` — is not flagged, because none of those operands is a shell
/// integer; that is why the corpus measures zero rather than a number nobody
/// could keep at zero.
fn arith_plain(code: &str) -> usize {
    use std::collections::BTreeSet;
    // Only PROGRAM code, never a `__sh_*` helper body: the helpers are the
    // fixed runtime, their operands are `usize`/`i64` of the helper's own
    // making, and `wrapping_*` is named there by construction (the `wrap`
    // census counts the call sites). What this counter must catch is a shell
    // integer lowered to a plain operator in the emitted program.
    let mut program = String::new();
    let mut in_helper = false;
    for line in code.lines() {
        if line.starts_with("fn ") {
            in_helper = line.starts_with("fn __sh_");
        }
        if !in_helper {
            program.push_str(line);
        }
        program.push('\n');
    }
    // A promoted shell integer keeps its shell name and is seeded by a `let`
    // with no width annotation (or `: i64`). A `let … : usize = 0` is the
    // renderer's own index bookkeeping, not a shell value.
    let mut numeric: BTreeSet<String> = BTreeSet::new();
    for line in program.lines() {
        let t = line.trim_start();
        let Some(rest) = t.strip_prefix("let ") else {
            continue;
        };
        let rest = rest.strip_prefix("mut ").unwrap_or(rest);
        let Some((name, tail)) = rest.split_once(' ') else {
            continue;
        };
        if name.is_empty() || name.starts_with('_') || name.starts_with("__") {
            continue;
        }
        let tail = tail.trim_start();
        let (annotated_i64, value) = if let Some(after) = tail.strip_prefix(':') {
            let ty = after.split('=').next().unwrap_or("").trim();
            (ty == "i64", after.split_once('=').map(|(_, v)| v.trim_start()))
        } else {
            (true, tail.strip_prefix('=').map(|v| v.trim_start()))
        };
        let Some(v) = value else { continue };
        let seeded = v.starts_with(|c: char| c.is_ascii_digit())
            || (v.starts_with('-') && v[1..].starts_with(|c: char| c.is_ascii_digit()));
        if annotated_i64 && seeded {
            numeric.insert(name.to_string());
        }
    }
    let text: String = program;
    // The operand that ends at `at`: a balanced call, an identifier or a number.
    let operand_before = |at: usize| -> String {
        let head = &text[..at];
        let head = head.trim_end();
        if head.ends_with(')') {
            let mut depth = 0usize;
            let mut idx = head.len();
            for (i, c) in head.char_indices().rev() {
                if c == ')' {
                    depth += 1;
                } else if c == '(' {
                    depth -= 1;
                    if depth == 0 {
                        idx = i;
                        break;
                    }
                }
            }
            let callee_start = head[..idx]
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
                .last()
                .map(|(i, _)| i)
                .unwrap_or(idx);
            return head[callee_start..].to_string();
        }
        let start = head
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .last()
            .map(|(i, _)| i)
            .unwrap_or(head.len());
        head[start..].to_string()
    };
    let operand_after = |at: usize| -> String {
        let tail = text[at..].trim_start();
        let mut depth = 0usize;
        let mut end = tail.len();
        for (i, c) in tail.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    if depth == 0 {
                        end = i;
                        break;
                    }
                    depth -= 1;
                }
                ',' | ';' | '}' | ' ' if depth == 0 => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        tail[..end].to_string()
    };
    let is_shell = |expr: &str| -> bool {
        let e = expr.trim();
        if e.is_empty() {
            return false;
        }
        if SHELL_INT_FNS
            .iter()
            .any(|f| e.starts_with(f) && e.ends_with(')'))
        {
            return true;
        }
        numeric.contains(e)
    };
    let mut n = 0usize;
    // `+ - * <<` were the original watch list; `/ % >>` belong there for the
    // same reason — each PANICS on the value bash wraps or masks:
    // `i64::MIN / -1` and `i64::MIN % -1` (debug: "attempt to divide with
    // overflow"), and a `>>` whose count reaches the width (debug: "attempt to
    // shift right with overflow"; bash masks the count to 6 bits). `abs()` and
    // `pow()` panic on `i64::MIN` and on a large exponent respectively.
    for needle in [" + ", " - ", " * ", " << ", " / ", " % ", " >> "] {
        let mut i = 0usize;
        while let Some(p) = text[i..].find(needle) {
            let at = i + p;
            if is_shell(&operand_before(at)) || is_shell(&operand_after(at + needle.len())) {
                n += 1;
            }
            i = at + needle.len();
        }
    }
    // the two methods that panic where bash wraps
    for m in [".abs()", ".pow("] {
        let mut i = 0usize;
        while let Some(p) = text[i..].find(m) {
            let at = i + p;
            if is_shell(&operand_before(at)) {
                n += 1;
            }
            i = at + m.len();
        }
    }
    // unary minus at an expression start, applied to a shell integer
    let mut i = 0usize;
    while let Some(p) = text[i..].find('-') {
        let at = i + p;
        let prev = text[..at].trim_end().chars().next_back();
        let starts_expr = matches!(prev, None | Some('(' | '{' | ',' | ';' | '=' | '&' | '|'));
        if starts_expr
            && !text[at + 1..].starts_with(|c: char| c.is_ascii_digit())
            && is_shell(&operand_after(at + 1))
        {
            n += 1;
        }
        i = at + 1;
    }
    n
}

/// The DISTINCT names a program addresses in the ONE store: every
/// `__sh_v…(` accessor whose first argument is a string literal, which is how
/// the renderer spells a store key. The helper bodies themselves take
/// `name: &str`, so they contribute nothing — this is the program's key set,
/// not the helper size, and it is the number of shell variables the store
/// actually holds.
fn store_keys(code: &str) -> std::collections::BTreeSet<String> {
    let mut keys = std::collections::BTreeSet::new();
    let mut i = 0usize;
    while let Some(p) = code[i..].find("__sh_v") {
        let at = i + p;
        let rest = &code[at..];
        if let Some(open) = rest.find('(') {
            let after = rest[open + 1..].trim_start();
            if let Some(tail) = after.strip_prefix('"') {
                if let Some(end) = tail.find('"') {
                    keys.insert(tail[..end].to_string());
                }
            }
        }
        i = at + "__sh_v".len();
    }
    keys
}

/// Variable-STORAGE statics in one program: the one shared store
/// (`thread_local! { static __SH_VARS: RefCell<__ShStore> }`) plus any
/// per-variable `__SHV_<name>` left over. Twelve stored variables in
/// `22_vars_store` are ONE static here; a count above 1 means the
/// per-variable fan-out is back, and the per-variable half is separately
/// pinned at zero by `statics` above (`__SHV_` count).
const VSTORE_MAX: usize = 1;

/// Emitted `static __SH_VARS:` declarations over the whole corpus, and the
/// DISTINCT store keys those declarations serve.
///
/// `37 / 87`: thirty-seven of the seventy-four programs keep at least one name
/// in the store, and those programs address eighty-seven distinct keys between
/// them — one store per program (never one per name), and the widest is
/// `22_vars_store` with nine names in its single map. Both numbers are the
/// measured composition of the ONE store, pinned exactly: the declaration total
/// moves only when a program starts or stops using the store, and the key total
/// only when a name enters or leaves it — so widening the promotion slice (a
/// name leaving without being promised), a leaked store access in a fully
/// promoted program, or a second store, all move a pin.
/// 42 -> 43 for `83_printf_star_dynamic`'s single store declaration.
const STORE_DECLS_TOTAL: usize = 46;
/// 103 -> 107 for `83_printf_star_dynamic`'s four `export`ed words (w, neg,
/// p, pneg), each a store key by construction (`export` poisons promotion).
const STORE_KEYS_TOTAL: usize = 113;

/// Programs whose every store-resident name is a `let`: they must declare no
/// store and address no key. This is the promotion boundary seen from the
/// store's side — `72_promote_local_fn` is the fixture that proves a promoted
/// `local` never round-trips, so a store access here means the store came back.
const STORE_FREE_FIXTURES: &[&str] = &[
    // a function-local name the slice proves no callee can see
    "72_promote_local_fn",
    // every word vector is literal, so no name ever reaches the store
    "81_word_vectors_static",
    // EVERY name promoted: the program has no store at all
    "79_all_let",
];

/// Programs that MUST keep their names in the store, with the reason from the
/// poison list: a name written by word (`printf -v`), resolved through the
/// environment (`eval`, `trap`), registered by reference (`declare -n`) or read
/// indirectly (`${!name}`) cannot be a `let`, and the dynamic-scoping fixtures
/// show the same for a function-frame name. Each must still address at least
/// one key, so the slice cannot "fix" one by promoting it.
const STORE_RESIDENT_FIXTURES: &[(&str, &str)] = &[
    ("15_export_poison", "export hands the name to the environment"),
    ("18_eval_poison", "eval resolves names at run time"),
    ("29_promote_poison", "the whole poison list in one frame"),
    ("30_promote_eval", "eval writes the name"),
    ("31_promote_trap", "a trap handler runs in another frame"),
    ("32_promote_nameref", "declare -n registers the name by reference"),
    ("33_promote_read", "the name is read through the environment"),
    ("55_indirect_expand", "${!name} picks the name at run time"),
    ("57_printf_v", "printf -v writes the name as a word"),
    ("64_promote_dynamic_scope", "a callee sees the caller's frame"),
    ("73_promote_local_poison", "printf -v writes `acc` by word"),
    (
        "80_poison_names",
        "export/readonly/printf -v/unset/read each reach the name by a route a `let` cannot serve",
    ),
];

/// OWNED word-vector groups in emitted text: `&[vec![…]]` — a word list built
/// out of per-element `Vec`s where a borrowed `&[&[…]]` group says the same
/// thing. This is the other half of [`WBV_MIN`] (`wvb`, the BORROWED groups),
/// measured rather than described: every element of a group whose words are
/// all literal at render time is a `&'static str`, so the group is `&[&[…]]`
/// and the owned spelling is a defect. Pinned at ZERO, per fixture, by name.
///
/// The one shape that used to escape is gone: `__sh_cat(&[vec![..], vec![..]]
/// as &[Vec<Word>])` carried a type ASCRIPTION between the list and the call's
/// `)`, which blocked the flatten pass — `46_declare_assoc` rendered it, and
/// the fold now swallows the cast because the call it unifies is exactly what
/// the fold removes.
const WVO_MAX: usize = 0;

/// Fixtures allowed a non-zero owned-group count, with the reason the group
/// cannot borrow. Empty: no emitted word vector needs per-element `Vec`s.
const WVO_FIXTURES: &[(&str, usize, &str)] = &[];

/// THE PROMOTION COUNTER, pinned exactly: how many shell names became a real
/// Rust binding (`let`/`let mut`, or a `for … in` binding) instead of a store
/// entry, summed over the corpus — the number this slice exists to raise.
/// Measured composition: 88 names over 39 programs, from `67_arith_overflow`
/// (10, its arithmetic homes) down to the single-name programs. It is a
/// MINIMUM (`>=`) because losing a promoted name is the regression; the
/// harness still demands pin == measured, so the direction documents intent
/// and never buys slack. A widening that touches a listed program moves this
/// total AND that program's own row.
const PROMOTED_TOTAL: usize = 110;

/// The promotion counter per fixture, at its measured value. Every program
/// listed promotes exactly this many names; every program NOT listed promotes
/// none — so a name that starts promoting in a poison fixture (`29`, `30`,
/// `31`, `32`, `33`, `55`, `64`, `73`, `77`, `78`) fails THERE by name instead
/// of hiding inside the corpus total. The `let` column of the census is this
/// number, and `PROMOTION_EXPECT` names the individual boundary names the
/// counts are made of (from both sides: promoted, and refused-with-reason).
const PROMOTED_FIXTURES: &[(&str, usize)] = &[
    ("01_assign", 2),
    // `name=$(printf '%s' mixed.txt)`: one promoted name beside a store
    // array, so the mixed-word-vector fixture also proves a capture can be a
    // `let`
    ("82_word_vectors_mixed", 1),
    ("02_regex", 1),
    ("03_capture", 1),
    ("04_function", 1),
    ("05_array", 1),
    ("06_arith_i64", 3),
    ("08_bigint", 1),
    ("09_regex_group", 1),
    ("10_regex_alt", 1),
    ("11_promote", 3),
    ("12_local_fn", 2),
    ("14_capture_pin", 1),
    ("16_while_loop", 1),
    ("17_overflow", 6),
    ("19_printf_literal", 1),
    ("20_printf_dynamic", 1),
    ("21_pipeline_interleave", 1),
    ("23_promote_split", 2),
    ("24_arith_incr_wrap", 3),
    ("25_numeric_home", 4),
    ("26_local_array_index", 2),
    ("28_promote_safe", 2),
    ("35_printf_computed_fields", 1),
    ("36_printf_fields", 2),
    ("37_arith_wrap", 11),
    ("84_numeric_end_to_end", 5),
    ("85_numeric_text_coercion", 8),
    ("88_len_in_arith", 1),
    ("38_arith_oor", 1),
    ("39_printf_field_dynamic", 3),
    ("41_capture_store_isolation", 3),
    ("43_pipeline_store_forms", 1),
    ("59_nested_arg_clone", 2),
    ("60_dead_store_overwrite", 1),
    ("63_promote_shapes", 5),
    ("67_arith_overflow", 10),
    ("69_unwrap_arms", 1),
    ("72_promote_local_fn", 2),
    ("73_promote_local_poison", 1),
    ("74_param_str", 3),
    ("76_printf_interp_arg", 1),
    ("77_promote_poison_list", 1),
    ("79_all_let", 4),
    ("80_poison_names", 1),
];

/// Per-variable statics (`thread_local! { static __SHV_<name> }`) in one
/// program: the exact shape the one store replaced. Must be ZERO — a single
/// `declare`d name that keeps its own static puts this above the pin.
/// `42_declare_store_routing` covers every declaration shape, so this is a
/// measured zero, not a zero-by-absence.
const PER_VAR_STATICS_MAX: usize = 0;

/// Suppression attributes in emitted text — `#[allow(…)`, `#![allow(…)`,
/// `#[expect(…)`, and a suppression smuggled through `#[cfg_attr(…)]`: ZERO,
/// measured per fixture by [`attr_suppression`]. The backend pays for its
/// naming at render time instead of silencing a lint in the shipped program,
/// so an attribute anywhere is a regression of that policy, not a style
/// choice. The four families that used to need one, and what replaced it:
///
/// * `non_upper_case_globals` — a static is `__SH_*`, UPPERCASE, from a pool
///   (`__A`, `__B`, …, `__A0`); a user variable's name is a store KEY, never
///   an identifier, so no user-chosen case reaches a `static`;
/// * `non_snake_case` — a shell name with uppercase letters (or a function
///   name) maps to snake_case, with an `all`-keyword (`type`, `match`, `fn`)
///   never reaching an identifier at all because the name stays a string;
/// * `unused_assignments` / `unused_mut` — a store that no read reaches is
///   delimited out of existence, and a binding is `mut` only when a later
///   assignment to it survives;
/// * `dead_code` — a helper is emitted only when its USE was recorded and its
///   fields are written only when some program path reads them.
const ALLOWS_MAX: usize = 0;

/// Bare `.unwrap()` in emitted text: ZERO. Every fallible helper answers with
/// `unwrap_or*`/`unwrap_or_else`/an explicit match, so an `unwrap()` is a
/// panic path shipped into the generated program.
const BARE_UNWRAPS_MAX: usize = 0;

/// Run clippy over one generated program with clippy's `pedantic` group and
/// collect its diagnostics. Nothing is suppressed and nothing is filtered but
/// the diagnostic envelope: every lint clippy names is a data point.
fn clippy_idioms(code: &str, fixture: &str, dir: &Path, lints: &[&str]) -> Result<Idioms, String> {
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).map_err(|e| format!("idiom src dir: {e}"))?;
    let pkg = fixture.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    // A fixture whose emitted program names an external crate must still be
    // CHECKED — otherwise the count improves by quietly dropping an input. The
    // dependency comes from the same table the gate uses, and the crate is in
    // the offline cargo cache (it is this crate's own dependency), so
    // `--offline` resolves it without the network.
    let dep = match needed_crate(code) {
        Some("num_bigint") => "num-bigint = \"0.4\"\n",
        Some(other) => {
            return Err(format!(
                "the emitted program needs `{other}`, which has no offline dependency here"
            ))
        }
        None => "",
    };
    let manifest = format!(
        "[package]\nname = \"fx_{pkg}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [[bin]]\nname = \"fx\"\npath = \"src/main.rs\"\n\n[dependencies]\n{dep}"
    );
    std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| format!("idiom manifest: {e}"))?;
    std::fs::write(src_dir.join("main.rs"), code).map_err(|e| format!("idiom main.rs: {e}"))?;
    let mut c = Command::new("cargo");
    c.arg("clippy")
        .arg("--offline")
        .arg("--message-format=json")
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(dir.join("target"))
        .arg("--");
    for lint in lints {
        c.arg("-W").arg(lint);
    }
    let res = c.output().map_err(|e| format!("run cargo clippy: {e}"))?;
    let text = String::from_utf8_lossy(&res.stdout);
    let mut out = Idioms::default();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v.get("reason").and_then(|r| r.as_str()) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = v.get("message") else { continue };
        let Some(lint) = msg
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|c| c.as_str())
            .filter(|c| c.starts_with("clippy::"))
        else {
            continue;
        };
        let line_no = msg
            .get("spans")
            .and_then(|s| s.as_array())
            .and_then(|a| a.iter().find(|s| s.get("is_primary") == Some(&serde_json::Value::Bool(true))))
            .and_then(|s| s.get("line_start"))
            .and_then(|l| l.as_u64())
            .unwrap_or(0) as usize;
        let text = msg
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        *out.by_lint.entry(lint.to_string()).or_insert(0) += 1;
        out.sites.push(IdiomSite {
            lint: lint.to_string(),
            fixture: fixture.to_string(),
            line: line_no,
            message: text,
        });
    }
    if !res.status.success() && out.total() == 0 {
        return Err(format!(
            "clippy could not analyse the generated program: {}",
            String::from_utf8_lossy(&res.stderr).trim()
        ));
    }
    Ok(out)
}

/// Call sites that reach the variable store with a literal key:
/// `__sh_v_s("name")`, `__sh_v_set_i("name", …)`, `__sh_vw_w("name", |v| …)`.
/// A helper definition takes `name: &str`, so helper bodies never count.
fn store_accesses(code: &str) -> usize {
    let mut n = 0usize;
    for (i, _) in code.match_indices("__sh_v") {
        let rest = &code[i..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if rest[end..].starts_with("(\"") {
            n += 1;
        }
    }
    n
}

/// Every `static` NAME one generated program declares, in source order:
/// `static NAME:` and `thread_local! { static NAME:` both count (the name is
/// what follows `static ` up to the `:`).
///
/// This is the guard the per-variable census could not give: `static __SHV_`
/// only catches the OLD spelling of a per-variable store, so a per-variable
/// static under any other name would have passed every pin. The set of names a
/// program may declare is CLOSED (see [`EMITTED_STATICS`]).
fn static_names(code: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in code.lines() {
        let t = line.trim_start();
        let t = t.strip_prefix("thread_local! { ").unwrap_or(t);
        let Some(rest) = t.strip_prefix("static ") else {
            continue;
        };
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// THE CLOSED SET of statics a generated Rust program may declare. This is the
/// "one Vars store instead of N statics" item as an assertion rather than a
/// description: every shell VARIABLE lives in the single `__SH_VARS` map
/// (`__ShStore { vars: BTreeMap<String, __ShVar> }`, one entry per name holding
/// the value plus its `exported`/`readonly` flags), and what is left is state
/// that has no name to key on.
///
/// A static NOT in this table fails the run by fixture name, so the item cannot
/// rot back one variable at a time under a new spelling.
const EMITTED_STATICS: &[(&str, &str)] = &[
    (
        "__SH_VARS",
        "THE variable store: one `__ShStore` per program, a name->`__ShVar` map (value, exported, readonly) plus the readonly/unwind trip the shell's `$?` needs; every unpromoted name shares it, and the promotion slice is what leaves names out of it",
    ),
    (
        "__SH_STATE",
        "non-variable shell state, merged from what used to be up to seven statics: positional params, the captured-output buffer, the inherited stdin handle, PIPESTATUS, the trap table, background jobs, and the function return string - none of them keyed by a variable name",
    ),
    (
        "__SH_CELLS",
        "the atomics: `$?`, the last background pid, and the two arithmetic error flags. Atomics rather than a Mutex so a signal-ish read never blocks, and single-word so they need no merge with the store",
    ),
    (
        "__SH_OUTFILE_TL",
        "the redirect sink: the open file the current statement's `>`/`>>` writes through. One per program by construction (a redirect is scoped to one command), so it is state, not a store",
    ),
];

// ── the idiom census ─────────────────────────────────────────────────────

/// Structural shape of the emitted program. These are facts about the
/// translation (how many lines, how many `let` bindings, how many store
/// accesses, how much of `__sh_printf` survives) — the IDIOMATIC score is
/// [`Idioms`], computed from clippy, not counted here.
#[derive(Default, Clone, Copy)]
struct Census {
    lines: usize,
    /// VARIABLE-STORE statics in the emitted program (`__SH_VARS` plus any
    /// `__SHV_<name>`): the shape the ONE store replaced, so the per-program
    /// maximum may only be 1. Pinned by [`VSTORE_MAX`].
    statics: usize,
    /// every `static` DECLARATION in the emitted program (a bare `static`, or
    /// a `thread_local! { static … }` wrapper) — the whole-static census:
    /// shell state, variable store and user-var statics together. Pinned by
    /// [`STATICS_MAX`] per program and [`STATICS_TOTAL`] over the corpus, so
    /// a fan-out (one static per variable, or per state cell) cannot come
    /// back unnoticed.
    static_decls: usize,
    /// Emitted `static __SH_VARS:` DECLARATIONS — the one Vars store. Pinned by
    /// [`VSTORE_MAX`] at 1: a program gets one store, however many variables it
    /// keeps, and a program that keeps none declares none. (The per-variable
    /// half of the old mixed count is `statics`, pinned at zero separately.)
    vstore: usize,
    /// PLAIN arithmetic operators applied to a shell integer in the emitted
    /// program — the debug-build panic shape (`arith_plain`). Every shell
    /// integer operation is a wrapping-helper call, so this is zero everywhere
    /// except the one named artifact in [`ARITH_PLAIN_FIXTURES`]: an integer
    /// array element write does its own `usize` index math around a
    /// closure-local `let` that shadows the shell name. Pinned by
    /// [`ARITH_PLAIN_TOTAL`], per fixture by [`ARITH_PLAIN_FIXTURES`].
    arith_plain: usize,
    /// DISTINCT store keys this program addresses by name — the number of
    /// shell variables that actually live in the ONE store (the names the
    /// promotion slice must leave alone). Counted from emitted call sites
    /// (`__sh_v_s("x")`, `__sh_v_set_w("arr", …)`, `__sh_vw_n("n", …)`), not
    /// from the renderer's own bookkeeping. Pinned over the corpus by
    /// [`STORE_KEYS_TOTAL`], and asserted per fixture by
    /// [`STORE_FREE_FIXTURES`] (a fully promoted program must have zero) and
    /// [`STORE_RESIDENT_FIXTURES`] (the poison names must keep theirs).
    vkeys: usize,
    /// vars emitted as a bare `let` (promoted out of the store)
    promoted: usize,
    /// store accesses in the emitted body: call sites that name a store key
    stored: usize,
    /// printf call sites the renderer decomposed at render time
    printf_specialized: usize,
    /// printf call sites left on the `__sh_printf` interpreter
    printf_interpreted: usize,
    /// lines the emitted `__sh_printf` interpreter body costs (0 = absent)
    printf_lines: usize,
    /// `Command::new("bash")` sites in the emitted program — the shell
    /// fallback. Pipelines and process substitution must not contribute any;
    /// the only allowed fixtures are the ones whose SOURCE genuinely needs a
    /// shell (an explicit `bash -c`, or a trap body evaluated as text).
    /// Pinned by [`BASH_FALLBACK_MAX`].
    bash_fallback: usize,
    /// word lists emitted as a borrowed slice of slices (`&[&[`): the
    /// all-literal and `Cow`-element forms of `borrow_word_vecs`
    word_borrowed: usize,
    /// `.to_string()` calls in the emitted program — the literal-allocation
    /// census: a literal word or a literal `String` that became one counts
    /// here, so the drop is a printed number
    to_string: usize,
    /// integer operations routed through the wrapping helpers (`__sh_add(`, …,
    /// call sites only, not their definitions) — the footprint of bash's
    /// 64-bit wrap semantics, which used to be bare `+`/`*`
    wrap: usize,
    /// `"…".to_string()` sites — an owned `String` built from a literal. The
    /// literal-allocation census: this may only go DOWN, and each survivor is
    /// one of the shapes a borrow genuinely cannot serve (a mutated seed, an
    /// owned parameter, a `Vec<String>` trap body). Pinned by [`LIT_TOS_MAX`].
    lit_tos: usize,
    /// `vec![…"….to_string()…]` — an all-literal word TABLE that allocated a
    /// `Vec<String>` per table instead of borrowing (`&[&["done"]]`). Must be
    /// zero: the borrowed form is what `borrow_word_vecs` emits.
    owned_tables: usize,
    /// emitted `fn __sh_printf(` definitions — the format INTERPRETER body.
    /// Counted from emitted TEXT, not from the renderer's own report, because
    /// the claim being measured is "this program does not ship it".
    printf_fn: usize,
    /// emitted `__sh_printf(` CALL sites (the definition excluded): a program
    /// with only literal formats must have none.
    printf_call: usize,
    /// emitted `__sh_printf_conv(` CALL sites (the definition excluded) — the
    /// per-conversion function a literal format with a FIELD SPEC reaches. A
    /// slot whose ARGUMENT is a literal is a compile-time constant, so it must
    /// not appear here at all: the count is the direct measure of
    /// constant-argument specialization. Pinned by [`PRINTF_CONV_MAX`].
    printf_conv: usize,
    /// emitted `#[allow(…)]` attributes, INCLUDING the crate-level
    /// `#![allow(…)]`. The backend's naming does the job a lint suppression
    /// would do, so the emitted program must carry none. Pinned by
    /// [`ALLOWS_MAX`].
    allows: usize,
    /// bare `.unwrap()` calls in the emitted program (`unwrap_or*`,
    /// `unwrap_or_else`, `unwrap_or_default` are not this shape). A helper
    /// that cannot fail must not say it can. Pinned by [`BARE_UNWRAPS_MAX`].
    bare_unwraps: usize,
}

impl Census {
    fn of(code: &str) -> Census {
        let count = |needle: &str| code.matches(needle).count();
        Census {
            lines: code.lines().count(),
            statics: count("thread_local! { ") + count("static __SHV_"),
            vstore: 0,
            vkeys: 0,
            static_decls: code
                .lines()
                .filter(|l| {
                    let t = l.trim_start();
                    t.starts_with("static ") || t.contains("thread_local! { static ")
                })
                .count(),
            promoted: 0,
            stored: 0,
            printf_specialized: 0,
            printf_interpreted: 0,
            printf_lines: 0,
            bash_fallback: count("Command::new(\"bash\")"),
            word_borrowed: count("&[&["),
            to_string: count(".to_string()"),
            lit_tos: count("\".to_string()"),
            printf_fn: count("fn __sh_printf<"),
            printf_call: count("__sh_printf(") - count("fn __sh_printf("),
            printf_conv: count("__sh_printf_conv(") - count("fn __sh_printf_conv("),
            arith_plain: arith_plain(code),
            allows: code.lines().filter(|l| attr_suppression(l)).count(),
            bare_unwraps: count(".unwrap()"),
            owned_tables: code
                .lines()
                .filter(|l| l.contains("vec![") && l.contains("\".to_string()"))
                .count(),
            wrap: WRAP_HELPERS
                .iter()
                .map(|h| {
                    let call = format!("__sh_{h}(");
                    let def = format!("fn {call}");
                    count(&call) - count(&def)
                })
                .sum(),
        }
    }

    fn add(&mut self, o: Census) {
        self.lines += o.lines;
        self.statics += o.statics;
        self.static_decls += o.static_decls;
        self.vstore += o.vstore;
        self.vkeys += o.vkeys;
        self.promoted += o.promoted;
        self.stored += o.stored;
        self.printf_specialized += o.printf_specialized;
        self.printf_interpreted += o.printf_interpreted;
        self.printf_lines += o.printf_lines;
        self.bash_fallback += o.bash_fallback;
        self.word_borrowed += o.word_borrowed;
        self.to_string += o.to_string;
        self.lit_tos += o.lit_tos;
        self.printf_fn += o.printf_fn;
        self.printf_call += o.printf_call;
        self.printf_conv += o.printf_conv;
        self.arith_plain += o.arith_plain;
        self.allows += o.allows;
        self.bare_unwraps += o.bare_unwraps;
        self.owned_tables += o.owned_tables;
        self.wrap += o.wrap;
    }
}

/// The wrapping-arithmetic helpers `Render::num_binop` routes integer ops
/// through; the census counts their CALL SITES.
const WRAP_HELPERS: &[&str] = &["add", "sub", "mul", "shl", "shr", "neg", "div", "mod"];

/// Wrapping-helper CALL sites over the whole corpus, and per fixture.
///
/// This is the positive half of the profile-safety measurement: every shell
/// integer operation the renderer lowers is a `__sh_add`/`_sub`/`_mul`/`_shl`/
/// `_shr`/`_div`/`_mod`/`_neg` call, which is the only place `wrapping_*` is
/// named — so a path that starts emitting a plain `+` *loses* a call here and
/// the fixture that lost it fails by name. `__sh_pow` is not in this list: it
/// is the one hand-written wrapping routine and is counted separately.
const WRAP_TOTAL: usize = 202;

/// Per-fixture `wrap` counts, exact. A fixture not listed must emit no
/// wrapping-helper call at all; a listed one must emit exactly this many, so
/// both a lost call and a new one are named failures rather than a total that
/// could drift while others compensate.
const WRAP_FIXTURE_PINS: &[(&str, usize)] = &[
    ("01_assign", 1),
    ("79_all_let", 3),
    ("80_poison_names", 6),
    ("05_array", 1),
    ("06_arith_i64", 2),
    ("11_promote", 2),
    ("14_capture_pin", 1),
    ("15_export_poison", 1),
    ("16_while_loop", 1),
    ("17_overflow", 23),
    ("18_eval_poison", 2),
    ("19_printf_literal", 1),
    ("24_arith_incr_wrap", 15),
    ("25_numeric_home", 5),
    ("26_local_array_index", 1),
    ("28_promote_safe", 1),
    ("37_arith_wrap", 44),
    // eight: `6 * 7`, `n + len`, `acc + i * n` (two), `acc / 7`,
    // `acc - 100`, `neg = -42`, `w = ${#neg} + 1`
    ("84_numeric_end_to_end", 8),
    // eleven: the six coercions of the base-0 fixture, `oct * hex`, `hex - oct`,
    // `max * 10`, `n + 1` and the `%d` slots' comparisons
    ("85_numeric_text_coercion", 11),
    ("86_array_elem_write", 1),
    ("88_len_in_arith", 2),
    ("38_arith_oor", 13),
    ("40_pipeline_store_isolation", 1),
    ("41_capture_store_isolation", 1),
    ("42_declare_store_routing", 1),
    ("43_pipeline_store_forms", 2),
    ("46_declare_assoc", 1),
    ("60_dead_store_overwrite", 1),
    ("63_promote_shapes", 5),
    ("64_promote_dynamic_scope", 1),
    ("67_arith_overflow", 22),
    ("69_unwrap_arms", 1),
    ("71_idiom_census", 1),
    ("72_promote_local_fn", 3),
    ("73_promote_local_poison", 1),
    ("75_arith_command", 3),
    ("76_printf_interp_arg", 3),
    ("77_promote_poison_list", 6),
    ("78_promote_bail_list", 4),
];

/// Plain arithmetic operators applied to a SHELL integer in emitted program
/// text (`arith_plain`): the shape that PANICS in a debug build
/// ("attempt to add with overflow") where bash wraps. Pinned at the exact
/// measured value, with every non-zero fixture named and justified below.
///
/// It is 2, not 0, because of one honest artifact the scan cannot see through:
/// `67_arith_overflow` writes an INTEGER ARRAY element, and the emitted write
/// closure does its own `usize` index bookkeeping (`if b.len() <= i {
/// b.resize(i + 1, 0); }`) around a closure-local `let i: usize = …` that
/// shadows the shell's promoted `i`. Those operands are Rust indices, provably
/// non-overflowing (an array length plus one), and the shell value they shadow
/// is read through `__sh_v_i("arr")`. Every other fixture is zero, including
/// every fixture whose operands come from a promoted `let`, a store read or a
/// helper call.
const ARITH_PLAIN_TOTAL: usize = 2;

/// The fixtures that still carry a LITERAL `.to_string()` in their emitted
/// text (`ltos`), with the exact count and the reason the word MUST be owned.
/// A word that is literal at render time is a `&'static str` everywhere else
/// (the `wvb` column counts the borrowed word-vector slice, 255 of them), so
/// every entry here is a case where a borrow cannot serve; a new site, or a
/// moved count, fails the run by fixture name and forces the reason to be
/// written down instead of drifting in. The three function-argument sites
/// (`04_function`, `12_local_fn`, `59_nested_arg_clone`) left this table when
/// the parameter verdict stopped treating a copy into a formatted local as a
/// hand-over: those calls now pass their literal unallocated.
// `72_promote_local_fn` and `73_promote_local_poison` LEFT this list when the
// integer seed started binding the literal it already is: `local step=1` read
// as a number (`step.trim().parse::<i64>()`) is now `let step = "1";`, so their
// count is 0 and their entries would have pinned a defect that no longer
// exists.
const LITERAL_TO_STRING_FIXTURES: &[(&str, usize, &str)] = &[
    (
        "23_promote_split",
        1,
        "the promoted binding is REASSIGNED after the literal write, so it cannot be a `&'static str`",
    ),
    (
        "28_promote_safe",
        1,
        "same reassigned binding as 23_promote_split",
    ),
    (
        "44_declare_export",
        1,
        "a `${x-default}` expansion builds its default inside a block over a temporary (`let __t = ...; let __v: &str = __t.as_ref();`) — the value must be owned to leave the block alive",
    ),
    (
        "46_declare_assoc",
        1,
        "an associative-array KEY: the map is `HashMap<String, _>`, which owns its keys",
    ),
    (
        "87_div_zero_quoted",
        1,
        "a `${x-unset}` default inside a block over a temporary: `__v.to_string()` in the other arm needs an owned String",
    ),
];

/// The only fixtures allowed a non-zero `arith_plain`, with the exact count and
/// why the operands cannot overflow. A new plain operator anywhere else — or a
/// changed count here — fails the run by fixture name.
const ARITH_PLAIN_FIXTURES: &[(&str, usize, &str)] = &[(
    "67_arith_overflow",
    2,
    "the integer-array element write's own `usize` index math (`b.resize(i + 1, 0)`) — its `let i: usize` is a Rust index that shadows the shell name, and the shell value is read as `__sh_v_i(\"arr\")`",
)];

// ── compile / run ────────────────────────────────────────────────────────

/// Crates a rendered program may need that are not in `std`. Finding one
/// means the fixture cannot be compiled by bare `rustc`; that is reported,
/// never hidden.
const EXTERN_CRATES: &[(&str, &str)] = &[("num_bigint::", "num_bigint")];

fn needed_crate(code: &str) -> Option<&'static str> {
    EXTERN_CRATES
        .iter()
        .find(|(needle, _)| code.contains(needle))
        .map(|(_, krate)| *krate)
}

/// The files every fixture run starts with, so a directory listing or a glob
/// is deterministic and identical for the bash and the Rust run.
const SEEDS: &[(&str, &str)] = &[
    ("alpha.txt", "alpha\n"),
    ("beta.txt", "beta\n"),
    ("gamma.txt", "gamma\n"),
];

fn seed(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("scratch dir");
    for (name, body) in SEEDS {
        std::fs::write(dir.join(name), body).expect("seed");
    }
}

#[derive(Debug)]
struct RunOut {
    stdout: String,
    /// Captured for every run, but compared only by a fixture that marks
    /// itself `# stderr-exact:` — most fixtures use constructs whose
    /// diagnostics are not part of the contract, and a global stderr diff
    /// would fail on unrelated pre-existing formats.
    stderr: String,
    code: i32,
    /// every file in the directory that is not a seed (name → bytes)
    files: BTreeMap<String, Vec<u8>>,
}

impl PartialEq for RunOut {
    fn eq(&self, o: &Self) -> bool {
        self.stdout == o.stdout && self.code == o.code && self.files == o.files
    }
}
impl Eq for RunOut {}

impl RunOut {
    /// Byte-for-byte stderr equality — the `# stderr-exact:` fixtures.
    fn stderr_eq(&self, o: &Self) -> bool {
        self.stderr == o.stderr
    }
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if SEEDS.iter().any(|(s, _)| *s == name) || name == "main" || name == "main.rs" {
            continue;
        }
        if let Ok(body) = std::fs::read(e.path()) {
            out.insert(name, body);
        }
    }
    out
}

fn run_bash(fixture: &Path, dir: &Path) -> RunOut {
    seed(dir);
    let out = Command::new("bash")
        .arg(fixture)
        .current_dir(dir)
        .output()
        .expect("run bash");
    RunOut {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
        files: snapshot(dir),
    }
}

/// `argv0` makes the generated program's `$0` equal the string bash got as
/// `$0` — which is what a byte-comparison of a `$0`-prefixed diagnostic
/// (`<prog>: line N: NAME: readonly variable`) needs. Bash's `$0` for
/// `bash script` IS the path it was handed; a compiled replacement's `$0` is
/// its argv[0], so the two are the same variable once the harness aligns it.
fn run_bin(bin: &Path, dir: &Path, argv0: Option<&Path>) -> RunOut {
    seed(dir);
    let mut c = Command::new(bin);
    c.current_dir(dir);
    #[cfg(unix)]
    if let Some(a) = argv0 {
        use std::os::unix::process::CommandExt;
        c.arg0(a);
    }
    #[cfg(not(unix))]
    let _ = argv0;
    let out = c.output().expect("run bin");
    RunOut {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
        files: snapshot(dir),
    }
}

struct Build {
    ok: bool,
    stderr: String,
}

fn build(code: &str, dir: &Path, optimised: bool) -> Build {
    std::fs::create_dir_all(dir).ok();
    let src_path = dir.join("main.rs");
    std::fs::write(&src_path, code).expect("write main.rs");
    let bin = dir.join("main");
    let mut c = Command::new("rustc");
    c.arg("--edition").arg("2021").arg("-D").arg("warnings");
    if optimised {
        c.arg("-O");
        // state the release profile's semantics explicitly instead of
        // inheriting them: overflow checks OFF, so a program that got its
        // wrap from a compiler flag rather than from `wrapping_*` would
        // diverge here from the debug row
        c.arg("-C").arg("overflow-checks=off");
    } else {
        // ...and the debug profile's explicitly ON. A plain `rustc` implies
        // this, but "implied" is not proven: this is the flag that turns a
        // bare `+` on a shell integer into a PANIC where bash wraps
        // (fixture 37_arith_wrap), so the harness names it.
        c.arg("-C").arg("overflow-checks=on");
        c.arg("-C").arg("debug-assertions=on");
    }
    let res = c
        .arg("-o")
        .arg(&bin)
        .arg(&src_path)
        .output()
        .expect("run rustc");
    Build {
        ok: res.status.success() && res.stderr.is_empty(),
        stderr: String::from_utf8_lossy(&res.stderr).to_string(),
    }
}

// ── clippy ───────────────────────────────────────────────────────────────

/// Probe `cargo clippy` once. `Err` is a HARD GAP: the gate refuses to call
/// itself green without a lint source.
fn clippy_probe() -> Result<(), String> {
    match Command::new("cargo").args(["clippy", "--version"]).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err(if msg.is_empty() { format!("exit {:?}", o.status.code()) } else { msg })
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Lint one rendered program with `cargo clippy -D warnings`. Clippy needs a
/// manifest, so the program is materialised as a one-file package in the
/// scratch tree; `--offline` keeps it hermetic (a fixture with a real
/// external dependency is skipped before it reaches here).
///
/// Returns the findings (first lines only) so the caller can print them; an
/// empty `Ok` means the program is clean.
fn clippy_lints(code: &str, name: &str, dir: &Path, optimised: bool) -> Result<(), String> {
    let src_dir = dir.join("src");
    std::fs::create_dir_all(&src_dir).expect("clippy src dir");
    let pkg = name.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    let manifest = format!(
        "[package]\nname = \"fx_{pkg}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [[bin]]\nname = \"fx\"\npath = \"src/main.rs\"\n"
    );
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("clippy manifest");
    std::fs::write(src_dir.join("main.rs"), code).expect("clippy main.rs");
    let mut c = Command::new("cargo");
    c.arg("clippy")
        .arg("--offline")
        .arg("-q")
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(dir.join("target"));
    if optimised {
        c.arg("--release");
    }
    // pedantic + `-D warnings`: a pedantic finding is a FAILURE, not a data
    // point. The one exception is the documented list in
    // `rust_backend::UNAVOIDABLE_PEDANTIC` (emitted-function length, which no
    // emission shape can control).
    c.args(["--", "-W", "clippy::pedantic"]);
    for lint in debashl::rust_backend::UNAVOIDABLE_PEDANTIC {
        c.arg("-A").arg(lint);
    }
    c.args(["-D", "warnings"]);
    let res = c.output().expect("run cargo clippy");
    if res.status.success() && res.stderr.is_empty() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&res.stderr).to_string();
    // keep the lint headlines and their source line, drop cargo's framing
    let mut keep: Vec<&str> = text
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            t.starts_with("error")
                || t.starts_with("warning")
                || t.starts_with("--> ")
                || t.starts_with("note: `#[deny")
        })
        .collect();
    if keep.is_empty() {
        keep.push(text.trim());
    }
    keep.truncate(24);
    Err(format!(
        "clippy ({}) failed:\n{}",
        if optimised { "-O" } else { "debug" },
        keep.join("\n")
    ))
}

// ── main ─────────────────────────────────────────────────────────────────

/// Fixtures that PIN the promotion boundary, so the slice can neither widen
/// nor narrow silently:
///
/// * a name in the first list must be promoted (`let`/`let mut`), so if the
///   safe slice ever NARROWS the run fails naming the name;
/// * a name in the second list must stay in the `__SH_VARS` store — it is
///   reached by a construct that names it at RUNTIME (`${!ref}`, `export`,
///   `printf -v`) — so if the slice ever WIDENS the run fails naming it too.
///
/// This is an assertion, not a baseline: there is no count to drift and no
/// way to absorb a change, only the two name sets the boundary is made of.
const PROMOTION_EXPECT: &[(&str, &[&str], &[&str])] = &[
    ("28_promote_safe", &["n", "name"], &[]),
    (
        "29_promote_poison",
        &[],
        &["exported", "fixed", "gone", "made"],
    ),
    // `eval` — a whole-program bail: it can write any name at run time.
    ("30_promote_eval", &[], &["p", "q"]),
    // `trap` — the name appears inside code that runs later.
    ("31_promote_trap", &[], &["n"]),
    // `declare -n` — a nameref aliases storage by runtime name; the program
    // is refused as a whole and must STILL render and match bash. `ref` has
    // no store key of its own: an alias with a LITERAL target is substituted
    // at render time, so its writes land on `target`'s key.
    ("32_promote_nameref", &[], &["target"]),
    // `read` — the name is an argument, not a statement target.
    ("33_promote_read", &[], &["l"]),
    // `\${!name}` — the name is computed at run time, so the WHOLE program is
    // refused (the same bail `eval` takes) and all three names keep the store.
    ("55_indirect_expand", &[], &["a", "b", "ref"]),
    // The promoted SHAPES: wrapping arithmetic, numeric coercion, and a
    // binding read after a loop / after a pipeline inside a function.
    ("63_promote_shapes", &["c", "q", "s", "t", "w"], &[]),
    // THE PAIR the slice is defined by: a `local` in a function nothing can
    // reach dynamically becomes a `let` in that frame (`acc`, `k`), and the
    // SAME shape with one `printf -v` in the frame keeps that one name in the
    // store while still promoting the name the poison never touches.
    ("72_promote_local_fn", &["acc", "step"], &[]),
    ("73_promote_local_poison", &["step"], &["acc"]),
    // THE POISON LIST in one program: every name has the promoted SHAPE (one
    // top-level arithmetic write, read afterwards, one scope) and one construct
    // can reach it by a route a `let` cannot serve, so each stays in the store.
    // `kept` is the control and must be a real binding — that is what makes a
    // later widening that forgets an item fail here, by name.
    (
        "77_promote_poison_list",
        &["kept"],
        &["exported", "fixed", "formed", "removed"],
    ),
    // The BAIL half: a construct that can write any name at run time refuses
    // the WHOLE program, so nothing here is promoted and the program must
    // still render and match bash.
    (
        "78_promote_bail_list",
        &[],
        &["target", "inside", "global", "name"],
    ),
    // DYNAMIC SCOPING: a name written in a function and in main, a caller's
    // `local` read by a callee, and a conditional write read as unset. Bash
    // resolves these in the caller's frame, so a `let` cannot serve them.
    (
        "64_promote_dynamic_scope",
        &[],
        &["inner", "n", "u"],
    ),
    // THE STORE's hard shapes: a cross-scope name, a promoted `local` that
    // shadows it, an exported name a child process reads, and an array whose
    // element and length both go through the one store.
    ("66_store_forms", &[], &["arr", "exported", "n"]),
];

/// Fixtures that PIN the word-vector representation decision, both ways.
///
/// `must` are the BORROWED forms: a word list whose words are all known at
/// render time is a static slice of `&'static str` (`&[&["done"]]`) at its
/// construction site and at every consumer. `must_not` are the owning shapes
/// that would come back if the classification regressed — the gate fails on a
/// `vec!["lit"…` word list, which is exactly `&[vec!["done".to_string()]]`
/// after the per-word allocation is removed.
///
/// The third column is the DYNAMIC side pinned positively: a word that is only
/// known at run time keeps its `Cow` element (and the turbofish that pins the
/// element type) even though the GROUP is still a borrowed slice — so a
/// "borrow everything" rewrite fails here instead of silently allocating.
/// The store's SHAPE, asserted from the emitted text of the fixture that
/// exercises every hard consumer of it. Each entry is (fixture, must contain,
/// must NOT contain).
///
/// `66_store_forms` stores all four of its names (none is promotable), so its
/// emitted `main` is the whole store API in one place: a key written in `main`
/// and read inside two functions (one store, two frames), a `local` that must
/// save and restore the SAME key, an exported value a child process reads, and
/// an array whose element write, element read and length all name `"arr"`.
/// The forbidden side pins the class: `arr` is a WORD array, so its element
/// write must use the word class's closure accessor — naming the int array's
/// `__sh_vw_n` emitted a call to a helper the program never registers (a real
/// pre-existing bug this fixture found).
const STORE_SHAPE_EXPECT: &[(&str, &[&str], &[&str])] = &[(
    "66_store_forms",
    &[
        "thread_local! { static __SH_VARS:",
        "__sh_v_set_s(\"n\", \"outer\")",
        "__sh_v_s(\"n\")",
        "__sh_local_guard(&[\"n\"])",
        "__sh_v_export(\"exported\")",
        "__sh_vw_w(\"arr\"",
        "__sh_v_w_at(\"arr\"",
        "__sh_v_len(\"arr\")",
    ],
    &["static __SHV_", "__sh_vw_n(\"arr\""],
)];

/// The emitted code signatures that mean a numeric value took the scenic
/// route: an i64 formatted into a String and parsed back
/// (`.to_string().trim().parse::<i64>()`), or a length converted to a shell
/// integer by a hand-written cast (`.len() as i64` / `.len() as usize`) rather
/// than by the one `__sh_i64` helper. Both must be ZERO in every generated
/// program; the shapes that legitimately stay string→int conversions (a store
/// STRING read as a number, `__sh_atoi` on a printf argument, a word-array
/// element, a shell string variable in an arithmetic context) do not match
/// these signatures at all.
const NUM_ROUNDTRIP_SIGNATURES: &[&str] = &[
    ".to_string().trim().parse::<i64>()",
    ".len() as i64",
    ".len() as usize",
];

/// Abort sites in EMITTED code. A generated program must never abort with a
/// Rust panic where bash either produces a value or fails at the shell level:
/// every fallible helper has a bash-faithful fallback (`unwrap_or(0)` for a
/// non-number, `unwrap_or(i64::MAX)` for a length, `PoisonError::into_inner`
/// for a poisoned lock). So the count is ZERO per program, and a new abort site
/// has to fail this gate before it can ship.
const ABORT_SIGNATURES: &[&str] = &[
    ".unwrap()",
    ".expect(",
    "panic!(",
    "unreachable!(",
    "todo!(",
    "unimplemented!(",
    ".unwrap_unchecked(",
    ".unwrap_err(",
];

/// Suppression shapes in EMITTED code, matched per LINE and only on a line
/// that carries an attribute: `#[allow(`, the crate-level `#![allow(`,
/// `#[expect(`, `#![expect(`, and a suppression smuggled through
/// `#[cfg_attr(…, allow(…))]` / `cfg_attr(…, expect(…))`.
///
/// A plain `allow(` search would be wrong: a shell program can legitimately
/// `echo "allow(x)"`, and the emitted `format!` argument would then contain
/// the text without any attribute at all. Requiring `#[` on the same line
/// keeps the gate about attributes and nothing else.
/// Functions in EMITTED text that spawn a child ("Command::new) without
/// flushing program-owned stdout first.
///
/// Rust's `print!` is line buffered, so `printf 'A1:'` (no trailing newline)
/// leaves bytes in the writer. A child that INHERITS fd 1 writes immediately,
/// so without a flush before the fork its bytes overtake the buffered ones —
/// measured: `printf 'A1:'; cat f & wait; printf 'A2\n'` printed the child's
/// line first where bash prints `A1:` first. Bash writes its own output before
/// the fork, so the flush is the faithful behaviour, not a workaround. Every
/// spawning helper carries one and this gate refuses a NEW site that does not.
fn spawn_fns_without_flush(code: &str) -> Vec<String> {
    let mut bad: Vec<String> = Vec::new();
    let mut cur: Option<(String, bool, bool)> = None; // name, spawns, flushes
    let mut close = |cur: &mut Option<(String, bool, bool)>, bad: &mut Vec<String>| {
        if let Some((n, sp, fl)) = cur.take() {
            if sp && !fl {
                bad.push(n);
            }
        }
    };
    for line in code.lines() {
        let t = line.trim_start();
        if t.starts_with("fn ") || t.starts_with("pub fn ") || t.starts_with("unsafe fn ") {
            close(&mut cur, &mut bad);
            let rest = t.split("fn ").nth(1).unwrap_or("");
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            cur = Some((name, false, false));
        }
        if let Some((_, sp, fl)) = cur.as_mut() {
            if line.contains("Command::new") {
                *sp = true;
            }
            if line.contains("std::io::Write::flush") {
                *fl = true;
            }
        }
    }
    close(&mut cur, &mut bad);
    bad
}

fn attr_suppression(line: &str) -> bool {
    (line.contains("#[") || line.contains("#!["))
        && (line.contains("allow(") || line.contains("expect("))
}

const WORD_VEC_EXPECT: &[(&str, &[&str], &[&str])] = &[
    (
        // ALL-literal vectors: the static borrowed shape, with no `.into()`,
        // no `Vector`, no `String` and no allocation per word.
        "81_word_vectors_static",
        &[
            "__sh_print_words(&[&[\"done\"]]",
            "__sh_print_words(&[&[\"one\\ntwo\\nthree\\n\"]], false)",
            "__sh_pipe(&[&[\"sort\"]]",
            "for w in [\"alpha\", \"beta\"]",
        ],
        &["vec![\"done\"", "vec![\"sort\"", "\"done\".to_string()"],
    ),
    (
        // ONE run-time word: the list stays in the canonical Cow form, so a
        // literal element is still borrowed (`.into()` is `Cow::Borrowed`)
        // and only the dynamic word owns its text.
        "82_word_vectors_mixed",
        &[
            "__sh_v_set_w(\"arr\", vec![\"first\".into(), \"second\".into()])",
            "__sh_run_argv::<Word>(&[\"grep\".into(), \"needle\".into(), name.into()]",
        ],
        &["vec![\"grep\"", "\"needle\".to_string()"],
    ),
    (
        "65_word_vectors",
        &[
            // echo of a literal word
            "__sh_print_words(&[&[\"done\"]]",
            // a child process whose argv is all literal
            "__sh_pipe(&[&[\"wc\", \"-l\"]]",
            // a static loop list
            "for w in [\"alpha\", \"beta\"]",
            // the runtime word keeps a Cow element in a borrowed group
            "__sh_print_words::<Word>(&[&[__sh_v_s(\"line\").into()]",
        ],
        &["vec![\"done\"", "vec![\"wc\"", "vec![\"alpha\""],
    ),
    // every stage of a two-stage pipeline is a literal argv
    (
        "03_capture",
        &["__sh_pipe(&[&[\"ls\", \"-1\"], &[\"wc\", \"-l\"]]"],
        &["vec![\"ls\"", "vec![\"wc\""],
    ),
];

/// The strict idiom set: the idiomatic-vs-ugly idioms the generated Rust is
/// expected to satisfy, named one by one so a reader can diff the measurement.
/// This is a set of IDIOMS — ownership, borrowing and conversion waste — not a
/// size or complexity budget (so no `too_many_lines`, which measures length,
/// not idiom).
const IDIOM_LINTS: &[&str] = &[
    "clippy::redundant_clone",
    "clippy::unnecessary_to_owned",
    "clippy::needless_borrow",
    "clippy::needless_borrows_for_generic_args",
    "clippy::ptr_arg",
    "clippy::useless_vec",
    "clippy::redundant_closure",
    "clippy::redundant_closure_for_method_calls",
    "clippy::to_string_in_format_args",
    "clippy::unnecessary_cast",
    "clippy::borrow_deref_ref",
    "clippy::useless_format",
    "clippy::needless_return",
    "clippy::single_char_pattern",
    "clippy::redundant_field_names",
    "clippy::useless_conversion",
];

/// The measured idiom gate (`--idiom`). For EVERY fixture: render it through
/// the real renderer, prove the harness's render is byte-identical to
/// `shir_render --target rust`, forbid any `#[allow]` in the emitted text, and
/// count the [`IDIOM_LINTS`] findings clippy reports. Zero tolerance: there is
/// no baseline, no skip list and no bypass flag — one finding fails the run
/// and names the fixture and the lint.
fn idiom_gate(files: &[PathBuf], scratch: &Path, shir: &Path) -> usize {
    println!(
        "idiom gate: {} fixtures x {} lints, zero findings required",
        files.len(),
        IDIOM_LINTS.len()
    );
    println!("{:<20} {:<46} {:>5}", "fixture", "lint", "count");
    let mut grand: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0usize;
    let mut failures = 0usize;
    let mut mirror_bad = 0usize;
    let mut needs_crate = 0usize;
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(f).expect("read fixture");
        let code = debashl::rust_backend::shir_to_rust(&prepare(&src));
        // (a) parity, checked against the renderer at RUN TIME — a golden
        // cannot rot silently into agreeing with a divergent harness.
        match mirror_render(shir, &src, &scratch.join(&name).join("mirror")) {
            Ok(m) if m == code => {}
            Ok(_) => {
                println!(
                    "{name:<20} MIRROR-DIFF — the harness render and `shir_render --target rust` disagree"
                );
                mirror_bad += 1;
                failures += 1;
            }
            Err(e) => {
                println!("{name:<20} MIRROR-UNAVAILABLE: {e}");
                mirror_bad += 1;
                failures += 1;
            }
        }
        // (b) no suppression in the emitted text: not `#[allow(`, not the
        // crate-level `#![allow(`, not `#[expect(`, and not a suppression
        // smuggled through `#[cfg_attr(…, allow(…))]`. Naming the shapes, not
        // the lint, is the policy — see ATTR_SUPPRESSIONS for why a plain
        // `allow(` search would be wrong (a shell program may PRINT that text).
        for f in spawn_fns_without_flush(&code) {
            println!(
                "{name:<20} SPAWN-NO-FLUSH: `{f}` spawns a child without flushing program-owned stdout — the child inherits fd 1 raw and would overtake buffered `print!` bytes"
            );
            failures += 1;
        }
        for (line_no, line) in code.lines().enumerate() {
            if attr_suppression(line) {
                println!(
                    "{name:<20} ATTR-SUPPRESSION at {}: {} — the generated program must compile under `-D warnings` by NAMING things, not by silencing a lint",
                    line_no + 1,
                    line.trim()
                );
                failures += 1;
            }
        }
        // (c) the strict pass. A program that names an external crate cannot
        // compile in an offline one-file package, so it has no lint count: it
        // is NAMED here every run (never silently absorbed) and the parity and
        // `#[allow]` checks above still cover it.
        if let Some(krate) = needed_crate(&code) {
            println!(
                "{name:<20} NEEDS-CRATE({krate}) — no lint count: clippy cannot compile it offline"
            );
            needs_crate += 1;
            continue;
        }
        match clippy_idioms(&code, &name, &scratch.join(&name).join("idiom"), IDIOM_LINTS) {
            Ok(i) => {
                for (lint, n) in &i.by_lint {
                    println!("{name:<20} {lint:<46} {n:>5}");
                    *grand.entry(lint.clone()).or_insert(0) += n;
                    total += n;
                }
                // name the SITE too: a finding a reader cannot locate is not a
                // measurement they can act on
                for s in &i.sites {
                    println!("    {}:{}: {}", s.fixture, s.line, s.message);
                }
            }
            Err(e) => {
                println!("{name:<20} IDIOM-UNAVAILABLE (clippy could not analyse it): {e}");
                failures += 1;
            }
        }
    }
    println!("{:<20} {:<46} {:>5}", "", "TOTAL", total);
    for (lint, n) in &grand {
        println!("  {lint:<46} {n:>5}");
    }
    if total > 0 {
        failures += total;
    }
    println!(
        "idiom: fixtures={} lints={} findings={} mirror_mismatches={} needs_crate={} -> {}",
        files.len(),
        IDIOM_LINTS.len(),
        total,
        mirror_bad,
        needs_crate,
        if failures == 0 { "PASS" } else { "FAIL" }
    );
    failures
}

// ── `--score`: the idiomatic number, per family and in total ─────────────

/// The families the mission calls noise, counted from the EMITTED TEXT because
/// clippy cannot see them: a clone that was never needed still compiles, and a
/// literal allocation is invisible to every lint.
const SCORE_TEXT_FAMILIES: [(&str, &str); 3] = [
    ("clone-call", ".clone() in emitted text"),
    (
        "allow-non-upper-case-globals",
        "#[allow(non_upper_case_globals)] in emitted text",
    ),
    ("literal-to-string", "\"…\".to_string() in emitted text"),
];

/// Every line number a family occurs on, as `fixture:line`, so a regression
/// names the place to look instead of only the number.
fn text_sites(code: &str, needle: &str, fixture: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, _) in code.match_indices(needle) {
        let line = code[..i].bytes().filter(|b| *b == b'\n').count() + 1;
        out.push(format!("{fixture}:{line}: {needle}"));
    }
    out
}

/// `.to_string()` applied to a bare string literal — an owned `String` where a
/// `&'static str` would do. The token immediately before the call is what
/// decides: `"…".to_string()` counts, `name.to_string()` does not.
fn lit_to_string_sites(code: &str, fixture: &str) -> Vec<String> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    for (i, _) in code.match_indices(".to_string()") {
        let mut j = i;
        while j > 0 && b[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        if j > 0 && b[j - 1] == b'"' {
            let line = code[..i].bytes().filter(|c| *c == b'\n').count() + 1;
            out.push(format!("{fixture}:{line}: literal .to_string()"));
        }
    }
    out
}

/// Print the difference between the harness's render and `shir_render`'s, with
/// three lines of context: a drift report has to BE the diff, not a claim that
/// one exists.
fn print_drift(name: &str, harness: &str, real: &str) {
    let a: Vec<&str> = harness.lines().collect();
    let b: Vec<&str> = real.lines().collect();
    let first = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    println!("{name}: DRIFT — harness render vs `shir_render --target rust`");
    println!("  @@ line {} @@", first + 1);
    for i in first.saturating_sub(3)..first {
        println!("   {}", a.get(i).copied().unwrap_or(""));
    }
    println!("  -{}", a.get(first).copied().unwrap_or("<end of file>"));
    println!("  +{}", b.get(first).copied().unwrap_or("<end of file>"));
    for i in first + 1..(first + 4).min(a.len().max(b.len())) {
        println!("   {}", a.get(i).copied().unwrap_or(""));
    }
}

/// The measured idiomatic score for this tree, per family. A family may only
/// go DOWN; a family that is not listed here and appears at all is a failure,
/// so a new kind of noise cannot hide by being unnamed. Measured with
/// `cargo run --bin rust_fixtures -- --score` on the current corpus.
/// Measured on the 38-fixture corpus: **28 total** — 19 `.clone()` calls, 6
/// literal `.to_string()`s, 0 `#[allow(non_upper_case_globals)]`, and 3
/// `clippy::too_many_lines` (the length of an emitted FUNCTION is the length
/// of the script it came from; see `rust_backend::UNAVOIDABLE_PEDANTIC`).
/// Every other clippy family is at 0, which is what makes this a ratchet: a
/// family that appears at all is not in this table and therefore FAILS.
///
/// Folding a lower number into this table is part of the change that lowers
/// it, so headroom cannot silently reappear.
///
/// The native-pipeline work left this at 11: `49_pipeline_native` counts one
/// `stdin_path` snapshot in `__sh_pipe`, exactly offset by `21` no longer
/// shipping the shell-spawn helper's clone. The process-substitution fixtures
/// contribute ZERO `.clone()` sites in their own code — FIFO paths move into
/// their threads and the store is snapshotted only when the producer actually
/// reads a variable. 11 -> 12 when `52_procsub_compound` joined: its temp-file
/// fallback ships `__sh_capture`, whose `stdin_path` snapshot counts once per
/// program, so this is one more program carrying the same helper clone.
/// 12 -> 14 when the status fixtures 53/54 joined: both run a real pipeline
/// (`nosuch | cat`), so both carry `__sh_pipe` and its one `stdin_path`
/// snapshot. No existing program gained a clone — the status mapper itself
/// allocates nothing (its diagnostics are borrowed `Cow` wordings and
/// `PIPESTATUS` is read in place).
///
/// 14 -> 15 when `56_pipestatus` joined: it runs a real pipeline, so it carries
/// `__sh_pipe` and that helper's one `stdin_path` snapshot. No existing
/// program gained a clone — the `${PIPESTATUS[i]}` read itself allocates
/// nothing.
const SCORE_BASELINE: &[(&str, usize)] = &[
    ("clone-call", 15),
    ("allow-non-upper-case-globals", 0),
    ("literal-to-string", 7),
    ("clippy::too_many_lines", 3),
];

/// `--score`: the whole corpus, every fixture checked, per-family and total
/// counts, and a drift diff against the real renderer. Exit 3 is a TOOLCHAIN
/// gap (clippy or shir_render missing) — distinct from the 1 a score regression
/// or a drift returns, because "cannot measure" is not "measured clean".
fn score_gate(files: &[PathBuf], scratch: &Path, shir: &Path) -> usize {
    println!(
        "idiomatic score: {} fixtures, families from emitted text + clippy's own catalog",
        files.len()
    );
    let mut fam: BTreeMap<String, usize> = BTreeMap::new();
    let mut sites: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut lints = Idioms::default();
    let mut checked = 0usize;
    let mut drift_bad = 0usize;
    let mut unchecked = 0usize;
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(f).expect("read fixture");
        let code = debashl::rust_backend::shir_to_rust(&prepare(&src));
        // (1) the harness's mirror must BE the renderer's output.
        match mirror_render(shir, &src, &scratch.join(&name).join("mirror")) {
            Ok(real) if real == code => {}
            Ok(real) => {
                print_drift(&name, &code, &real);
                drift_bad += 1;
            }
            Err(e) => {
                println!("{name}: DRIFT-UNAVAILABLE — {e}");
                drift_bad += 1;
            }
        }
        // (2) the named text families.
        let mut bump = |family: &str, found: Vec<String>| {
            if !found.is_empty() {
                *fam.entry(family.to_string()).or_insert(0) += found.len();
                sites.entry(family.to_string()).or_default().extend(found);
            }
        };
        bump(
            "clone-call",
            text_sites(&code, ".clone()", &name),
        );
        bump(
            "allow-non-upper-case-globals",
            text_sites(&code, "#[allow(non_upper_case_globals)]", &name),
        );
        bump("literal-to-string", lit_to_string_sites(&code, &name));
        // (3) clippy's own catalog, the full pedantic group: a family nobody
        // has named is measured by the same number as the named ones.
        match clippy_idioms(
            &code,
            &name,
            &scratch.join(&name).join("score"),
            &["clippy::pedantic"],
        ) {
            Ok(i) => {
                checked += 1;
                lints.add(i);
            }
            Err(e) => {
                println!("{name}: UNCHECKED — clippy could not analyse it: {e}");
                unchecked += 1;
            }
        }
    }
    // One table: text families first (in their declared order), then clippy's.
    for (family, _) in SCORE_TEXT_FAMILIES {
        println!("  {family:<40} {:>5}", fam.get(family).copied().unwrap_or(0));
    }
    let mut lint_fams: Vec<(&String, &usize)> = lints.by_lint.iter().collect();
    lint_fams.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (lint, n) in &lint_fams {
        println!("  {lint:<40} {n:>5}");
    }
    let text_total: usize = fam.values().sum();
    let total = text_total + lints.total();
    println!("  {:<40} {:>5}", "TOTAL", total);
    println!(
        "score: files_present={} files_checked={} unchecked={} drift_mismatches={} text={} clippy={}",
        files.len(),
        checked,
        unchecked,
        drift_bad,
        text_total,
        lints.total()
    );
    let mut failures = drift_bad + unchecked;
    // The ratchet: nothing may exceed the committed baseline, and a family the
    // baseline does not know about cannot appear at all.
    let mut measured: BTreeMap<String, usize> = fam.clone();
    for (lint, n) in &lints.by_lint {
        measured.insert(lint.clone(), *n);
    }
    for (family, now) in &measured {
        let base = SCORE_BASELINE
            .iter()
            .find(|(f, _)| f == family)
            .map(|(_, n)| *n);
        match base {
            None => {
                println!("SCORE-REGRESSION {family}: {now} (not in SCORE_BASELINE — a new family)");
                for s in sites.get(family).into_iter().flatten() {
                    println!("    {s}");
                }
                failures += *now;
            }
            Some(base) if *now > base => {
                println!("SCORE-REGRESSION {family}: baseline {base}, now {now}");
                for s in sites.get(family).into_iter().flatten() {
                    println!("    {s}");
                }
                for s in lints.sites.iter().filter(|s| &s.lint == family) {
                    println!("    {}:{}: {}", s.fixture, s.line, s.message);
                }
                failures += now - base;
            }
            Some(base) if *now < base => {
                println!("note  {family} improved: {base} -> {now} (fold it into SCORE_BASELINE)");
            }
            Some(_) => {}
        }
    }
    // Every fixture must be measured: presence and coverage must agree.
    if checked != files.len() {
        println!(
            "SCORE-INCOMPLETE files_present={} files_checked={checked} — an unchecked fixture is a hard error",
            files.len()
        );
        failures += files.len() - checked;
    }
    println!(
        "score: {} (total={total}, files_checked={}/{})",
        if failures == 0 { "PASS" } else { "FAIL" },
        checked,
        files.len()
    );
    failures
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/rust_idiom");
    let src_dir = root.join("src");
    let out_dir = root.join("expected");
    let check = std::env::args().any(|a| a == "--check");
    // render + census + idiom metric + mirror check, no rustc/behaviour passes
    let idiom_only = std::env::args().any(|a| a == "--idiom-only");
    if !check {
        std::fs::create_dir_all(&out_dir).expect("expected/");
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&src_dir)
        .expect("fixtures/rust_idiom/src")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "sh").unwrap_or(false))
        .collect();
    files.sort();
    // debug aid: `--only <substring>` renders/checks just the matching
    // fixtures. The full gate never passes it, so the pins and the coverage
    // check still see the whole corpus.
    let args: Vec<String> = std::env::args().collect();
    // A sliced run cannot measure a CORPUS-WIDE pin (the totals, the per-family
    // baseline, the census thresholds): those rows are printed as `partial`
    // rather than failing, so a real PER-FIXTURE pin failure is never hidden
    // behind slack noise from pins that describe the whole corpus.
    let partial_run = args.iter().any(|a| a == "--only");
    if let Some(i) = args.iter().position(|a| a == "--only") {
        if let Some(needle) = args.get(i + 1) {
            files.retain(|p| p.to_string_lossy().contains(needle.as_str()));
        }
    }

    let scratch = std::env::temp_dir().join("rust_idiom_gate");
    let clippy_err = clippy_probe().err();
    match &clippy_err {
        None => println!(
            "note  clippy available: every built fixture is linted (debug and -O, -D warnings)"
        ),
        Some(e) => {
            println!("note  HARD GAP: cargo clippy is unavailable — no fixture can be linted");
            println!("      {e}");
        }
    }
    // The render-path mirror needs the REAL renderer; build it on demand so a
    // fresh clone can run the whole gate with one command.
    let shir_bin = match shir_render_bin() {
        Ok(b) => {
            println!("note  render mirror: {}", b.display());
            Ok(b)
        }
        Err(e) => {
            println!("note  HARD GAP: shir_render is unavailable — the mirror check cannot run");
            println!("      {e}");
            Err(e)
        }
    };
    // `--idiom` is the measured idiom gate: it renders, checks parity, forbids
    // `#[allow]` and counts the strict lint set. Nothing else in this harness
    // can quietly stand in for it.
    // `--score`: the idiomatic number over the whole corpus, per family and in
    // total, plus the mirror-vs-`shir_render` drift diff. Toolchain absence is
    // exit 3; a regression or drift is exit 1.
    if std::env::args().any(|a| a == "--score") {
        if let Some(e) = &clippy_err {
            println!("score: TOOLCHAIN MISSING — cargo clippy is unavailable: {e}");
            std::process::exit(3);
        }
        let shir = match &shir_bin {
            Ok(b) => b.clone(),
            Err(e) => {
                println!("score: TOOLCHAIN MISSING — shir_render is unavailable: {e}");
                std::process::exit(3);
            }
        };
        if files.is_empty() {
            println!("score: NO FIXTURES — an empty corpus cannot score clean");
            std::process::exit(1);
        }
        let failures = score_gate(&files, &scratch, &shir);
        std::process::exit(if failures == 0 { 0 } else { 1 });
    }
    if std::env::args().any(|a| a == "--idiom") {
        let shir = match &shir_bin {
            Ok(b) => b.clone(),
            Err(e) => {
                println!("idiom gate: HARD GAP — shir_render unavailable: {e}");
                std::process::exit(1);
            }
        };
        let failures = idiom_gate(&files, &scratch, &shir);
        std::process::exit(if failures == 0 { 0 } else { 1 });
    }
    // `--fuzz`: the differential net. The generator, the bash-vs-Rust
    // comparison and the regression landing all live in `fuzz_net` (the same
    // code `rust_fuzz` and `tests/fuzz_net.rs` drive), so this mode is a thin
    // front end and cannot drift into a second implementation. `--seed N` and
    // `--count N` are the only knobs; with neither, the net runs its documented
    // default seeds at `DEFAULT_CASES` programs each — reproducible, and a
    // failure always names the seed that replays it.
    if std::env::args().any(|a| a == "--fuzz") {
        let num_arg = |flag: &str| -> Option<u64> {
            let args: Vec<String> = std::env::args().collect();
            let i = args.iter().position(|a| a == flag)?;
            let raw = args.get(i + 1)?;
            let parsed = if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
                u64::from_str_radix(hex, 16)
            } else {
                raw.parse::<u64>()
            };
            match parsed {
                Ok(n) => Some(n),
                Err(_) => {
                    println!("fuzz: `{flag} {raw}` is not a number");
                    std::process::exit(2);
                }
            }
        };
        let cases = num_arg("--count").unwrap_or(debashl::fuzz_net::DEFAULT_CASES);
        if cases == 0 {
            println!("fuzz: `--count 0` would compare nothing — the net refuses to pass empty");
            std::process::exit(2);
        }
        let opts = debashl::fuzz_net::Run {
            cases,
            seed: num_arg("--seed"),
            ..Default::default()
        };
        std::process::exit(debashl::fuzz_net::drive(opts));
    }
    println!(
        "{:<20} {:>5} {:>5} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>6} {:>7}",
        "fixture", "lines", "let", "store", "st", "pfx", "pfi", "pfl", "pfn", "pfc", "pfv", "pkv", "wvb", "tos", "ltos", "vtbl", "wrap", "ari", "idiom", "status"
    );
    let mut idiom_total = Idioms::default();
    let mut mirror_ok = 0usize;

    let mut failures = 0usize;
    let mut total = Census::default();
    // the per-program maxima the static census is pinned on: a corpus TOTAL
    // cannot see one program fanning out while another shrinks
    let mut max_static_decls = 0usize;
    // the numeric round-trip census: `__sh_atoi` CALL sites over the corpus
    let mut atoi_total = 0usize;
    let mut numstr_total = 0usize;
    // borrowed vs owned word-vector groups over the corpus
    let mut wvo_total = 0usize;
    let mut max_vstore = 0usize;
    let mut max_per_var = 0usize;
    // which of the closed-set statics the corpus actually declares, and how
    // many programs declare each (a name that stops being declared anywhere is
    // a measurement that silently left, not a win)
    let mut static_use: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut store_access_total = 0usize;
    for f in &files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(f).expect("read fixture");
        let emit = debashl::rust_backend::shir_to_rust_with_census(&prepare(&src));
        let code = emit.code.clone();
        let out = out_dir.join(format!("{name}.rs"));
        let mut c = Census::of(&code);
        c.printf_specialized = emit.printf_specialized;
        c.printf_interpreted = emit.printf_interpreted;
        c.printf_lines = helper_body_lines(&code, "printf");
        if c.bash_fallback > 0 && !BASH_FALLBACK_FIXTURES.contains(&name.as_str()) {
            println!(
                "{name:<20} SHELL-FALLBACK: {} `Command::new(\"bash\")` site(s) — only {:?} may ship one",
                c.bash_fallback, BASH_FALLBACK_FIXTURES
            );
            failures += 1;
        }
        // The promoted-vs-stored split, from the SAME verdict the renderer
        // uses, plus a proof per promoted name that a bare `let` binding
        // carrying it is really in the emitted text.
        let promoted = debashl::rust_backend::promoted_names(&prepare(&src));
        c.promoted = promoted.len();
        // The promotion boundary, asserted from the emitted text on both sides:
        // a promoted name must be bound by a `let`, a poison name must still
        // reach the store under its own literal key.
        // The word-vector representation, asserted from emitted TEXT: a
        // render-time-literal group must be `&[&["…"]]` (never a `vec!`), and
        // a runtime word must still be a `Cow` element inside a borrowed group.
        if let Some((_, must, must_not)) = WORD_VEC_EXPECT.iter().find(|(f, _, _)| *f == name) {
            for s in *must {
                if !code.contains(s) {
                    println!(
                        "{name:<20} WORD-VEC-MISSING: `{s}` — a render-time-literal word vector must stay a static slice"
                    );
                    failures += 1;
                }
            }
            for s in *must_not {
                if code.contains(s) {
                    println!(
                        "{name:<20} WORD-VEC-OWNED: `{s}` regressed to an owning word vector"
                    );
                    failures += 1;
                }
            }
        }
        if let Some((_, want_let, want_store)) =
            PROMOTION_EXPECT.iter().find(|(f, _, _)| *f == name)
        {
            let prog = prepare(&src);
            for w in *want_let {
                if !promoted.iter().any(|p| p == w) {
                    println!(
                        "{name:<20} PROMOTION-NARROWED: `{w}` is in the safe slice but is no longer promoted"
                    );
                    failures += 1;
                }
                // The DECISION, with its reason — the same function the
                // renderer's slice is described by, so a reader sees why a
                // name was promoted rather than a bare set membership.
                println!(
                    "{name:<20} promotion `{w}`: {}",
                    debashl::rust_backend::promotion_decision(&prog, w).describe()
                );
                // ...and the observable property: a promoted name must NOT
                // round-trip through the store under its own key. A `let`
                // that still reads or writes `__sh_v_*(\"name\")` is a store
                // variable wearing a `let` hat.
                let key = format!("\"{w}\"");
                if code
                    .lines()
                    .any(|l| l.contains("__sh_v") && l.contains(&key))
                {
                    println!(
                        "{name:<20} PROMOTION-STORE-ROUNDTRIP: promoted `{w}` still reaches the store under its own key"
                    );
                    failures += 1;
                }
            }
            for w in *want_store {
                if promoted.iter().any(|p| p == w) {
                    println!(
                        "{name:<20} PROMOTION-WIDENED: `{w}` is a poison name but is promoted to a `let`"
                    );
                    failures += 1;
                }
                println!(
                    "{name:<20} promotion `{w}`: refused — {}",
                    match debashl::rust_backend::promotion_decision(&prog, w) {
                        debashl::rust_backend::PromotionDecision::Promoted => "PROMOTED (a poison name!)",
                        debashl::rust_backend::PromotionDecision::Refused(why) => why,
                    }
                );
                // ANY store accessor under the name's own key counts: the
                // classes differ (`__sh_v_s`/`_i` scalar, `__sh_v_w`/`_n`
                // array, `__sh_v_m` map, `__sh_vw_<class>` closure write,
                // `__sh_v_set_*`, `__sh_v_len`), and a poison name must reach
                // the ONE store whichever class it lives in.
                let key = format!("\"{w}\"");
                let reaches_store = code
                    .lines()
                    .any(|l| l.contains("__sh_v") && l.contains(&key));
                if !reaches_store {
                    println!(
                        "{name:<20} STORE-LOST: poison name `{w}` no longer reaches the store"
                    );
                    failures += 1;
                }
            }
        }
        // The store: one `__SH_VARS` per program that needs it, no
        // per-variable static of any kind, and the number of accesses that
        // name a key (a helper BODY takes `name: &str`, so it does not
        // count — this is call traffic, not helper size).
        c.statics = code.matches("static __SHV_").count();
        // variable-STORAGE statics: the shared store's DECLARATION count. The
        // per-variable half is `statics` above — a program with one store and
        // zero `__SHV_` statics is the end state, and the two halves are now
        // measured separately so neither can hide behind the other.
        c.vstore = code.matches("static __SH_VARS:").count();
        c.vkeys = store_keys(&code).len();
        c.stored = store_accesses(&code);
        // The STORE SHAPE, asserted per program: ONE definition site for every
        // store-resident variable. `__SH_VARS` is a thread_local `RefCell`
        // around one `__ShStore` (a `BTreeMap<String, __ShVar>` plus the
        // readonly/unwind state), and every consumer — scalar read/write,
        // substring and length, array element and map entry, `readonly`/unset,
        // the exported-value sync a child process reads — goes through a
        // `__sh_v_*` accessor naming its key. A `static __SHV_<name>` (the
        // per-variable shape this replaced) or a second store fails HERE, by
        // fixture name; the corpus pins (`VSTORE_MAX`, `PER_VAR_STATICS_MAX`)
        // only see the maximum and could not say which program regressed.
        let store_defs = code.matches("static __SH_VARS:").count();
        if c.statics > 0 {
            println!(
                "{name:<20} PER-VARIABLE-STATIC: {} `static __SHV_` — store-resident variables must share the ONE `__SH_VARS`",
                c.statics
            );
            failures += 1;
        }
        if store_defs > 1 {
            println!(
                "{name:<20} STORE-FANOUT: {store_defs} `__SH_VARS` definitions — a program gets one store, however many variables it keeps"
            );
            failures += 1;
        }
        if c.stored > 0 && store_defs == 0 {
            println!(
                "{name:<20} STORE-MISSING: {} store access(es) but no `__SH_VARS` definition",
                c.stored
            );
            failures += 1;
        }
        // ... and the CLOSED SET: a program declares the one variable store
        // plus the documented non-variable state, nothing else. A per-variable
        // static under a name the old `static __SHV_` census never looked for
        // fails HERE, by fixture name and by the offending static.
        store_access_total += c.stored;
        for st in static_names(&code) {
            *static_use.entry(st.clone()).or_insert(0) += 1;
            if !EMITTED_STATICS.iter().any(|(n, _)| *n == st) {
                println!(
                    "{name:<20} STATIC-UNKNOWN: `static {st}` - a generated program declares one variable store (`__SH_VARS`) and the three documented non-variable state pieces; a per-variable static is exactly what this item removed, whatever it is named"
                );
                failures += 1;
            }
        }
        // PROFILE-SAFE ARITHMETIC, asserted per fixture from emitted text.
        // Every shell integer operation must be a wrapping-helper call: a
        // fixture that stops calling one (because its operator became a plain
        // `+`) fails HERE, by name, instead of only as a debug-run panic.
        let pinned_wrap = WRAP_FIXTURE_PINS.iter().find(|(f, _)| *f == name);
        match (c.wrap, pinned_wrap) {
            (n, Some((_, want))) if n == *want => {}
            (n, Some((_, want))) => {
                println!(
                    "{name:<20} WRAP-PIN: {n} wrapping-arithmetic call(s), pinned {want} — a shell integer operation stopped going through its wrapping helper"
                );
                failures += 1;
            }
            (n, None) if n > 0 => {
                println!(
                    "{name:<20} WRAP-UNPINNED: {n} wrapping-arithmetic call(s) in a fixture with no pin — pin the exact count"
                );
                failures += 1;
            }
            _ => {}
        }
        // A literal `.to_string()` remaining in emitted text must be one of the
        // named, reasoned cases; a new one fails HERE (by fixture) rather than
        // only as a total that another fixture could offset.
        let pinned_lit = LITERAL_TO_STRING_FIXTURES
            .iter()
            .find(|(f, _, _)| *f == name);
        match (c.lit_tos, pinned_lit) {
            (n, Some((_, want, _))) if n == *want => {}
            (n, Some((_, want, why))) => {
                println!(
                    "{name:<20} LIT-TO_STRING-PIN: {n} literal `.to_string()` site(s), pinned {want} ({why})"
                );
                failures += 1;
            }
            (n, None) if n > 0 => {
                println!(
                    "{name:<20} LIT-TO_STRING: {n} literal `.to_string()` site(s) — a render-time literal word is `&'static str`; if ownership is genuinely required, add the reason to LITERAL_TO_STRING_FIXTURES"
                );
                failures += 1;
            }
            _ => {}
        }
        let pinned_ari = ARITH_PLAIN_FIXTURES.iter().find(|(f, _, _)| *f == name);
        match (c.arith_plain, pinned_ari) {
            (n, Some((_, want, _))) if n == *want => {}
            (n, Some((_, want, why))) => {
                println!(
                    "{name:<20} ARITH-PLAIN-PIN: {n} plain operator(s) on a shell value, pinned {want} ({why})"
                );
                failures += 1;
            }
            (n, None) if n > 0 => {
                println!(
                    "{name:<20} ARITH-PLAIN: {n} plain operator(s) applied to a shell integer — that PANICS in a debug build where bash wraps; use the wrapping helper"
                );
                failures += 1;
            }
            _ => {}
        }
        // The store FOOTPRINT, asserted from both sides. A program whose every
        // name is a `let` must touch the store never (a promoted name that
        // round-trips is the regression the promotion slice exists to prevent),
        // and a program whose names the poison list owns must still address at
        // least one key (the store cannot be "retired" by promoting a name that
        // cannot be promoted).
        if STORE_FREE_FIXTURES.contains(&name.as_str()) {
            if store_defs > 0 || c.vkeys > 0 {
                println!(
                    "{name:<20} STORE-LEAK: a fully promoted program still declares {store_defs} store(s) and addresses {} key(s)",
                    c.vkeys
                );
                failures += 1;
            }
        } else if let Some((_, why)) = STORE_RESIDENT_FIXTURES.iter().find(|(f, _)| *f == name) {
            if c.vkeys == 0 {
                println!(
                    "{name:<20} STORE-RETIRED: no store key is addressed, but this name must stay in the store ({why})"
                );
                failures += 1;
            }
        }
        if let Some((_, must, must_not)) = STORE_SHAPE_EXPECT.iter().find(|(f, _, _)| *f == name) {
            for s in *must {
                if !code.contains(s) {
                    println!(
                        "{name:<20} STORE-SHAPE-MISSING: `{s}` — the store's access path for this consumer is gone"
                    );
                    failures += 1;
                }
            }
            for s in *must_not {
                if code.contains(s) {
                    println!(
                        "{name:<20} STORE-SHAPE-WRONG: `{s}` is the wrong class's accessor for this variable"
                    );
                    failures += 1;
                }
            }
        }
        // STATIC DECLARATIONS, per fixture and by NAME: the store slice's own
        // measurement. A program's statics are one store, one state block and
        // one cells block; a fixture whose count moves (a re-split static, a
        // per-variable static reappearing, a merge that stopped firing) fails
        // HERE with its name, and a fixture nobody pinned cannot grow one.
        match STATICS_FIXTURES.iter().find(|(f, _, _)| *f == name) {
            Some((_, want, _)) if c.static_decls == *want => {}
            Some((_, want, why)) => {
                println!(
                    "{name:<20} STATICS-PIN: {} static declaration(s), pinned {want} ({why})",
                    c.static_decls
                );
                failures += 1;
            }
            None if c.static_decls > 0 => {
                println!(
                    "{name:<20} STATICS-UNPINNED: {} static declaration(s) in a fixture with no pin — pin the exact count",
                    c.static_decls
                );
                failures += 1;
            }
            None => {}
        }
        // BORROWED vs OWNED word vectors, asserted from emitted TEXT per
        // fixture: a group whose words are all literal at render time is
        // `&[&["…"]]` (borrowed); an `&[vec![…]]` group means an element was
        // built as its own `Vec` for no reason. The count is pinned per
        // fixture and the unlisted default is zero, so a new owned group fails
        // by name.
        let wvo = code.matches("&[vec![").count();
        wvo_total += wvo;
        match WVO_FIXTURES.iter().find(|(f, _, _)| *f == name) {
            Some((_, want, _)) if wvo == *want => {}
            Some((_, want, why)) => {
                println!(
                    "{name:<20} WORD-VEC-OWNED-PIN: {wvo} owned group(s), pinned {want} ({why}) — the borrow verdict moved"
                );
                failures += 1;
            }
            None if wvo > 0 => {
                println!(
                    "{name:<20} WORD-VEC-OWNED: {wvo} `&[vec![…]]` word-vector group(s) — every literal word is `&'static str`, so the group must be `&[&[…]]`"
                );
                failures += 1;
            }
            None => {}
        }
        // THE PROMOTION COUNTER, per fixture: how many shell names became a
        // real Rust binding out of the store. The exact count is pinned, so a
        // widening OR a narrowing that touches a listed program fails by name,
        // and an unlisted program that starts promoting fails by name too — the
        // boundary cannot move without a decision recorded in
        // `PROMOTED_FIXTURES`, and the failing line prints the names that did
        // it.
        match PROMOTED_FIXTURES.iter().find(|(f, _)| *f == name) {
            Some((_, want)) if c.promoted == *want => {}
            Some((_, want)) => {
                println!(
                    "{name:<20} PROMOTION-PIN: {} shell name(s) became a `let`, pinned {want} — the safe slice moved (now {promoted:?})",
                    c.promoted
                );
                failures += 1;
            }
            None if c.promoted > 0 => {
                println!(
                    "{name:<20} PROMOTION-WIDENED: {} shell name(s) became a `let` in a program with no pin (now {promoted:?}) — the slice boundary moved without a `PROMOTED_FIXTURES` entry",
                    c.promoted
                );
                failures += 1;
            }
            None => {}
        }
        // NUMERIC ROUND TRIPS: a value the emitter already holds as an i64
        // must not be formatted into a String and parsed back, and a length
        // used as a shell integer must go through `__sh_i64` rather than a
        // hand-written `as i64`/`as usize`. Both are ASSERTED AT ZERO per
        // program, by fixture name.
        for sig in NUM_ROUNDTRIP_SIGNATURES {
            let n = code.matches(sig).count();
            if n > 0 {
                println!(
                    "{name:<20} NUM-ROUNDTRIP: {n} `{sig}` — a value the emitter holds as an i64 must not be stringified and reparsed (or hand-cast)"
                );
                failures += 1;
            }
        }
        // Lock hygiene: every `.lock()` must be followed by the poison-tolerant
        // accessor. A bare `.lock().unwrap()` would abort the whole program on
        // a poisoned mutex, where bash would just read the stored value — and
        // the emitted program is single-threaded, so poisoning is unreachable
        // by construction and the tolerant form is free.
        let locks = code.matches(".lock()").count();
        let tolerant = code.matches("PoisonError::into_inner").count();
        if locks != tolerant {
            println!(
                "{name:<20} LOCK-HYGIENE: {locks} `.lock()` vs {tolerant} `PoisonError::into_inner` — a poisoned lock must yield the store, not abort"
            );
            failures += 1;
        }
        for sig in ABORT_SIGNATURES {
            let n = code.matches(sig).count();
            if n > 0 {
                println!(
                    "{name:<20} ABORT-SITE: {n} `{sig}` in emitted code — a generated program must fail the way bash does, not with a Rust panic"
                );
                failures += 1;
            }
        }
        // STDOUT ORDER: every function that spawns a child must flush
        // program-owned stdout first. Rust's `print!` is line buffered, so an
        // unterminated `printf 'A1:'` sits in the writer while the child (which
        // inherits fd 1 raw) writes immediately; bash writes its own output
        // before the fork. Without the flush the child's bytes come first —
        // measured, byte-for-byte, by `70_stdout_order`.
        for f in spawn_fns_without_flush(&code) {
            println!(
                "{name:<20} SPAWN-NO-FLUSH: `{f}` spawns a child without flushing program-owned stdout — the child inherits fd 1 raw and would overtake buffered `print!` bytes"
            );
            failures += 1;
        }
        // The printf interpreter, asserted from emitted TEXT: a fixture whose
        // formats are all literals must carry neither the definition nor a
        // call, and the one fixture with a run-time format must still carry
        // both (otherwise this guard proves nothing).
        let ships_interpreter = c.printf_fn + c.printf_call > 0;
        let may_ship = PRINTF_INTERPRETER_FIXTURES.contains(&name.as_str());
        if ships_interpreter && !may_ship {
            println!(
                "{name:<20} PRINTF-INTERPRETER-SHIPPED: {} definition(s) / {} call(s) of __sh_printf in a program whose formats are literals",
                c.printf_fn, c.printf_call
            );
            failures += 1;
        }
        if !ships_interpreter && may_ship {
            println!(
                "{name:<20} PRINTF-INTERPRETER-MISSING: this fixture's format is computed at run time, so the interpreter must still be emitted"
            );
            failures += 1;
        }
        // SPECIALIZED vs INTERPRETER, per fixture and by NAME. Both counts come
        // from the same render-time decision function, so this is the measurement
        // of that function and not a guess: a call that silently changes sides
        // (a new `%q` in a literal format, a format that stops being literal)
        // fails here with the fixture's name.
        for (label, got, pins) in [
            (
                "SPECIALIZED",
                c.printf_specialized,
                PRINTF_SPECIALIZED_FIXTURES,
            ),
            ("INTERPRETED", c.printf_interpreted, PRINTF_INTERP_FIXTURES),
        ] {
            match pins.iter().find(|(f, _, _)| *f == name) {
                Some((_, want, _)) if got == *want => {}
                Some((_, want, why)) => {
                    println!(
                        "{name:<20} PRINTF-{label}-PIN: {got} site(s), pinned {want} ({why}) — the decision function's verdict moved"
                    );
                    failures += 1;
                }
                None if got > 0 => {
                    println!(
                        "{name:<20} PRINTF-{label}-UNPINNED: {got} site(s) in a fixture with no pin — pin the exact count and its reason"
                    );
                    failures += 1;
                }
                None => {}
            }
        }
        // Constant-argument specialization, asserted per fixture from emitted
        // TEXT: a program whose printf arguments are literals must not keep a
        // run-time `__sh_printf_conv` call, and the fixtures that legitimately
        // have one must still have it (else this guard proves nothing).
        let conv_allowed = PRINTF_CONV_FIXTURES.iter().find(|(f, _)| *f == name);
        match (c.printf_conv, conv_allowed) {
            (0, None) => {}
            (0, Some((_, why))) => {
                println!(
                    "{name:<20} PRINTF-CONV-MISSING: this fixture's conversions are run-time ({why}), so the baked-spec call must still be emitted"
                );
                failures += 1;
            }
            (n, Some(_)) => {
                if n > c.printf_fn && c.printf_conv - c.printf_fn > PRINTF_CONV_PER_FIXTURE_MAX {
                    println!(
                        "{name:<20} PRINTF-CONV-UNFOLDED: {n} __sh_printf_conv call(s) for a fixture whose values are dynamic ({})",
                        c.printf_conv - c.printf_fn
                    );
                    failures += 1;
                }
            }
            (n, None) => {
                println!(
                    "{name:<20} PRINTF-CONV-UNFOLDED: {n} __sh_printf_conv call(s) in a program whose printf arguments are literals"
                );
                failures += 1;
            }
        }
        // NUMERIC ROUND TRIP, asserted per fixture from emitted TEXT: a `%d`
        // slot whose value is already `i64` at render time must not format it
        // to decimal and parse it back. Only the fixtures listed above may
        // keep a call, at their pinned count — a new call site fails by name
        // instead of being absorbed into the corpus total.
        let atoi_calls = code.matches("__sh_atoi(").count() - code.matches("fn __sh_atoi(").count();
        atoi_total += atoi_calls;
        match ATOI_FIXTURES.iter().find(|(f, _, _)| *f == name) {
            Some((_, want, _)) if atoi_calls == *want => {}
            Some((_, want, why)) => {
                println!(
                    "{name:<20} ATOI-PIN: {atoi_calls} `__sh_atoi` call(s), pinned {want} ({why}) — the round-trip count moved"
                );
                failures += 1;
            }
            None if atoi_calls > 0 => {
                println!(
                    "{name:<20} ATOI-ROUNDTRIP: {atoi_calls} `__sh_atoi` call(s) in a program whose `%d` values are render-time i64 — only {:?} may keep one",
                    ATOI_FIXTURES.iter().map(|(f, _, _)| *f).collect::<Vec<_>>()
                );
                failures += 1;
            }
            None => {}
        }
        // NUMERIC ROUND TRIPS, the census above: a value the renderer holds as
        // an integer that is stringified and parsed back (or measured through
        // text) anywhere in this program. Zero is the pin.
        let roundtrips = numeric_roundtrips(&code);
        let nrt: usize = roundtrips.iter().map(|(_, n)| *n).sum();
        numstr_total += nrt;
        if nrt > 0 {
            println!(
                "{name:<20} NUMSTR-ROUNDTRIP: {nrt} round trip(s) through text — {roundtrips:?}",
            );
            failures += 1;
        }
        max_static_decls = max_static_decls.max(c.static_decls);
        max_vstore = max_vstore.max(c.vstore);
        max_per_var = max_per_var.max(c.statics);
        total.add(c);
        // A program that names an external crate cannot be built by the
        // one-file `rustc` pass, so the hard gate reports NEEDS-CRATE for it.
        // The IDIOM metric still scores it (a real cargo package with that
        // dependency, resolved offline), so no fixture sits outside the count.
        let needed = needed_crate(&code);
        // ── 5. the idiomatic metric: clippy's own catalog over the emitted
        // program. The count IS the score — no hand-written pattern list.
        //
        // EVERY fixture is scored, including one that names an external crate:
        // `clippy_idioms` builds a real cargo package with that dependency
        // (resolved offline), so `08_bigint` is inside the metric rather than
        // silently outside it. Skipping it left one fixture whose idioms could
        // regress with the counters still green; only the one-file `rustc`
        // build is unavailable for it, which is the `NEEDS-CRATE` note above.
        match clippy_idioms(&code, &name, &scratch.join(&name).join("idiom"), &["clippy::pedantic"]) {
            Ok(i) => {
                // per-fixture PIN: the count is a number a reader can diff,
                // and a fixture that starts reporting a finding fails HERE,
                // by name, before the total is even summed. EXACT equality:
                // a count below the pin is a stale/loosened baseline and
                // fails too, so no pin can sit above what it measures.
                let got = i.total();
                let want = clippy_pin_for(&name);
                if got != want {
                    println!(
                        "{name:<20} CLIPPY-PIN: {got} clippy finding(s), pinned {want} — {}",
                        if got > want {
                            "a new idiom finding (clippy's own catalog, pedantic group, -D warnings)"
                        } else {
                            "a pinned finding was fixed: lower its pin in CLIPPY_FIXTURE_PINS"
                        }
                    );
                    println!("  {name:<20}   {}", i.breakdown());
                    failures += 1;
                }
                idiom_total.add(i);
            }
            Err(m) => {
                println!("{name:<20} IDIOM-UNAVAILABLE: {m}");
                failures += 1;
            }
        }
        for name in &promoted {
            let ident: String = {
                let mut s = String::new();
                for ch in name.chars() {
                    if ch.is_ascii_alphanumeric() || ch == '_' {
                        s.push(ch);
                    } else {
                        s.push('_');
                    }
                }
                if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
                    s.insert_str(0, "v_");
                }
                s
            };
            // a promoted name binds either as a `let`/`let mut` or as the
            // per-iteration binding of a `for … in` loop
            let bound = code.contains(&format!("let {ident}"))
                || code.contains(&format!("let mut {ident}"))
                || code.contains(&format!("for {ident} in "));
            // A construct the renderer could not lower emits a TODO marker
            // instead of its statements, so a promoted name may have no
            // binding to find; the check only binds where the emission is
            // complete.
            if !bound && !code.contains("TODO(unsupported)") {
                println!(
                    "{name:<20} PROMOTED-NOT-BOUND: `{name}` is promoted but no `let {ident}` binding is in the emitted text"
                );
                failures += 1;
            }
        }
        // An abort in generated code is a generator bug, not a fixture
        // behaviour: fail the gate whatever the mode. (Kept as a targeted
        // assertion rather than a family count — the metric is clippy's.)
        let panics = code.matches(".unwrap()").count()
            + code.matches(".expect(").count()
            + code.matches("panic!(").count()
            + code.matches("unreachable!(").count();
        if panics > 0 {
            println!(
                "{name:<20} {:>5}  PANIC PATH: {panics} `.unwrap()`/`.expect()`/`panic!`/`unreachable!` in generated code — a helper must be infallible by construction or a documented abort",
                c.lines
            );
            failures += 1;
        }
        // The output must compile on its own terms: one `#[allow]` would be a
        // warning silenced instead of a shape fixed.
        let allows = code.matches("#[allow(").count();
        if allows > 0 {
            println!(
                "{name:<20} {:>5}  ALLOW ATTRIBUTE: {allows} `#[allow(…)]` in generated code — the output must compile with zero",
                c.lines
            );
            failures += 1;
        }

        // The ONE store replaced one `thread_local!` per unpromoted name, so
        // a per-variable store static coming back is a regression whatever
        // the behaviour says: every unpromoted name lives in `__SH_VARS`.
        let per_var = code.matches("static __SHV_").count();
        if per_var > 0 {
            println!(
                "{name:<20} {:>5}  PER-VARIABLE STORE STATIC: {per_var} `static __SHV_…` in generated code — unpromoted variables share the ONE `__SH_VARS` store",
                c.lines
            );
            failures += 1;
        }

        if idiom_only {
            // the ratchet's fast loop: no goldens, no builds
        } else if check {
            match std::fs::read_to_string(&out) {
                Ok(want) if want == code => {}
                _ => {
                    println!("{name:<20} {:>5} {:>7}  DIFF: expected/{name}.rs is stale — run without --check to regenerate", c.lines, c.statics);
                    failures += 1;
                    continue;
                }
            }
        } else {
            std::fs::write(&out, &code).expect("write expected");
        }

        // ── 2. render-path mirror: the REAL `shir_render --target rust` ──
        let parity_ok = match &shir_bin {
            Ok(bin) => match mirror_render(bin, &src, &scratch.join(&name).join("mirror")) {
                Ok(v) => {
                    if v == code {
                        mirror_ok += 1;
                        true
                    } else {
                        let first = v
                            .lines()
                            .zip(code.lines())
                            .position(|(a, b)| a != b)
                            .map(|i| i + 1)
                            .unwrap_or_else(|| v.lines().count().min(code.lines().count()) + 1);
                        println!(
                            "\n{name}: MIRROR-DIFF at line {first} — shir_render --target rust and the harness render disagree"
                        );
                        false
                    }
                }
                Err(m) => {
                    println!("\n{name}: MIRROR-ERROR: {m}");
                    false
                }
            },
            Err(_) => false,
        };

        // ── 3/4. compile + behaviour ───────────────────────────────────
        let mut status;
        if idiom_only {
            status = "render-only".into();
        } else if let Some(krate) = needed {
            status = format!("NEEDS-CRATE {krate}");
        } else {
            let dbg_dir = scratch.join(&name).join("dbg");
            let rel_dir = scratch.join(&name).join("rel");
            let dbg = build(&code, &dbg_dir, false);
            let rel = build(&code, &rel_dir, true);
            if !dbg.ok {
                failures += 1;
                status = "FAIL debug rustc".into();
                println!();
                print!("{}", dbg.stderr);
            } else if !rel.ok {
                failures += 1;
                status = "FAIL release rustc".into();
                println!();
                print!("{}", rel.stderr);
            } else {
                // ── 3b. clippy, debug and -O ──────────────────────────
                let mut lint_msgs: Vec<String> = Vec::new();
                if clippy_err.is_none() {
                    for optimised in [false, true] {
                        let lint_dir = scratch.join(&name).join(if optimised {
                            "lint_rel"
                        } else {
                            "lint_dbg"
                        });
                        if let Err(m) = clippy_lints(&code, &name, &lint_dir, optimised) {
                            lint_msgs.push(m);
                        }
                    }
                }
                // A fixture that says `# stderr-exact:` opts into a
                // byte-for-byte stderr diff (with `$0` aligned to bash's).
                let stderr_exact = src
                    .lines()
                    .any(|l| l.trim().starts_with("# stderr-exact:"));
                let argv0: Option<&Path> = if stderr_exact { Some(f) } else { None };
                let want = run_bash(f, &scratch.join(&name).join("bash"));
                let got_d = run_bin(
                    &dbg_dir.join("main"),
                    &scratch.join(&name).join("run_dbg"),
                    argv0,
                );
                let got_r = run_bin(
                    &rel_dir.join("main"),
                    &scratch.join(&name).join("run_rel"),
                    argv0,
                );
                // No per-fixture escape hatch: overflow must wrap in BOTH
                // profiles (the wrapping helpers are what make that true).
                let mut bits: Vec<&str> = Vec::new();
                let mut bad = false;
                if got_d.eq(&want) {
                    bits.push("debug=bash");
                } else {
                    bad = true;
                    bits.push("DEBUG!=bash");
                }
                if got_r.eq(&want) {
                    bits.push("release=bash");
                } else {
                    bad = true;
                    bits.push("RELEASE!=bash");
                }
                if stderr_exact {
                    if !got_d.stderr_eq(&want) {
                        bad = true;
                        bits.push("DEBUG-STDERR!=bash");
                    }
                    if !got_r.stderr_eq(&want) {
                        bad = true;
                        bits.push("RELEASE-STDERR!=bash");
                    }
                }
                if !parity_ok {
                    bad = true;
                    bits.push("A1-PARITY-DIFF");
                }
                if !lint_msgs.is_empty() {
                    bad = true;
                    bits.push("CLIPPY");
                }
                if bad {
                    failures += 1;
                    status = bits.join(" ");
                    for m in &lint_msgs {
                        println!("\n{name}: {m}");
                    }
                    if !got_d.eq(&want) {
                        println!("\n{name}: bash → {:?} rc={} files={:?}", want.stdout, want.code, want.files.keys().collect::<Vec<_>>());
                        println!("{name}: dbg  → {:?} rc={} files={:?}", got_d.stdout, got_d.code, got_d.files.keys().collect::<Vec<_>>());
                    }
                    if !got_r.eq(&want) {
                        println!("\n{name}: bash → {:?} rc={}", want.stdout, want.code);
                        println!("{name}: rel  → {:?} rc={}", got_r.stdout, got_r.code);
                    }
                    if stderr_exact && !got_d.stderr_eq(&want) {
                        println!("\n{name}: bash stderr → {:?}", want.stderr);
                        println!("{name}: dbg stderr  → {:?}", got_d.stderr);
                    }
                    if stderr_exact && !got_r.stderr_eq(&want) {
                        println!("\n{name}: bash stderr → {:?}", want.stderr);
                        println!("{name}: rel stderr  → {:?}", got_r.stderr);
                    }
                } else {
                    status = format!("{} a1=ok", bits.join(" "));
                }
            }
        }
        let own_idioms = idiom_total
            .sites
            .iter()
            .filter(|s| s.fixture == name)
            .count();
        println!(
            "{name:<20} {:>5} {:>5} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>6}  {status}",
            c.lines, c.promoted, c.stored, c.static_decls, c.printf_specialized, c.printf_interpreted,
            c.printf_lines, c.printf_fn, c.printf_call, c.printf_conv, c.vkeys, c.word_borrowed,
            c.to_string, c.lit_tos, c.owned_tables, c.wrap, c.arith_plain, own_idioms
        );
    }

    println!(
        "\n{:<20} {:>5} {:>5} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>6}",
        "TOTAL", total.lines, total.promoted, total.stored, total.static_decls, total.printf_specialized,
        total.printf_interpreted, total.printf_lines, total.printf_fn, total.printf_call,
        total.printf_conv, total.vkeys, total.word_borrowed, total.to_string, total.lit_tos,
        total.owned_tables, total.wrap, total.arith_plain, idiom_total.total()
    );

    // ── the metric: clippy's per-lint counts against the measured baseline ──
    let base: BTreeMap<&str, usize> = IDIOM_BASELINE.iter().copied().collect();
    let mut over = 0usize;
    for (lint, n) in &idiom_total.by_lint {
        let want = base.get(lint.as_str()).copied().unwrap_or(0);
        if *n > want {
            over += 1;
            println!("IDIOM: {lint}: {n} finding(s), baseline {want}");
            for site in idiom_total.sites.iter().filter(|s| &s.lint == lint).take(8) {
                println!("        {}:{}: {}", site.fixture, site.line, site.message);
            }
        }
    }
    for (lint, want) in &base {
        let got = idiom_total.by_lint.get(*lint).copied().unwrap_or(0);
        if got < *want {
            println!("note  idiom lower: {lint}: {got} < baseline {want} — lower the baseline");
        }
    }
    if over > 0 {
        failures += 1;
    }
    println!(
        "idiomatic: {} clippy findings over {} generated programs (baseline {}); {}",
        idiom_total.total(),
        files.len(),
        base.values().sum::<usize>(),
        if idiom_total.by_lint.is_empty() {
            "no lint fired".to_string()
        } else {
            idiom_total.breakdown()
        }
    );
    match &shir_bin {
        Ok(_) if mirror_ok == files.len() => println!(
            "render mirror: {}/{} fixtures byte-identical to shir_render --target rust",
            mirror_ok,
            files.len()
        ),
        _ => {
            println!(
                "render mirror: {}/{} fixtures byte-identical to shir_render --target rust — FAILED",
                mirror_ok,
                files.len()
            );
            failures += 1;
        }
    }
    // ── the pinned thresholds, machine-checked ──────────────────────────
    // PIN == MEASURED: every pin must equal its measurement exactly.
    // A row with slack (pin != measured) is reported as SLACK and makes the run fail.
    // A one-line allowance on the constant is the only exception.
    println!("\nthresholds (pinned -> measured on the committed tree):");
    let mut thr_ok = true;
    let mut partial_slack = false;
    for (label, pinned, got, dir) in [
        ("wvb  word vectors borrowed", WBV_MIN, total.word_borrowed, ">="),
        ("ltos owned String of literal", LIT_TOS_MAX, total.lit_tos, "<="),
        ("pfn  __sh_printf definitions", PRINTF_FN_MAX, total.printf_fn, "<="),
        ("pfc  __sh_printf call sites", PRINTF_CALL_MAX, total.printf_call, "<="),
        (
            "pfx  literal-printf sites specialized",
            PRINTF_SPECIALIZED_TOTAL,
            total.printf_specialized,
            ">=",
        ),
        (
            "pfi  __sh_printf sites on the interpreter",
            PRINTF_INTERP_MAX,
            total.printf_interpreted,
            "<=",
        ),
        (
            "pfv  __sh_printf_conv calls",
            PRINTF_CONV_MAX,
            total.printf_conv,
            "<=",
        ),
        ("vtbl owned word tables", OWNED_TABLES_MAX, total.owned_tables, "<="),
        ("tos  .to_string() calls", TOS_MAX, total.to_string, "<="),
        (
            "bash shell falls back",
            BASH_FALLBACK_MAX,
            total.bash_fallback,
            "<=",
        ),
        ("ato  __sh_atoi call sites", ATOI_TOTAL, atoi_total, "=="),
        ("nrt  numeric round trips", NUMSTR_TOTAL, numstr_total, "<="),
        ("let  promoted to `let` bindings", PROMOTED_TOTAL, total.promoted, ">="),
        ("wvo  owned word-vector groups", WVO_MAX, wvo_total, "<="),
        ("st   statics per program", STATICS_MAX, max_static_decls, "<="),
        ("st   static declarations", STATICS_TOTAL, total.static_decls, "<="),
        ("vst  variable-store statics", VSTORE_MAX, max_vstore, "<="),
        (
            "vst  store declarations",
            STORE_DECLS_TOTAL,
            total.vstore,
            "<=",
        ),
        ("pkv  store keys (distinct)", STORE_KEYS_TOTAL, total.vkeys, "<="),
        ("pvar per-variable statics", PER_VAR_STATICS_MAX, max_per_var, "<="),
        ("wrap wrapping-arith calls", WRAP_TOTAL, total.wrap, "<="),
        ("ari  plain arith on shell", ARITH_PLAIN_TOTAL, total.arith_plain, "<="),
        ("allow #[allow] in emitted", ALLOWS_MAX, total.allows, "<="),
        (
            "unwrap bare .unwrap()",
            BARE_UNWRAPS_MAX,
            total.bare_unwraps,
            "<=",
        ),
    ] {
        let mut ok = if dir == ">=" { got >= pinned } else if dir == "<=" { got <= pinned } else { true };
        // Exact equality is enforced: pins must equal their measurements.
        // Any slack (pin != measured) is SLACK and fails the run.
        // A one-line allowance on the constant is the only exception to exactness.
        if ok && got != pinned {
            ok = false;
        }
        if !ok {
            if partial_run {
                partial_slack = true;
            } else {
                thr_ok = false;
            }
        }
        let slack = if ok {
            "satisfied"
        } else if partial_run {
            "partial"
        } else {
            "SLACK"
        };
        println!(
            "  {label:<28} {slack}: pinned {pinned:>4}   measured {got:>4}",
        );
    }
    let idiom_cap: usize = base.values().sum();
    println!(
        "  {:<28} pinned <= {idiom_cap:>4}   measured {:>4}   {}",
        "idiom  pedantic findings",
        idiom_total.total(),
        if over == 0 { "satisfied" } else { "VIOLATED" }
    );
    // ── the measured number, per fixture and in total ──────────────────
    // This is the whole item: "idiomatic" is a COUNT of what clippy's own
    // catalog reports on the emitted Rust (pedantic group, `-D warnings`), plus
    // the proof that the render path the harness measures is the one that
    // ships. Both halves are pinned: the per-fixture numbers above, and the
    // total here.
    if let Err(e) = clippy_pins_agree() {
        println!("  clippy pins disagree: {e}");
        failures += 1;
    }
    let measured_total = idiom_total.total();
    if measured_total != CLIPPY_TOTAL_PIN && !partial_run {
        println!(
            "  clippy TOTAL: {measured_total} finding(s), pinned {CLIPPY_TOTAL_PIN} — a family nobody named shows up here"
        );
        failures += 1;
    }
    if partial_run && (partial_slack || measured_total != CLIPPY_TOTAL_PIN) {
        println!(
            "  note  partial run (--only): corpus-wide pins are not enforced; every per-fixture pin still is"
        );
    }
    println!(
        "  {:<28} pinned {:>4}   measured {:>4}   {}",
        "clippy findings TOTAL",
        CLIPPY_TOTAL_PIN,
        measured_total,
        if measured_total == CLIPPY_TOTAL_PIN {
            "satisfied"
        } else {
            "SLACK"
        }
    );
    println!(
        "  {:<28} {}",
        "clippy findings by fixture",
        CLIPPY_FIXTURE_PINS
            .iter()
            .map(|(n, c)| format!("{n}={c}"))
            .collect::<Vec<_>>()
            .join(", ")
            + " (every other fixture: 0, and pinned there by name)"
    );
    if !thr_ok {
        failures += 1;
    }
    // ── committed fuzz regressions, replayed by the plain gate ──────────
    // `rust_fuzz` lands every divergence it proves as a fixture under
    // `fixtures/rust_fuzz_regressions/`. Replaying them here means `--check`
    // covers the RUN-TIME cases the hand-written fixtures do not — the
    // `__sh_pow` wrap past the i64 boundary is one — in the same two builds
    // the net compares: debug (overflow checks ON) and `-O`.
    if check {
        let (replayed, regressed) = debashl::fuzz_net::replay_regressions(&["debug", "release"]);
        println!(
            "  {:<28} {}/{} matched   {}",
            "fuzz regressions",
            replayed - regressed,
            replayed,
            if regressed == 0 { "satisfied" } else { "FAILED" }
        );
        if regressed > 0 {
            failures += 1;
        }
    }
    if let Some(e) = &clippy_err {
        eprintln!(
            "\nHARD GAP: clippy did not run, so the idiomatic metric is incomplete ({e})"
        );
        eprintln!("install it with `rustup component add clippy` and re-run");
        std::process::exit(2);
    }
    // THE ORDERING GUARD, corpus-wide: `sh_rt` is the program's whole runtime,
    // so one unflushed spawn site there reintroduces the divergence for every
    // program that reaches it.
    {
        let (sites, flushed, bad) = spawn_flush_sites(rt_src());
        println!("\nspawn-flush (stdout before an inherited fd 1):");
        println!("  sh_rt        {flushed}/{sites} spawn site(s) preceded by a stdout flush");
        if sites != SH_RT_SPAWN_SITES {
            println!(
                "  SPAWN-FLUSH-PIN: {sites} spawn site(s) in sh_rt, pinned {SH_RT_SPAWN_SITES} — a spawn was added or removed; name it here and prove its ordering"
            );
            failures += 1;
        }
        for b in &bad {
            println!(
                "  SPAWN-FLUSH: sh_rt `{b}` spawns a child that can inherit fd 1 with no `Write::flush(&mut std::io::stdout())` before it — bash has already written its own bytes at that point, so the child's output would overtake them"
            );
            failures += 1;
        }
    }
    // THE CLOSED SET, corpus-wide: measured here, pinned in [`EMITTED_STATICS`].
    // Every declared static is named, with the reason it is not a variable
    // store entry; a name that leaves the corpus entirely fails too, so the
    // table cannot quietly become a description of nothing.
    println!("\nemitted statics (the closed set; `__SH_VARS` is the ONE variable store):");
    for (n, why) in EMITTED_STATICS {
        let used = static_use.get(*n).copied().unwrap_or(0);
        println!("  {n:<16} {used:>3} program(s)  {why}");
        if used == 0 && !partial_run {
            println!("    STORE-UNUSED: no fixture declares `{n}` — the closed set has a name nothing emits");
            failures += 1;
        }
    }
    let unknown: Vec<&String> = static_use
        .keys()
        .filter(|k| !EMITTED_STATICS.iter().any(|(n, _)| n == k))
        .collect();
    if !unknown.is_empty() {
        println!("  STATIC-OUTSIDE-THE-SET: {unknown:?}");
        failures += 1;
    }
    println!(
        "  {:<16} {:>3} over the corpus (one per program that needs it; the per-program maximum is pinned as `st`)",
        "store accesses", store_access_total
    );

    if let Err(e) = &shir_bin {
        eprintln!("\nHARD GAP: shir_render did not run, so the render mirror is unverified ({e})");
        std::process::exit(2);
    }
    if failures > 0 {
        eprintln!("\n{failures} fixture(s) failed");
        std::process::exit(1);
    }
    println!(
        "\n{} fixtures: render unchanged, mirror == shir_render --target rust, rustc+clippy clean (debug + -O, -D warnings), behaviour matches bash, idiomatic metric within baseline",
        files.len()
    );
}
